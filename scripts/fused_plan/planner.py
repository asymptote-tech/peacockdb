"""The search for the passes of a cluster, and the split of a benchmark into clusters.

The search keeps the best `WIDTH` partial plans after each pass. Two searches run: one ranks the
partial plans by loaded bytes, and one by peak, for a cluster that only just fits. Neither proves
that its plan is the best one. A plan whose loaded bytes equal the lower bound needs no proof.
"""

import heapq
from dataclasses import dataclass
from functools import cached_property

from cluster import Cluster
from cost import processing
from masks import choose_masks
from trees import number

#: 69 GiB, the pool of the recorded runs, less the fuser's margin of a tenth.
BUDGET = (69 << 30) - (69 << 30) * 10 // 100
WIDTH = 24
#: A table of less than this share of the budget is read as soon as all its scans are ready.
SMALL = 1 / 256


@dataclass(frozen=True)
class Partial:
    """`lost` is the processed bytes of the masks that the holds cost. `left` has, per table, the
    least that its scans not yet fed still load."""
    state: object
    left: dict
    passes: tuple = ()
    loaded: int = 0
    lost: int = 0
    peak: int = 0
    held: int = 0

    @cached_property
    def cost(self):
        """Loaded bytes, then processing. Between equals, the lower peak and the fewer held scans."""
        return self.loaded + sum(self.left.values()), self.lost, self.peak, self.held


@dataclass
class PlannedCluster:
    """`masks` has the masks of each query, by the index of the filter."""
    cluster: Cluster
    passes: list
    masks: dict

    @property
    def names(self):
        return self.cluster.names

    @property
    def flows(self):
        return self.cluster.flows

    def stored_at_peak(self, one):
        """The stored bytes per query at the time when the pass `one` needs the most memory."""
        now = dict(zip(self.names, one.before.queries))
        out = {n: sum(k.bytes for k in self.cluster.memories[n].stored(s)) for n, s in now.items()}
        if not one.parts.after_pass:
            return out | {n: step.during for n, step in one.steps.items()}
        out |= {n: step.ended for n, step in one.steps.items()}
        for name, step in one.steps.items():
            if name == one.parts.query:
                kept = one.parts.stored - sum(b for n, b in out.items() if n != name)
                return out | {name: kept}
            out[name] = step.after
        raise AssertionError("the event of the peak belongs to a query of the pass")

    def kept(self, state):
        """The stored bytes per query in `state`, held rows left out."""
        return {n: sum(k.bytes for k in self.cluster.memories[n].stored(s))
                for n, s in zip(self.names, state.queries)}

    @property
    def loaded(self):
        return sum(p.read.bytes for p in self.passes)

    @property
    def peak(self):
        return max(p.peak for p in self.passes)


@dataclass
class Plan:
    clusters: list
    unfit: list
    budget: int

    @property
    def loaded(self):
        return sum(c.loaded for c in self.clusters)


def _by_loaded(partial):
    return partial.cost


def _by_peak(partial):
    return partial.peak, *partial.cost


class _Search:
    """`holds` limits the search. With `all`, each pass holds every waiting scan of its table, and
    with `none` no scan. With `some`, both and what is between them are tried. A plan at the lower
    bound reads each table once, so it is always one of the first kind."""

    def __init__(self, cluster, budget, rank, holds="some"):
        self.cluster, self.budget, self.rank, self.holds = cluster, budget, rank, holds
        self.small = min(budget, BUDGET) * SMALL
        self.lost = {}

    def start(self):
        state, tables = self.cluster.start, self.cluster.table_names
        return Partial(state, {t: self._left(state, t) for t in tables})

    def run(self):
        """The best whole plan by `cost` within the budget, or None."""
        best, frontier = None, [self.start()]
        while frontier:
            found = {}
            for partial in frontier:
                for table, hold in self._choices(partial):
                    after = self._after(partial, table, hold)
                    if after.peak > self.budget or best and after.cost >= best.cost:
                        continue
                    if self.cluster.is_done(after.state):
                        best = after
                    elif (after.state not in found
                          or self.rank(after) < self.rank(found[after.state])):
                        found[after.state] = after
            frontier = heapq.nsmallest(WIDTH, found.values(), key=self.rank)
        return best

    def _left(self, state, table):
        c = self.cluster
        members = c.in_order(c.ready(state, table) + c.waiting(state, table))
        return c.tables.read([c.scan(m) for m in members]).bytes if members else 0

    def _choices(self, partial):
        """The passes that can come next, as `(table, waiting scans to hold)`. No pass holds rows
        and feeds no scan: some other table always has a ready scan, and can be read before."""
        c, out = self.cluster, []
        for table in c.table_names:
            if not c.ready(partial.state, table):
                continue
            waiting = c.waiting(partial.state, table)
            if not waiting and partial.left[table] < self.small:
                return [(table, frozenset())]
            out += [(table, hold) for hold in self._holds(partial.state, waiting)]
        return out

    def _holds(self, state, waiting):
        """No scan, every waiting scan, and the 1, 2, 4, ... scans with the fewest held bytes."""
        if self.holds != "some":
            return [frozenset(waiting if self.holds == "all" else ())]
        now = dict(zip(self.cluster.names, state.queries))
        order = sorted(waiting, key=lambda m: (
            self.cluster.memories[m[0]].hold_point(now[m[0]], m[1]).bytes, number(m[0]), m[1]))
        counts = {0, len(order)} | {1 << i for i in range(len(order).bit_length())
                                    if 1 << i < len(order)}
        return [frozenset(order[:n]) for n in sorted(counts)]

    def _after(self, partial, table, hold):
        done = self.cluster.run(partial.state, table, hold)
        lost = sum(self._lost(m, point.passed) for m, point in done.points.items())
        return Partial(done.state, partial.left | {table: self._left(done.state, table)},
                       (*partial.passes, done), partial.loaded + done.read.bytes,
                       partial.lost + lost, max(partial.peak, done.peak),
                       partial.held + len(hold))

    def _lost(self, member, passed):
        key = (member, passed)
        if key not in self.lost:
            flow = self.cluster.flows[member[0]]
            self.lost[key] = (processing(flow.query, choose_masks(flow, {member[1]: passed}))
                              - processing(flow.query, choose_masks(flow, {})))
        return self.lost[key]


