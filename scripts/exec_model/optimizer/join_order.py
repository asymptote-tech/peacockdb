"""Join order for a plan's clusters: what DPhyp is asked of a set of relations, which side of
each join in its tree builds, and `optimize`, which does both for every cluster of a plan.

`SetEstimates` answers DPhyp with `cardinality`'s formulas over one canonical split of each set,
so a set has one estimate however DPhyp reached it; a non-inner join is estimated by its type, as
`cardinality.typed` does a plan's. A residual edge keeps DuckDB's default share of the rows; a
one-row relation, split off first, multiplies the rest's. A set's cost is its C_out term: its rows
times the width of what the joins above and the cluster's output need of it, infinite where the
key edges among its relations but the one-row ones do not connect them. No key reads a one-row
relation, so the plan's order is finite and DPhyp crosses no two larger relations. `design.md`,
"DPhyp on C_out" and "Orientation after DPhyp".
"""

from __future__ import annotations

import json
import math

from . import dphyp
from ..fidelity import Fidelity
from .cardinality import Estimate, Estimator, certainty, estimator, shaped, typed
from .conflicts import joining
from .cost import row_width, whole
from .estimator import DEFAULT
from .disassembly import baseline, join_type_of, planned_lanes, reassembled
from .names import is_aggregate_output, memory_sources, relation_name
from ..plans.engine_expr import parse_columns
from ..plans.engine_plan import EngineNode
from .multijoin import Edge, MultiJoin, RelColumn, loader_ordinal, named, numbered, sided_columns
from ..operators.join_types import JoinType
from .report import ChosenJoin, EdgeColumn, EdgeReport, JoinOrder, PricedSet, RelationEstimate, mask
from .stats import Statistics

#: DuckDB's budget of connected pairs, past which it stops enumerating exactly
MAX_PAIRS = 10_000


