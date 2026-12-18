"""The order behind the reference's switch (`optimizer-port-design.md`, 3.5 and 4.3): each cluster
ordered by DPhyp as `join_order` orders it unless rule R walls it, then the guard over the plan.
Rule R walls a cluster whose order needs a statistic the sidecar lacks and names the first: a key
or filter column without its NDV (rules 1 and 6), or a set of one table's keys whose NDV is neither
counted nor bounded (rule 3); every set asked and not counted is recorded (rule 8). A walled
cluster, or one whose order is the plan's, keeps its subtree as written. The guard prices both
plans by C_out, rounded as the engine rounds, and keeps the written one where the ordered one is
dearer (rule 7). q20's `Condition`: `SAMPLED` reads a `LIKE` from the samples; `WALL` walls a
cluster whose order moves when one relation's defaults together are a tenth or ten times (at most 1).
"""

from __future__ import annotations

import itertools
import math
import re
from dataclasses import dataclass
from enum import Enum

from ..fidelity import Fidelity
from ..plans.engine_plan import EngineNode, preorder
from .cardinality import Estimate, Estimator, estimator
from .cost import plan_cost, whole
from .disassembly import baseline, reassembled
from .join_order import SetEstimates, solved
from .multijoin import MultiJoin, loader_ordinal, named, numbered
from .names import relation_name
from .samples import Samples
from .stats import Statistics

#: the share of its rows less NULLs a column's NDV reaches to be a key: HyperLogLog's error
SLACK = 0.98
#: what condition 3 scales a relation's defaults by
FACTORS = (0.1, 10.0)


class Condition(Enum):
    NONE = "none"
    SAMPLED = "sampled"
    WALL = "wall"


class RuledStatistics:
    """`stats` answering a set of one table's keys by rule 3, and recording, while `asked` is a
    dict, how each set it was asked for resolved, its columns in schema order."""

    def __init__(self, stats: Statistics):
        self.stats = stats
        self.asked: dict[str, str] | None = None

    def __getattr__(self, name):
        return getattr(self.stats, name)

    def composite_ndv(self, table: str, columns) -> float | None:
        kind, ndv = self.resolved(table, columns)
        if self.asked is not None:
            schema = self.stats.columns(table)
            self.asked.setdefault(f"{table}({', '.join(sorted(set(columns), key=schema.index))})", kind)
        return ndv

    def resolved(self, table: str, columns) -> tuple[str, float | None]:
        """How rule 3 resolves the set: `counted`, a `key` of the rows less the most NULLs,
        `bounded` (the estimator's product) or `unknown`; and its NDV, None for the last two."""
        columns = sorted(set(columns))
        counted = self.stats.composite_ndv(table, columns)
        if counted is not None:
            return "counted", counted
        rows = whole(self.stats.rows(table))
        found = {column: self.stats.column(table, column) for column in columns}
        nulls = {column: stats.nulls or 0 for column, stats in found.items()}
        keyed = any(stats.ndv >= SLACK * (rows - nulls[column]) for column, stats in found.items())
        for size in range(2, len(columns)):
            for subset in itertools.combinations(columns, size):
                ndv = self.stats.composite_ndv(table, list(subset))
                keyed |= ndv is not None and ndv >= SLACK * (rows - max(nulls[c] for c in subset))
        cap = rows - max(nulls.values())
        if keyed:
            return "key", cap
        if math.prod(stats.ndv for stats in found.values()) <= cap:
            return "bounded", None
        return "unknown", None


@dataclass(frozen=True)
class ClusterOrder:
    """One cluster: its relations by loader ordinal and name, the first lack that walled it, the
    sets asked and not counted, whether a relation's estimate carries a default, q20's condition
    (`fired`, `held`, or None where it does not apply), and its tree, oriented, against the plan's
    (`written`), both over the cluster's relation indices."""

    mj: str
    relations: tuple[tuple[int | None, str], ...]
    lack: str | None
    asked: tuple[str, ...]
    marked: bool
    condition: str | None
    tree: object
    written: object
    #: by rule R or by the condition
    walled: bool

    @property
    def reordered(self) -> bool:
        return self.tree != self.written


@dataclass(frozen=True)
class Guard:
    written: int
    ordered: int

    @property
    def reverted(self) -> bool:
        return self.ordered > self.written


@dataclass(frozen=True)
class Ordering:
    """`plan` is what runs: the ordered plan, or `written` where the guard reverted; no guard where
    nothing was ordered."""

    plan: EngineNode
    written: EngineNode
    clusters: tuple[ClusterOrder, ...]
    guard: Guard | None


