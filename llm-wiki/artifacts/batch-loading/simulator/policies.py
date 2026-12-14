"""Grouping, order and the column cache over a batch's working sets.

Chunks of one (file, column) that the same queries use are one **atom**: they have the same size
and the same next use, so an eviction by count inside an atom is exact. A step reads the missing
chunks of each file in one read. A query's **peak** `P` is the device memory its execution needs
beyond its reads: `low` is the accountant's peak less the query's own read bytes, `high` is the
whole peak.
"""

from collections import defaultdict

import chunks
import inputs

NEVER = 1 << 30


class Batch:
    def __init__(self, dataset, queries, model, peak="low"):
        self.queries, self.model = list(queries), model
        shape = chunks.geometry(dataset)
        users = defaultdict(set)
        for q, chunk_set in chunks.working_sets(dataset, self.queries).items():
            for chunk in chunk_set:
                users[chunk].add(q)
        counts = defaultdict(int)
        for (table, column, _), us in users.items():
            counts[(table, column, frozenset(us))] += 1
        self.atoms = [{"table": t, "users": us, "n": n, "per": shape.chunk_bytes(t, c)}
                      for (t, c, us), n in sorted(counts.items(),
                                                  key=lambda kv: (kv[0][0], kv[0][1],
                                                                  sorted(kv[0][2])))]
        self.mask = {q: 0 for q in self.queries}
        for i, atom in enumerate(self.atoms):
            for q in atom["users"]:
                self.mask[q] |= 1 << i
        timed = inputs.unfused(dataset)
        self.peak = {}
        for q in self.queries:
            whole = int(timed[q].run["peak_bytes"])
            own = sum(n.bytes for n in timed[q].nodes if n.is_read)
            self.peak[q] = whole if peak == "high" else max(0, whole - own)
        self._cost = {}

    def bits(self, mask):
        i = 0
        while mask:
            if mask & 1:
                yield i
            mask >>= 1
            i += 1

    def per_table(self, mask):
        out = defaultdict(float)
        for i in self.bits(mask):
            out[self.atoms[i]["table"]] += self.atoms[i]["n"] * self.atoms[i]["per"]
        return out

    def bytes(self, mask):
        return sum(self.per_table(mask).values())

    def cost(self, mask):
        """Modelled load time in ms of reading `mask`, one read per file."""
        if mask not in self._cost:
            self._cost[mask] = sum(self.model.read_ms(t, b) for t, b in self.per_table(mask).items())
        return self._cost[mask]

    def union(self, group):
        out = 0
        for q in group:
            out |= self.mask[q]
        return out

    def fits(self, mask, group, limit):
        return self.bytes(mask) + max(self.peak[q] for q in group) <= limit

    def lower_bound(self):
        mask = self.union(self.queries)
        return {"ms": self.cost(mask), "bytes": self.bytes(mask), "reads": len(self.per_table(mask)),
                "fixed": sum(self.model.fixed(t) for t in self.per_table(mask))}

    def agglomerative(self, limit):
        """Merge the pair of groups that saves the most load time, while the union fits."""
        groups = [(q,) for q in self.queries]
        masks = {g: self.mask[g[0]] for g in groups}

        def gain(a, b):
            merged = masks[a] | masks[b]
            if not self.fits(merged, a + b, limit):
                return None
            return self.cost(masks[a]) + self.cost(masks[b]) - self.cost(merged)

        gains = {(a, b): gain(a, b) for i, a in enumerate(groups) for b in groups[i + 1:]}
        while True:
            best = max(((g, k) for k, g in gains.items() if g is not None and g > 1e-9),
                       default=None)
            if best is None:
                return [list(g) for g in groups]
            a, b = best[1]
            merged = a + b
            groups = [g for g in groups if g not in (a, b)]
            gains = {k: v for k, v in gains.items() if a not in k and b not in k}
            masks[merged] = masks[a] | masks[b]
            for g in groups:
                gains[(g, merged)] = gain(g, merged)
            groups.append(merged)

    def affinity_order(self, items, mask_of):
        """Start with the dearest item, then take the one whose reads overlap the last most."""
        rest = list(items)
        current = max(rest, key=lambda g: self.cost(mask_of(g)))
        order = [current]
        rest.remove(current)
        while rest:
            held = mask_of(current)
            current = max(rest, key=lambda g: (self.cost(mask_of(g)) -
                                               self.cost(mask_of(g) & ~held), -rest.index(g)))
            order.append(current)
            rest.remove(current)
        return order

    def contiguous(self, order, limit):
        """The cheapest split of a fixed order into contiguous groups (MRShare's form)."""
        n = len(order)
        best, cut = [0.0] + [float("inf")] * n, [0] * (n + 1)
        for j in range(1, n + 1):
            mask = 0
            for i in range(j - 1, -1, -1):
                mask |= self.mask[order[i]]
                if not self.fits(mask, order[i:j], limit) and i < j - 1:
                    break
                if best[i] + self.cost(mask) < best[j]:
                    best[j], cut[j] = best[i] + self.cost(mask), i
        groups, j = [], n
        while j > 0:
            groups.append(order[cut[j]:j])
            j = cut[j]
        return groups[::-1]

    def grouping(self, limit):
        """The cheapest of three groupings; each group reads its union, nothing kept after."""
        candidates = [self.agglomerative(limit),
                      self.contiguous(self.affinity_order(self.queries, self.mask.get), limit),
                      self.contiguous(self.queries, limit)]
        return min(candidates, key=lambda gs: sum(self.cost(self.union(g)) for g in gs))

    def grouped(self, groups):
        masks = [self.union(g) for g in groups]
        return {"ms": sum(self.cost(m) for m in masks), "bytes": sum(self.bytes(m) for m in masks),
                "reads": sum(len(self.per_table(m)) for m in masks),
                "fixed": sum(self.model.fixed(t) for m in masks for t in self.per_table(m))}

    def cached(self, groups, limit, evict):
        """Groups in order with a column cache: before a group, chunks it does not need leave,
        by furthest next use (`belady`) or least recent use (`lru`), until its chunks fit
        `limit` less the group's largest peak."""
        need = [self.union(g) for g in groups]
        resident, last = defaultdict(int), {}
        total = {"ms": 0.0, "bytes": 0.0, "reads": 0, "fixed": 0.0}
        for k, group in enumerate(groups):
            room = limit - max(self.peak[q] for q in group)
            wanted = set(self.bits(need[k]))

            def next_use(i):
                return next((j for j in range(k + 1, len(groups)) if need[j] >> i & 1), NEVER)

            missing = defaultdict(float)
            for i in wanted:
                lacking = self.atoms[i]["n"] - resident[i]
                if lacking:
                    missing[self.atoms[i]["table"]] += lacking * self.atoms[i]["per"]
            used = sum(resident[i] * self.atoms[i]["per"] for i in resident) + sum(missing.values())
            victims = [i for i in resident if resident[i] and i not in wanted]
            victims.sort(key=(lambda i: -next_use(i)) if evict == "belady"
                         else (lambda i: last.get(i, -1)))
            for i in victims:
                if used <= room:
                    break
                per = self.atoms[i]["per"]
                drop = min(resident[i], int(-(-(used - room) // per)) if per else resident[i])
                resident[i] -= drop
                used -= drop * per
            for table, size in missing.items():
                total["ms"] += self.model.read_ms(table, size)
                total["fixed"] += self.model.fixed(table)
                total["bytes"] += size
                total["reads"] += 1
            for i in wanted:
                resident[i], last[i] = self.atoms[i]["n"], k
        return total
