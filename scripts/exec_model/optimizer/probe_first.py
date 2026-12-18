"""Lost builds run first (`optimizer-port-design.md`, 4.2), behind the reference's switch, over the
plan the order made (`rule_r.ordering`), as stage OPF has them: the lost test, each pre-run planned,
priced against `BOUND` and run, its plan-time pruning and its measured figures over the estimates,
and the order made again. The rules are `optimizer.md`'s "Lost builds first (OPF)".
"""

from __future__ import annotations

import json
from dataclasses import dataclass, replace

import pandas as pd

from ..fidelity import Fidelity
from ..plans.cost_model import CostModel
from ..plans.engine_expr import ColumnRef, parse_join_keys, parse_named_exprs, quoted
from ..plans.engine_nodes import build
from ..plans.engine_plan import EngineNode, plan_text, preorder
from ..plans.engine_run import CORPUS_BUDGET, execute, render_run
from .cardinality import Estimate, estimator
from .cost import estimated_cost, whole
from .disassembly import schema_text
from .dynamic_filters import Batching, Builds, Candidate, candidates, remap, remapped_scans, summarize, surviving
from .join_order import SetEstimates
from .multijoin import MultiJoin, clusters, null_key_columns
from .rule_r import Condition, Ordering, ordering
from .samples import Samples
from .stats import Statistics

#: the share of the written plan's estimated cost past which a pre-run is not run: of the corpus's
#: shares, the one that makes OPF's summed cost least, tpcds q85's at `tp1-single`
#: (`llm-wiki/artifacts/prototype-probe/bound.md`)
BOUND = 1192944 / 175402194
_WIRING = frozenset({"GpuCoalesceAllBatches", "GpuEmitPartitions", "GpuMergePartitions"})


@dataclass(frozen=True)
class Pair:
    """A (scan, key column) a candidate reaches on the written plan, the scan by its loader's
    ordinal, and the build of the ordered plan reaching it — the first in pre-order — by its loaders'
    ordinals; None where none does."""

    scan: int
    column: str
    reached_by: tuple[int, ...] | None


@dataclass(frozen=True)
class BuildCandidate:
    """A written plan's build with a filter and no join: its join, its loaders' ordinals, the pairs
    it reaches and the dynamic filters it makes there."""

    join: EngineNode
    build: tuple[int, ...]
    pairs: tuple[Pair, ...]
    filters: tuple[Candidate, ...]


def lost_test(written: EngineNode, ordered: EngineNode, tables) -> tuple[BuildCandidate, ...]:
    """The candidates of `written`, each pair judged on `ordered`, both numbered as one plan."""
    reaching = {}
    for found in candidates(ordered, tables, Builds.FILTERED_OR_JOINED):
        reaching.setdefault((found.scan.ordinal, found.column), _loaders(found.join.children[0]))
    by_join: dict[int, list[Candidate]] = {}
    for found in candidates(written, tables, Builds.FILTERED):
        by_join.setdefault(id(found.join), []).append(found)
    made = []
    for filters in by_join.values():
        pairs = dict.fromkeys((found.scan.ordinal, found.column) for found in filters)
        made.append(BuildCandidate(filters[0].join, _loaders(filters[0].join.children[0]),
                                   tuple(Pair(scan, column, reaching.get((scan, column))) for scan, column in pairs),
                                   tuple(filters)))
    return tuple(sorted(made, key=lambda candidate: candidate.build))


def is_lost(found: tuple[BuildCandidate, ...]) -> bool:
    return any(pair.reached_by is None for candidate in found for pair in candidate.pairs)


@dataclass(frozen=True)
class PathNode:
    """A node from a build side's top down to its relation: the written plan's estimate of it, the
    relation's ordinal of each of its columns, and the relation's columns whose NULL rows the
    planner's null-key filter dropped at or below it."""

    estimate: Estimate
    ordinals: tuple[int, ...]
    dropped: frozenset[int]


@dataclass(frozen=True)
class PreRun:
    """A candidate's pre-run as planned: its plan, the child positions from the written plan's root
    to the build side, the path from there to the relation, the relation's columns it projects and
    the key sets the cluster's edges read, and its estimated cost and the written plan's."""

    candidate: BuildCandidate
    plan: EngineNode
    route: tuple[int, ...]
    path: tuple[PathNode, ...]
    columns: tuple[int, ...]
    key_sets: tuple[tuple[int, ...], ...]
    cost: int
    written_cost: int

    @property
    def share(self) -> float:
        return self.cost / self.written_cost