class SetEstimates:
    """Estimates of the connected sets of `cluster`'s relations, by relation mask; `estimator`
    has estimated the plan the cluster is in. Under `Fidelity.ENGINE` a cost is whole bytes of
    whole rows, as the engine's estimator rounds before anything compares it."""

    def __init__(self, cluster: MultiJoin, estimator: Estimator, fidelity: Fidelity = Fidelity.PANDAS):
        self.cluster, self.estimator, self.fidelity = cluster, estimator, fidelity
        self._sets: dict[int, tuple[Estimate, dict[RelColumn, int]]] = {}
        self._splits: dict[int, tuple[int, int] | None] = {}

    def rows(self, mask: int) -> float:
        return self._estimate(mask)[0].rows

    def cost(self, mask: int) -> float:
        """C_out in bytes of the join producing `mask`; infinite where its relations but the one-row
        ones are more than one and the key edges among them do not connect them, a cross product of
        larger relations."""
        larger = mask & ~self.cluster.one_row_relations
        if larger & (larger - 1) and not self._connected(larger, keyed=True):
            return math.inf
        estimate, at = self._estimate(mask)
        needed = self.needed(mask)
        schema = [self.cluster.relations[c.relation].root.schema[c.ordinal] for c in needed]
        return self.bytes(estimate.rows, row_width(schema, tuple(estimate.columns[at[c]] for c in needed)))

    def bytes(self, rows: float, width: float) -> float:
        if self.fidelity is Fidelity.ENGINE:
            return whole(whole(rows) * width)
        return rows * width

    def compared(self, cost: float) -> float:
        """`cost` as orientation compares it."""
        return whole(cost) if self.fidelity is Fidelity.ENGINE else cost

    def needed(self, mask: int) -> list[RelColumn]:
        """What the joins above `mask` and the cluster's output read of it."""
        found = [c for c in self.cluster.output if 1 << c.relation & mask]
        for edge in self.cluster.edges:
            span = edge.left | edge.right
            if span & mask and span & ~mask:
                columns = [c for pair in edge.keys for c in pair]
                columns += [c.column for c in sided_columns(edge.residual)]
                found += [c for c in columns if 1 << c.relation & mask]
        return list(dict.fromkeys(found))

    def _estimate(self, mask: int) -> tuple[Estimate, dict[RelColumn, int]]:
        if mask not in self._sets:
            if mask & (mask - 1) == 0:
                self._sets[mask] = self._leaf(mask)
            elif not self.cluster.holds_non_inner:
                self._sets[mask] = self._join(mask)
            else:
                split = self.split(mask)
                if split is None:
                    raise ValueError(f"no join of the cluster's makes the set {mask:#b} DPhyp asked for")
                self._sets[mask] = self._applied(*split)
        return self._sets[mask]

    def split(self, mask: int) -> tuple[int, int] | None:
        """The two sets `mask` is estimated as the join of, in a cluster holding a non-inner join:
        its highest relation whose removal leaves a set the edges join, joined to that set by an
        edge, or failing one the first two such sets; None where none is."""
        if mask not in self._splits:
            self._splits[mask] = self._split(mask)
        return self._splits[mask]

    def _split(self, mask: int) -> tuple[int, int] | None:
        edges = self.cluster.edges
        for r in reversed(range(mask.bit_length())):
            rest = mask & ~(1 << r)
            if mask >> r & 1 and self._made(rest) and joining(edges, rest, 1 << r) is not None:
                return rest, 1 << r
        part = (mask - 1) & mask
        while part:
            rest = mask & ~part
            if part & mask & -mask and self._made(part) and self._made(rest) \
                    and joining(edges, part, rest) is not None:
                return part, rest
            part = (part - 1) & mask
        return None

    def _made(self, mask: int) -> bool:
        return mask & (mask - 1) == 0 or self.split(mask) is not None

    def _applied(self, rest: int, part: int):
        """`rest` joined to `part` by the edge between them, as its type has it: the side a
        non-inner join keeps or preserves is its left."""
        edges = joining(self.cluster.edges, rest, part)
        kind = next((e.kind for e in edges if e.kind is not JoinType.INNER), JoinType.INNER)
        if any(e.kind is not JoinType.INNER and e.left & part for e in edges):
            rest, part = part, rest
        (left, left_at), (right, right_at) = self._estimate(rest), self._estimate(part)
        pairs, residual = [], 1.0
        for edge in edges:
            if edge.residual is not None:
                residual *= DEFAULT
            for a, b in edge.keys:
                inner, outer = (a, b) if 1 << a.relation & rest else (b, a)
                pairs.append((left_at[inner], right_at[outer]))
        joined = self.estimator.equi_join(left, right, pairs, residual)
        rows, columns = typed(kind, joined.build, joined.probe, joined.rows, joined.build_matched,
                              joined.probe_matched)
        at = dict(left_at)
        if kind not in (JoinType.LEFT_SEMI, JoinType.LEFT_ANTI):
            at |= {c: k + len(left.columns) for c, k in right_at.items()}
        return shaped(rows, columns), at

    def _leaf(self, mask: int):
        index = mask.bit_length() - 1
        estimate = self.estimator.estimates[id(self.cluster.relations[index].root)]
        return estimate, {RelColumn(index, k): k for k in range(len(estimate.columns))}

    def _join(self, mask: int):
        # A one-row relation first: peeling a larger one could leave the rest a cross product that
        # the peeled one's keys, of one class, then join back as one key.
        held = [r for r in reversed(range(mask.bit_length())) if mask >> r & 1]
        one_row = [r for r in held if self.cluster.one_row_relations >> r & 1]
        last = next(r for r in one_row + held if self._connected(mask & ~(1 << r)))
        rest, alone = mask & ~(1 << last), 1 << last
        (left, left_at), (right, right_at) = self._estimate(rest), self._estimate(alone)
        pairs, residual = [], 1.0
        for edge in self.cluster.edges:
            span = edge.left | edge.right
            if span & ~mask or not span & rest or not span & alone:
                continue
            if edge.residual is not None:
                residual *= DEFAULT
            for a, b in edge.keys:
                inner, outer = (a, b) if 1 << a.relation & rest else (b, a)
                pairs.append((left_at[inner], right_at[outer]))
        joined = self.estimator.equi_join(left, right, pairs, residual)
        at = dict(left_at) | {c: k + len(left.columns) for c, k in right_at.items()}
        return shaped(joined.rows, joined.build.columns + joined.probe.columns), at

    def _connected(self, mask: int, keyed: bool = False) -> bool:
        """Whether the edges inside `mask`, those with keys where `keyed`, reach all of it."""
        if mask == 0:
            return False
        reached = mask & -mask
        while True:
            grown = reached
            for edge in self.cluster.edges:
                span = edge.left | edge.right
                if span & ~mask == 0 and span & reached and (edge.keys or not keyed):
                    grown |= span
            if grown == reached:
                return reached == mask
            reached = grown


