"""A set of queries that share passes: what one pass feeds, loads and needs of the device memory.

A pass that ends first frees what its scans read last, in every query. Then the work that it made
possible runs, one query at a time, beside all that the other queries keep. That work counts in the
peak. Outputs count at their recorded size, also for a filter that writes a mask.
"""

from dataclasses import dataclass

from drop import Drop, copied, early_drop
from memory import QueryMemory
from passes import Read


@dataclass(frozen=True)
class Hold:
    """Held rows. `members` are `(query, scan number)`. A scan with no filter before the join that it
    waits for can share one copy of columns with others. No node of its path has run then. Any
    other hold has one member, and the rows before that join."""
    members: frozenset
    shared: bool
    bytes: int


@dataclass(frozen=True)
class ClusterState:
    queries: tuple
    holds: tuple = ()


@dataclass(frozen=True)
class Parts:
    """The largest sum of one pass. `query` is the one whose outputs are in it. `chunk` has the rows
    that an early drop copies too. After the pass, `outputs` is the work of one query and no chunk
    is there."""
    stored: int
    held: int
    chunk: int
    outputs: int
    query: str | None
    after_pass: bool

    @property
    def total(self):
        return self.stored + self.held + self.chunk + self.outputs


@dataclass(frozen=True)
class Pass:
    """`members` are the scans of `fed` and `held`, in query order. `points` has where the rows of
    each held scan stop, and `new_holds` what is kept of them. `steps` is per query."""
    table: str
    members: tuple
    fed: tuple
    points: dict
    new_holds: tuple
    read: Read
    drop: Drop | None
    parts: Parts
    steps: dict
    before: ClusterState
    state: ClusterState

    @property
    def held(self):
        return frozenset(self.points)

    @property
    def peak(self):
        return self.parts.total