def planned_pre_runs(written: EngineNode, found: tuple[BuildCandidate, ...], stats: Statistics, model: CostModel,
                     samples: Samples | None) -> tuple[PreRun, ...]:
    """Every candidate's pre-run, its estimates read with `samples` where q20's condition reads them."""
    estimates = estimator(written, stats, samples=samples).estimates
    written_cost = estimated_cost(written, stats, model, samples)
    routes = _routes(written)
    made, every = [], clusters(written)
    for candidate in found:
        cluster = next((c for c in every if any(j is candidate.join for j in c.joins)), None)
        nodes = _path(candidate.join.children[0], cluster)
        path = _path_nodes(nodes, estimates)
        keys = [path[0].ordinals[key.index] for key, _ in parse_join_keys(candidate.join.fields["on"])]
        if cluster is None:
            read, key_sets = keys, [tuple(sorted(set(keys)))]
        else:
            index = next(at for at, relation in enumerate(cluster.relations) if relation.root is nodes[-1])
            read = keys + [c.ordinal for c in SetEstimates(cluster, None).needed(1 << index)]
            key_sets = [tuple(sorted({c.ordinal for pair in edge.keys for c in pair if c.relation == index}))
                        for edge in cluster.edges]
        columns = tuple(sorted(set(read) | path[0].dropped))
        plan = _pre_run_plan(nodes[-1], columns)
        made.append(PreRun(candidate, plan, routes[id(candidate.join)] + (0,), path, columns,
                           tuple(dict.fromkeys(s for s in key_sets if len(s) > 1)),
                           estimated_cost(plan, stats, model, samples), written_cost))
    return tuple(made)


def admitted(pre_runs: tuple[PreRun, ...], bound: float) -> bool:
    """Whether every pre-run is within the bound: all run, or none."""
    return all(pre.share <= bound for pre in pre_runs)


@dataclass(frozen=True)
class PreRunRun:
    """A pre-run run: its rows, each column named by the relation's ordinal, and the run in the
    engine's widths and in pandas' bytes."""

    pre: PreRun
    frame: pd.DataFrame
    cpu: str
    pandas: str


def ran(pre: PreRun, tables) -> PreRunRun:
    frame, driver = execute(build(pre.plan, tables, fidelity=Fidelity.ENGINE), CORPUS_BUDGET, Fidelity.ENGINE)
    frame.columns = list(pre.columns)
    return PreRunRun(pre, frame, render_run(pre.plan, driver, Fidelity.ENGINE), render_run(pre.plan, driver))


@dataclass(frozen=True)
class ScanPruned:
    """A scan the pre-runs' keys reached, by its loader's ordinal: its key columns and its row groups
    before and after."""

    scan: int
    columns: tuple[str, ...]
    before: tuple[int, ...]
    after: tuple[int, ...]


def pruned(written: EngineNode, runs, tables, batching: Batching) -> tuple[EngineNode, tuple[ScanPruned, ...]]:
    """`written` with every scan the runs' candidates reach narrowed to the row groups all their keys
    can meet, laid out by `batching`; and each such scan."""
    kept: dict[int, set[int]] = {}
    scans: dict[int, tuple[EngineNode, list[str]]] = {}
    for run in runs:
        for found in run.pre.candidate.filters:
            summary = summarize(run.frame[run.pre.path[0].ordinals[found.build_key.index]])
            held = set(found.row_groups)
            kept[id(found.scan)] = kept.get(id(found.scan), held) & surviving(found, summary, held, tables)
            scans.setdefault(id(found.scan), (found.scan, []))[1].append(found.column)
    mappings, made = {}, []
    for key, (scan, columns) in scans.items():
        groups = json.loads(scan.fields["partition_groups"])
        before = tuple(sorted({g for lane in groups for batch in lane for g in batch}))
        after = tuple(sorted(kept[key]))
        if len(after) < len(before):
            mappings[key] = remap(groups, list(after), tables.row_counts(scan.fields["table"]), batching)
        made.append(ScanPruned(scan.ordinal, tuple(dict.fromkeys(columns)), before, after))
    return remapped_scans(written, mappings), tuple(sorted(made, key=lambda scan: scan.scan))


def overlaid(plan: EngineNode, runs) -> dict[int, Estimate]:
    """The runs' measured figures over `plan`, the written plan pruned, by `id` of each node from a
    build side's top down to its relation."""
    overlay = {}
    for run in runs:
        node = plan
        for at in run.pre.route:
            node = node.children[at]
        for depth, here in enumerate(run.pre.path):
            node = node.children[0] if depth else node
            overlay[id(node)] = figures(here, run.frame, run.pre.key_sets)
    return overlay