def orient(tree, sets: SetEstimates, copies: int = 1, lanes: int = 1,
           planned: dict[int, int] | None = None):
    """`tree` — a relation's index or a pair of trees, sides unordered — with each inner join's
    cheaper side first, as its build, a join only one-row edges cross building its one-row side,
    and each non-inner join building the side its plan join built, so it keeps the plan's type.
    Bottom up, since a join's probe batches are what the join below it emits. For an inner join
    the two configurations are priced on the build: held whole, times 1 + `copies` × the probe's
    batches. The term no longer prices a copy, the session building once; it stays because pricing
    the build as the session holds it measured worse, and what it should price is #294's question.
    A cross join runs on one lane, its probe merged; any other on the lanes the plan had for its
    relations but the one-row ones (`planned`, by mask), or on `lanes`, a probe not already hashed
    onto them shuffled first, which cuts each of its batches once per lane."""
    return _orient(tree, sets, copies, lanes, planned or {})[0]


def _orient(tree, sets, copies, lanes, planned):
    """The oriented tree, its relation mask, its bytes, the batches it emits and its rows."""
    if isinstance(tree, int):
        root = sets.cluster.relations[tree].root
        estimate = sets.estimator.estimates[id(root)]
        return (tree, 1 << tree, sets.bytes(estimate.rows, row_width(root.schema, estimate.columns)), batches(root),
                estimate.rows)
    a, b = _orient(tree[0], sets, copies, lanes, planned), _orient(tree[1], sets, copies, lanes, planned)
    mask = a[1] | b[1]
    crossed = _one_row_builder(sets.cluster, a[1], b[1])
    width = 1 if crossed is not None else planned.get(mask & ~sets.cluster.one_row_relations, lanes)
    fed = {a[1]: _fed(a, b[1], width, sets), b[1]: _fed(b, a[1], width, sets)}
    builder = crossed if crossed is not None else _plan_builder(sets.cluster, a[1], b[1])
    if builder is None:
        build, probe = min((a, b), (b, a), key=lambda side: sets.compared(side[0][2] * (1 + copies * fed[side[1][1]])))
    else:
        build, probe = (a, b) if builder & a[1] else (b, a)
    return (build[0], probe[0]), mask, sets.cost(mask), fed[probe[1]], sets.rows(mask)


def _plan_builder(cluster: MultiJoin, left: int, right: int) -> int | None:
    """Where the join of `left` and `right` is a non-inner one, the relations its plan join built
    on — its TES side that the plan had build — else None. Its type is the plan's then: nothing
    prices a semi or anti join's flip as the session would run it (#294), and gains come from
    order."""
    if not cluster.holds_non_inner:
        return None
    [edge] = joining(cluster.edges, left, right)
    if edge.kind is JoinType.INNER:
        return None
    return edge.left if edge.builds_left else edge.right


def _one_row_builder(cluster: MultiJoin, left: int, right: int) -> int | None:
    """Where only one-row edges cross the join of `left` and `right`, the side that builds: the one
    of one-row relations alone, `left` where both or neither are; else None."""
    if not all(edge.one_row for edge in joining(cluster.edges, left, right)):
        return None
    return right if right & ~cluster.one_row_relations == 0 and left & ~cluster.one_row_relations else left


def _fed(side, other: int, lanes: int, sets: SetEstimates) -> float:
    """The batches `side` reaches a join on `lanes` lanes with: its own where it needs no shuffle,
    else each cut once per lane, at most one a row. A join's output is taken to need one: it is
    hashed on its own keys, which the next join's seldom are."""
    tree, mask, _, emitted, rows = side
    if lanes == 1 or (isinstance(tree, int) and _hashed_on_keys(tree, mask | other, lanes, sets)):
        return emitted
    return min(emitted * lanes, max(rows, 1.0))


def _hashed_on_keys(relation: int, both: int, lanes: int, sets: SetEstimates) -> bool:
    """Whether `relation` is already on `lanes` lanes hashed on its keys to the rest of `both`."""
    root = sets.cluster.relations[relation].root
    if int(root.fields["lanes"]) != lanes or "hashed_on" not in root.fields:
        return False
    keys = {c.ordinal for edge in sets.cluster.edges
            if edge.keys and (edge.left | edge.right) & ~both == 0 and (edge.left | edge.right) & 1 << relation
            for pair in edge.keys for c in pair if c.relation == relation}
    return {c.index for c in parse_columns(root.fields["hashed_on"])} == keys