def ordering(plan: EngineNode, stats: Statistics, lanes: int, condition: Condition = Condition.NONE,
             samples: Samples | None = None, reorder: bool = True, known: dict[str, Estimate] | None = None,
             overlay: dict[int, Estimate] | None = None) -> Ordering:
    """`plan` ordered under rule R, q20's `condition` and the guard, at a mode of `lanes`, in the
    engine's numbering and rounding. Without `reorder` each cluster is recorded as the plan has it,
    with q20's condition, and nothing is solved, asked or guarded, as stage F has it. `known` are
    its memory sources' measured estimates, by name, and `overlay` the measured ones of its nodes,
    by `id`: a plan given them is named and numbered already, so its nodes are the ones they name."""
    written = numbered(named(plan))
    ruled = stats if isinstance(stats, RuledStatistics) else RuledStatistics(stats)
    sampled = samples if condition is Condition.SAMPLED else None
    planned = estimator(written, ruled, known, sampled, overlay=overlay)
    bare = estimator(written, ruled, known, overlay=overlay) if sampled is not None else None
    found = []

    def order(cluster: MultiJoin):
        if reorder:
            ruled.asked = {}
            _, _, tree = solved(cluster, SetEstimates(cluster, planned, Fidelity.ENGINE), lanes)
            asked, ruled.asked = ruled.asked, None
            lack = _lack(cluster, planned, asked)
        else:
            tree, asked, lack = baseline(cluster), {}, None
        roots = [relation.root for relation in cluster.relations]
        marked = any(planned.estimates[id(root)].defaults for root in roots)
        fired = None
        if condition is Condition.WALL and marked and reorder:
            fired = "fired" if lack is None and _rests_on_default(cluster, written, ruled, lanes, tree, planned,
                                                                  known, overlay) else "held"
        elif bare is not None:
            fired = "fired" if any(planned.estimates[id(root)].defaults != bare.estimates[id(root)].defaults
                                   for root in roots) else "held"
        plan_order = baseline(cluster)
        kept = lack is not None or condition is Condition.WALL and fired == "fired"
        chosen = plan_order if kept else tree
        found.append(ClusterOrder(cluster.mj, tuple((loader_ordinal(root), relation_name(root)) for root in roots),
                                  lack, tuple(name for name, kind in asked.items() if kind != "counted"), marked,
                                  fired, chosen, plan_order, kept))
        return None if chosen == plan_order else chosen

    ordered = reassembled(written, lanes, order)
    if not reorder:
        return Ordering(written, written, tuple(found), None)
    guard = Guard(*(plan_cost(plan, ruled, sampled, True, known, overlay) for plan in (written, ordered)))
    return Ordering(written if guard.reverted else ordered, written, tuple(found), guard)


def _lack(cluster: MultiJoin, planned: Estimator, asked: dict[str, str]) -> str | None:
    """The first statistic the cluster's order needs and the sidecar lacks: a key column (rule 1),
    a filter column of a relation (rule 6), a set of one table's keys (rule 3)."""
    for edge in cluster.edges:
        for column in (c for pair in edge.keys for c in pair):
            lacking = planned.estimates[id(cluster.relations[column.relation].root)].columns[column.ordinal].lacking
            if lacking is not None:
                return ".".join(lacking)
    for relation in cluster.relations:
        for node in preorder(relation.root):
            if node.kind == "GpuFilter":
                columns = planned.estimates[id(node.children[0])].columns
                for at in sorted({int(i) for i in re.findall(r"@(\d+)", node.fields["predicate"])}):
                    if columns[at].lacking is not None:
                        return ".".join(columns[at].lacking)
    return next((name for name, kind in asked.items() if kind == "unknown"), None)


def _rests_on_default(cluster: MultiJoin, plan: EngineNode, stats, lanes: int, tree, planned: Estimator,
                      known: dict[str, Estimate] | None, overlay: dict[int, Estimate] | None) -> bool:
    """Whether the cluster's oriented tree moves when one marked relation's defaults are scaled."""
    for relation in cluster.relations:
        if not planned.estimates[id(relation.root)].defaults:
            continue
        nodes = frozenset(id(node) for node in preorder(relation.root))
        for factor in FACTORS:
            scaled = estimator(plan, stats, known, scaled=(nodes, factor), overlay=overlay)
            if solved(cluster, SetEstimates(cluster, scaled, Fidelity.ENGINE), lanes)[2] != tree:
                return True
    return False