def figures(here: PathNode, frame: pd.DataFrame, key_sets) -> Estimate:
    """A node's measured estimate: the pre-run's rows less those its null-key filters dropped, each
    projected column's NULL share and NDV, at most the rows, each key set's NDV; the estimate's
    lineage, and its NDV at most the rows, for a column the pre-run did not project."""
    kept = frame.dropna(subset=sorted(here.dropped)) if here.dropped else frame
    rows = float(len(kept))
    columns = []
    for column, ordinal in zip(here.estimate.columns, here.ordinals):
        if ordinal in kept.columns:
            values = kept[ordinal]
            columns.append(replace(column, ndv=float(min(values.nunique(), rows)),
                                   null_share=float(values.isna().mean()) if rows else 0.0, lacking=None))
        else:
            columns.append(replace(column, ndv=min(column.ndv, rows)))
    sets = tuple((tuple(sorted(here.ordinals.index(k) for k in key_set)),
                  float(len(kept[list(key_set)].dropna().drop_duplicates())))
                 for key_set in key_sets if all(k in here.ordinals for k in key_set))
    return Estimate(rows, tuple(columns), (), sets)


@dataclass(frozen=True)
class ProbeFirst:
    """What lost builds first decided over one query: its candidates and whether one is lost, the
    pre-runs planned and whether the bound admitted them; where it did, their runs, the scans they
    pruned, the overlay over the pruned plan and the order made again over it."""

    candidates: tuple[BuildCandidate, ...]
    lost: bool
    pre_runs: tuple[PreRun, ...]
    admitted: bool
    runs: tuple[PreRunRun, ...] = ()
    scans: tuple[ScanPruned, ...] = ()
    overlay: dict[int, Estimate] | None = None
    ordering: Ordering | None = None


def planned(first: Ordering, stats: Statistics, tables, condition: Condition, samples: Samples | None,
            model: CostModel, bound: float = BOUND) -> ProbeFirst:
    """What lost builds first decides over `first`, the order made with nothing measured, before
    anything runs: the candidates, the verdict, the pre-runs and the bound's admission."""
    found = lost_test(first.written, first.plan, tables)
    if not is_lost(found):
        return ProbeFirst(found, False, (), False)
    sampled = samples if condition is Condition.SAMPLED else None
    pre_runs = planned_pre_runs(first.written, found, stats, model, sampled)
    return ProbeFirst(found, True, pre_runs, admitted(pre_runs, bound))


def probe_first(first: Ordering, stats: Statistics, tables, shape, condition: Condition, samples: Samples | None,
                model: CostModel, bound: float = BOUND) -> ProbeFirst:
    """Lost builds first over `first` at a mode of `shape`: as `planned`, then where admitted the
    pre-runs run, their pruning, their figures and the order made again."""
    made = planned(first, stats, tables, condition, samples, model, bound)
    if not made.admitted:
        return made
    runs = tuple(ran(pre, tables) for pre in made.pre_runs)
    plan, scans = pruned(first.written, runs, tables, shape.batching)
    overlay = overlaid(plan, runs)
    second = ordering(plan, stats, shape.lanes, condition, samples, overlay=overlay)
    return replace(made, runs=runs, scans=scans, overlay=overlay, ordering=second)