_KEEPS_BATCHES = frozenset({"GpuFilter", "GpuProject", "GpuMergePartitions"})


def batches(node) -> int:
    """How many batches `node` emits over all its lanes, as its layout says: one a lane where it
    emits one, a scan its mapping's, a join one per probe batch."""
    if node.fields.get("batches") == "single":
        return int(node.fields["lanes"])
    if node.kind == "GpuLoadParquet":
        return sum(len(lane) for lane in json.loads(node.fields["partition_groups"]))
    if node.kind in _KEEPS_BATCHES:
        return batches(node.children[0])
    if node.kind == "GpuEmitPartitions":
        return batches(node.children[0]) * int(node.fields["lanes"])
    if node.kind in ("GpuHashJoin", "GpuNestedLoopJoin", "GpuCrossJoin"):
        return batches(node.children[1])
    if node.kind in ("GpuUnion", "GpuInterleave"):
        return sum(batches(child) for child in node.children)
    return int(node.fields.get("lanes", 1))


def optimize(plan: EngineNode, stats: Statistics, lanes: int, copies: int = 1,
             max_pairs: int = MAX_PAIRS, known: dict[str, Estimate] | None = None,
             fidelity: Fidelity = Fidelity.PANDAS) -> EngineNode:
    """`plan` with every join cluster reordered by DPhyp on C_out and each join
    oriented. DPhyp sees the key and one-row edges only: a hash join needs a key, a cross join a
    one-row side, and two sets that only a residual connects would be a nested loop — the residual
    goes on the first join that has its relations anyway. A cluster past `max_pairs` keeps the
    plan's order, oriented again: the greedy fallback is not built yet. `known` are the memory
    sources' measured estimates."""
    return ordered(plan, stats, lanes, copies, max_pairs, known, fidelity)[0]


def ordered(plan: EngineNode, stats: Statistics, lanes: int, copies: int = 1,
            max_pairs: int = MAX_PAIRS, known: dict[str, Estimate] | None = None,
            fidelity: Fidelity = Fidelity.PANDAS) -> tuple[EngineNode, list[JoinOrder]]:
    """`optimize`, and each DPhyp call it made, outermost cluster first, each cluster `named`. The
    sets priced are read off the cost callback, which hands DPhyp the value it would have had.
    Under `Fidelity.ENGINE` DPhyp numbers a cluster's relations as the engine does, by their
    loaders' ordinals (`numbering`); its answer is read back into the cluster's numbering."""
    plan = numbered(named(plan))
    planned = estimator(plan, stats, known)
    orders = []

    def order(cluster: MultiJoin):
        sets, priced = SetEstimates(cluster, planned, fidelity), []
        tree, unsolved, oriented = solved(cluster, sets, lanes, copies, max_pairs, priced)
        plan_order = baseline(cluster)
        # The chosen joins' and the plan order's sets are estimated after DPhyp has returned, so
        # those it did not ask decide nothing.
        orders.append(JoinOrder(
            cluster.mj, _relations(cluster, planned), tuple(_edge(cluster, e) for e in cluster.edges),
            tuple(priced), max_pairs, tree, unsolved, plan_order, oriented,
            tuple(ChosenJoin(b, p, sets.rows(b | p), sets.cost(b | p)) for b, p in _joins(oriented)),
            sum(sets.cost(b | p) for b, p in _joins(plan_order)), _flipped(oriented, plan_order),
            _types(cluster, plan_order, oriented)))
        return oriented

    return reassembled(plan, lanes, order), orders