class Cluster:
    def __init__(self, flows, tables, memories=None):
        self.names = list(flows)
        self.flows, self.tables = flows, tables
        self.memories = memories or {n: QueryMemory(f, tables.chunk_bytes) for n, f in flows.items()}
        self.start = ClusterState(tuple(m.start for m in self.memories.values()))
        self._of_table = {}
        for name, flow in flows.items():
            for s in flow.scans:
                self._of_table.setdefault(s.source.table, {}).setdefault(name, []).append(s.number)
        self._rank = {n: i for i, n in enumerate(self.names)}
        self._after, self._held = {}, {}

    def only(self, names):
        """The cluster of `names` alone. The steps already worked out for them are kept."""
        return Cluster({n: self.flows[n] for n in names}, self.tables,
                       {n: self.memories[n] for n in names})

    def without(self, name):
        return self.only([n for n in self.names if n != name])

    @property
    def table_names(self):
        return list(self._of_table)

    def scan(self, member):
        return self.flows[member[0]].scans[member[1]].source

    def _pick(self, state, table, which):
        of_table, out = self._of_table[table], []
        for name, one in zip(self.names, state.queries):
            if name in of_table:
                chosen = which(self.memories[name], one)
                out += [(name, n) for n in of_table[name] if n in chosen]
        return out

    def ready(self, state, table):
        return self._pick(state, table, QueryMemory.ready)

    def waiting(self, state, table):
        return self._pick(state, table, QueryMemory.waiting)

    def in_order(self, members):
        return sorted(members, key=lambda m: (self._rank[m[0]], m[1]))

    def is_done(self, state):
        return all(m.is_done(s) for m, s in zip(self.memories.values(), state.queries))

    def stored_bytes(self, state):
        return sum(self._kept(n, s) for n, s in zip(self.names, state.queries))

    def _kept(self, name, state):
        key = (name, state)
        if key not in self._after:
            self._after[key] = sum(k.bytes for k in self.memories[name].stored(state))
        return self._after[key]

    def run(self, state, table, hold):
        """One pass over `table`. It feeds every ready scan, and the waiting scans in `hold`."""
        fed = self.ready(state, table)
        members = self.in_order((*fed, *hold))
        read = self.tables.read([self.scan(m) for m in members])
        numbers = {}
        for m in members:
            numbers.setdefault(m[0], ([], []))[m in hold].append(m[1])
        now = dict(zip(self.names, state.queries))
        points = {m: self.memories[m[0]].hold_point(now[m[0]], m[1]) for m in hold}
        new_holds = tuple(self._holds(points))
        points |= {m: self.memories[m[0]].columns_point(m[1])
                   for h in new_holds if h.shared for m in h.members}
        steps = {n: self.memories[n].step(now[n], tuple(f),
                                          tuple((i, points[n, i].passed) for i in h))
                 for n, (f, h) in numbers.items()}
        holds = state.holds + new_holds
        held = sum(h.bytes for h in holds)
        stored = sum(steps[n].during if n in steps else self._kept(n, s) for n, s in now.items())
        drop = early_drop([self.scan(m) for m in members], read)
        chunk, outputs, query = self._chunk(members, read, steps, drop)
        parts = Parts(stored, held, chunk, outputs, query, False)
        # A pass that ends frees what its scans were the last to read, in every query at once.
        stored = sum(steps[n].ended if n in steps else self._kept(n, s) for n, s in now.items())
        for name, step in steps.items():
            others = stored - step.ended
            for event in step.events:
                after = Parts(others + event.kept, held, 0, event.made, name, True)
                parts = max(parts, after, key=lambda p: p.total)
            stored = others + step.after
        left = self._still_held(holds, {m for h in holds for m in h.members
                                        if self._has_ended(m, steps, now)})
        after = ClusterState(tuple(steps[n].state if n in steps else s for n, s in now.items()), left)
        return Pass(table, tuple(members), tuple(fed), points, new_holds, read, drop, parts, steps,
                    state, after)

    def _still_held(self, holds, ended):
        """The holds after the scans `ended`. A shared copy keeps the columns of the scans left."""
        out = []
        for hold in holds:
            members = hold.members - ended
            if members == hold.members:
                out.append(hold)
            elif members:
                out.append(Hold(members, True, self._copy_bytes(members)))
        return tuple(out)

    def _copy_bytes(self, members):
        return self.tables.read([self.scan(m) for m in self.in_order(members)]).bytes

    @staticmethod
    def _has_ended(member, steps, now):
        name, number = member
        return number in (steps[name].state if name in steps else now[name]).ended

    def _chunk(self, members, read, steps, drop):
        """The chunk for which its bytes and the outputs of one query are the most. An early drop
        copies the rows that it keeps of the chunk beside it."""
        best = (0, 0, None)
        for chunk in read.chunks:
            made = {}
            for m, rows in zip(members, chunk.scan_rows):
                size = steps[m[0]].outputs[m[1]] * rows / self.scan(m).rows
                made[m[0]] = made.get(m[0], 0) + size
            query = max(made, key=made.get)
            size = chunk.bytes
            if drop and drop.applied:
                size += copied([self.scan(m) for m in members], chunk)
            if size + made[query] > best[0] + best[1]:
                best = (size, round(made[query]), query)
        return best

    def _holds(self, points):
        """The holds that take the fewest bytes: each scan's own rows, or one copy of the columns
        of a set of scans with no filter. Scans leave that set while the total falls."""
        key = frozenset(points.items())
        if key not in self._held:
            self._held[key] = self._fewest_bytes(self.in_order(points), points)
        return self._held[key]

    def _fewest_bytes(self, order, points):
        sharing = [m for m in order if not points[m].filtered]

        def total(shared):
            copy = self._copy_bytes(shared) if shared else 0
            return copy + sum(points[m].bytes for m in order if m not in shared)

        best = total(sharing)
        while sharing:
            size, without = min((total([m for m in sharing if m != one]), one) for one in sharing)
            if size > best:
                break
            best, sharing = size, [m for m in sharing if m != without]
        own = [Hold(frozenset({m}), False, points[m].bytes) for m in order if m not in sharing]
        if sharing:
            own.append(Hold(frozenset(sharing), True, self._copy_bytes(sharing)))
        return own