def render_probe_first(made: ProbeFirst, bound: float = BOUND) -> list[str]:
    """`.ordered.txt`'s lines for lost builds first: each candidate and its pairs, the verdict, each
    pre-run's plan, its estimated cost against the bound, its rows estimated and true and its
    measured figures, then the scans pruned."""
    lines = []
    for candidate in made.candidates:
        side = candidate.join.children[0]
        keys = [side.schema[key.index][0] for key, _ in parse_join_keys(candidate.join.fields["on"])]
        lines.append(f"candidate {_ordinals(candidate.build)} keys={','.join(keys)}")
        lines += [f"  pair {pair.scan} {pair.column} "
                  + (f"reached {_ordinals(pair.reached_by)}" if pair.reached_by is not None else "unreached")
                  for pair in candidate.pairs]
    verdict = "reached" if not made.lost else "run" if made.admitted else "bound"
    lines.append(f"verdict {verdict if made.candidates else 'no candidate'}")
    runs = {id(run.pre): run for run in made.runs}
    for at, pre in enumerate(made.pre_runs, 1):
        lines.append(f"pre-run {at} build={_ordinals(pre.candidate.build)} cost={pre.cost} written={pre.written_cost} "
                     f"share_ppm={int(whole(pre.share * 1_000_000))} bound_ppm={_ppm(bound)}")
        lines += ["  " + line for line in plan_text(pre.plan).splitlines()]
        if id(pre) in runs:
            run = runs[id(pre)]
            top = figures(pre.path[0], run.frame, pre.key_sets)
            lines.append(f"  rows estimated={int(whole(pre.path[0].estimate.rows))} true={int(top.rows)}")
            for depth, here in enumerate(pre.path):
                measured = figures(here, run.frame, pre.key_sets)
                ndv = ",".join(str(int(whole(c.ndv))) for c in measured.columns) or "-"
                nulls = ",".join(str(int(whole(c.null_share * 1_000_000))) for c in measured.columns) or "-"
                sets = " ".join(f"({_ordinals(s)})={int(n)}" for s, n in measured.key_sets) or "-"
                lines.append(f"  measured {depth} rows={int(measured.rows)} ndv={ndv} null_ppm={nulls} sets={sets}")
    for scan in made.scans:
        lines.append(f"pruned {scan.scan} {','.join(scan.columns)} {_ordinals(scan.before) or '-'} -> "
                     f"{_ordinals(scan.after) or '-'}")
    return lines


def _ordinals(values) -> str:
    return ",".join(map(str, values))


def _ppm(bound: float) -> str:
    return "inf" if bound == float("inf") else str(int(whole(bound * 1_000_000)))


def _loaders(node: EngineNode) -> tuple[int, ...]:
    return tuple(sorted(n.ordinal for n in preorder(node) if n.kind == "GpuLoadParquet"))


def _routes(plan: EngineNode) -> dict[int, tuple[int, ...]]:
    """Each node's child positions from `plan`'s root, by `id`."""
    found, stack = {}, [(plan, ())]
    while stack:
        node, route = stack.pop()
        found[id(node)] = route
        stack.extend((child, route + (at,)) for at, child in enumerate(node.children))
    return found


def _path(side: EngineNode, cluster: MultiJoin | None) -> list[EngineNode]:
    """`side` down to its cluster's relation; without a cluster, down through wiring, projects that
    pick columns and filters of `IS NOT NULL` alone."""
    roots = {id(relation.root) for relation in cluster.relations} if cluster is not None else set()
    nodes = [side]
    while id(nodes[-1]) not in roots if cluster is not None else _reads_through(nodes[-1]):
        nodes.append(nodes[-1].children[0])
    return nodes


def _reads_through(node: EngineNode) -> bool:
    return node.kind in _WIRING or null_key_columns(node) is not None or _picks(node)


def _picks(node: EngineNode) -> bool:
    return node.kind == "GpuProject" and all(isinstance(e, ColumnRef)
                                             for e, _ in parse_named_exprs(node.fields["exprs"]))


def _path_nodes(nodes: list[EngineNode], estimates: dict[int, Estimate]) -> tuple[PathNode, ...]:
    """Each of `nodes`, the relation last, with its columns' ordinals in the relation and the
    columns a null-key filter above the relation dropped at or below it."""
    ordinals, dropped = tuple(range(len(nodes[-1].schema))), frozenset()
    made = [PathNode(estimates[id(nodes[-1])], ordinals, dropped)]
    for node in reversed(nodes[:-1]):
        if _picks(node):
            ordinals = tuple(ordinals[e.index] for e, _ in parse_named_exprs(node.fields["exprs"]))
        dropped |= {ordinals[k] for k in null_key_columns(node) or ()}
        made.append(PathNode(estimates[id(node)], ordinals, dropped))
    return tuple(reversed(made))


def _pre_run_plan(root: EngineNode, columns: tuple[int, ...]) -> EngineNode:
    """`root` projected to `columns` where it holds more, on one lane, unloaded."""
    node = root
    if columns != tuple(range(len(root.schema))):
        schema = tuple(root.schema[c] for c in columns)
        exprs = "[" + ", ".join(f"{quoted(root.schema[c][0])}@{c}" for c in columns) + "]"
        node = EngineNode("GpuProject", {"exprs": exprs, "lanes": root.fields["lanes"],
                                         "batches": root.fields["batches"], "schema": schema_text(schema)},
                          schema, [root])
    if node.fields["lanes"] != "1":
        node = EngineNode("GpuMergePartitions", {"lanes": "1", "batches": "multiple", "schema": node.fields["schema"]},
                          node.schema, [node])
    return EngineNode("GpuUnload", {}, (), [node])