def solved(cluster: MultiJoin, sets: SetEstimates, lanes: int, copies: int = 1, max_pairs: int = MAX_PAIRS,
           priced: list[PricedSet] | None = None) -> tuple:
    """DPhyp's tree for `cluster` over `sets`, why it fell back to the plan's order (None where it
    did not), and the tree oriented; each set DPhyp priced is appended to `priced`."""
    index = numbering(cluster) if sets.fidelity is Fidelity.ENGINE else list(range(len(cluster.relations)))
    to_dphyp = {relation: at for at, relation in enumerate(index)}
    priced = [] if priced is None else priced

    def cost(mask: int) -> float:
        mask = _mapped(mask, index)
        value = sets.cost(mask)
        priced.append(PricedSet(mask, sets.rows(mask), value))
        return value

    edges = [edge for edge in cluster.edges if edge.keys or edge.one_row]
    unsolved = None
    try:
        pairs = [(_mapped(edge.left, to_dphyp), _mapped(edge.right, to_dphyp)) for edge in edges]
        if sets.fidelity is Fidelity.ENGINE:
            pairs = sorted(((min(pair, key=_lowest), max(pair, key=_lowest)) for pair in pairs),
                           key=lambda pair: (_lowest(pair[0]), _lowest(pair[1]), pair))
        tree = _tree_mapped(dphyp.solve(len(cluster.relations), pairs, cost, max_pairs).tree, index)
    except dphyp.Unsolved as refusal:
        if refusal.reason != "budget":
            raise
        tree, unsolved = baseline(cluster), refusal.reason
    return tree, unsolved, orient(tree, sets, copies, lanes, planned_lanes(cluster))


def numbering(cluster: MultiJoin) -> list[int]:
    """The cluster's relations in the engine's numbering, DPhyp's index to the cluster's: by their
    loaders' ordinals, those reading no loader last in the cluster's order."""
    ordinals = [loader_ordinal(relation.root) for relation in cluster.relations]
    return sorted(range(len(ordinals)), key=lambda r: (ordinals[r] is None, ordinals[r] or 0, r))


def _mapped(mask: int, index) -> int:
    """`mask` with relation `r` as `index[r]`."""
    return sum(1 << index[r] for r in range(mask.bit_length()) if mask >> r & 1)


def _lowest(mask: int) -> int:
    return (mask & -mask).bit_length()


def _tree_mapped(tree, index):
    if isinstance(tree, int):
        return index[tree]
    return tuple(_tree_mapped(side, index) for side in tree)


def _relations(cluster: MultiJoin, planned: Estimator) -> tuple[RelationEstimate, ...]:
    """Each relation's name, rows, width, the NDV of the columns key edges join it on and the
    memory sources its name shows."""
    keyed: dict[int, dict[int, None]] = {}
    for edge in cluster.edges:
        for c in (c for pair in edge.keys for c in pair):
            keyed.setdefault(c.relation, {})[c.ordinal] = None
    found = []
    for index, relation in enumerate(cluster.relations):
        estimate = planned.estimates[id(relation.root)]
        found.append(RelationEstimate(
            relation_name(relation.root), estimate.rows, certainty(relation.root),
            row_width(relation.root.schema, estimate.columns),
            tuple((relation.names[k], estimate.columns[k].ndv) for k in keyed.get(index, ())),
            memory_sources(relation.root)))
    return tuple(found)


def _edge(cluster: MultiJoin, edge: Edge) -> EdgeReport:
    def column(c: RelColumn) -> EdgeColumn:
        relation = cluster.relations[c.relation]
        return EdgeColumn(c.relation, relation.names[c.ordinal], is_aggregate_output(relation.root, c.ordinal))

    residual = dict.fromkeys(column(s.column) for s in sided_columns(edge.residual))
    return EdgeReport(edge.left, edge.right, tuple((column(a), column(b)) for a, b in edge.keys), tuple(residual),
                      edge.kind)


def _types(cluster: MultiJoin, *trees) -> tuple[tuple[int, int, JoinType], ...]:
    found = {}
    for tree in trees:
        for build, probe in _joins(tree):
            join_type = join_type_of(cluster, build, probe)
            if join_type is not JoinType.INNER:
                found[build, probe] = join_type
    return tuple((build, probe, join_type) for (build, probe), join_type in found.items())


def _flipped(oriented, planned) -> tuple[tuple[int, int], ...]:
    """The (build, probe) masks of each join in `oriented` that the plan had over the same two
    sides with the other one building."""
    had = {frozenset(pair): pair[0] for pair in _joins(planned)}
    return tuple((build, probe) for build, probe in _joins(oriented)
                 if had.get(frozenset((build, probe))) == probe)


def _joins(tree) -> list[tuple[int, int]]:
    """Each join of `tree` as its (build, probe) relation masks, bottom up."""
    if isinstance(tree, int):
        return []
    return _joins(tree[0]) + _joins(tree[1]) + [(mask(tree[0]), mask(tree[1]))]