def plan_cluster(cluster, budget):
    """The passes with the fewest loaded bytes found within the budget, or None."""
    once = _Search(cluster, budget, _by_loaded, "all")
    bound = once.start().cost[0]
    found = [once.run()]
    if found[0] is None or found[0].loaded > bound:
        found += [_Search(cluster, budget, rank).run() for rank in (_by_loaded, _by_peak)]
    best = min(filter(None, found), key=lambda p: p.cost, default=None)
    return _finished(cluster, best) if best else None


def passes_without_holds(cluster):
    """The passes of a plan that holds no rows and has no budget, to show what the holds save."""
    return _Search(cluster, float("inf"), _by_loaded, "none").run().passes


def _finished(cluster, partial):
    held, given = ({name: {} for name in cluster.names} for _ in range(2))
    for one in partial.passes:
        for (name, n), point in one.points.items():
            held[name][n] = point.passed
        for name, n in one.members if one.drop and one.drop.applied else ():
            given[name][n] = one.drop.given(cluster.scan((name, n)))
    masks = {name: choose_masks(cluster.flows[name], held[name], given[name])
             for name in cluster.names}
    return PlannedCluster(cluster, list(partial.passes), masks)


def _peak_without(cluster, passes, name):
    """The peak of `passes` when the query `name` is not there."""
    less, peak = cluster.without(name), 0
    state = less.start
    for one in passes:
        hold = frozenset(m for m in one.held if m[0] != name)
        if hold or any(m[0] != name for m in one.fed):
            done = less.run(state, one.table, hold)
            state, peak = done.state, max(peak, done.peak)
    return peak


def _leaver(cluster):
    """The query whose removal lowers the peak most, in the plan with the lowest peak found."""
    passes = _Search(cluster, float("inf"), _by_peak).run().passes
    return min(cluster.names, key=lambda n: (_peak_without(cluster, passes, n), -number(n)))


def plan_benchmark(flows, tables, budget=BUDGET):
    """The clusters of the queries `flows`, which are in number order."""
    everyone, plan, left = Cluster(flows, tables), Plan([], [], budget), list(flows)
    while left:
        cluster, out = everyone.only(left), []
        while (found := plan_cluster(cluster, budget)) is None and len(cluster.names) > 1:
            out.append(_leaver(cluster))
            cluster = cluster.without(out[-1])
        if found:
            plan.clusters.append(found)
        else:
            plan.unfit += cluster.names
        left = sorted(out, key=number)
    bring_back(everyone, plan)
    return plan


def bring_back(everyone, plan):
    """Each query of a later cluster goes to an earlier one, where it fits and loads fall."""
    for name in [n for c in plan.clusters[1:] for n in c.names]:
        home = next(c for c in plan.clusters if name in c.names)
        for earlier in plan.clusters[:plan.clusters.index(home)]:
            wider = plan_cluster(everyone.only(sorted([*earlier.names, name], key=number)), plan.budget)
            rest = [n for n in home.names if n != name]
            smaller = plan_cluster(everyone.only(rest), plan.budget) if rest else None
            if wider is None or (rest and smaller is None):
                continue
            if wider.loaded + (smaller.loaded if rest else 0) < earlier.loaded + home.loaded:
                plan.clusters[plan.clusters.index(earlier)] = wider
                at = plan.clusters.index(home)
                plan.clusters[at:at + 1] = [smaller] if rest else []
                break
