"""The reference's stages over `written`, each a worker of `reference.generate_reference`, run under
`Fidelity.ENGINE` with no replan (`threshold=math.inf`), the answer held to DuckDB's:

- `F`: the written plan, filters in flight (`in_flight.InFlight`);
- `O`: the plan ordered under rule R, q20's condition and the guard (`rule_r.ordering`);
- `OF`: `O`'s plan, filters in flight.

Each writes, beside its `.costs.txt`, what it decided: `.ordered.txt` per cluster (F's as written)
and per node of the plan run, `.survivors.txt` per `BuildDone` (O's swapping nothing). Every figure
is a whole number.
"""

from __future__ import annotations

import math
import time

from ..engine.node import CpuBackendSelector
from ..fidelity import Fidelity
from ..plans.answers import duckdb_sections, held_to_duckdb
from ..plans.engine_plan import EngineNode, plan_text, preorder, read_plans
from ..plans.engine_run import CORPUS_BUDGET, answer, render_run
from ..plans.goldens import ROOT
from ..plans.tables import ParquetTables
from .cardinality import estimator
from .cost import row_width, whole
from .in_flight import InFlight
from .pipeline import mode_shape
from .replan import run_adaptive
from .rule_r import Condition, ClusterOrder, Ordering, RuledStatistics, ordering
from .samples import Samples, samples_path
from .stats import Statistics

#: q20's condition: the sampled `LIKE`, which every stage's estimates read
CONDITION = Condition.SAMPLED
#: the modes each stage is made at, where not all five
STAGE_MODES = {"O": ("tp1-single",)}


def run_filters(task):
    return _stage(task, order=False, in_flight=True)


def run_order(task):
    return _stage(task, order=True, in_flight=False)


def run_order_filters(task):
    return _stage(task, order=True, in_flight=True)


WORKERS = {"F": run_filters, "O": run_order, "OF": run_order_filters}


def reads_samples(stage: str) -> bool:
    return stage in WORKERS and CONDITION is Condition.SAMPLED


def _stage(task, order: bool, in_flight: bool, condition: Condition | None = None):
    from ..reference import StageRun, output_schema

    condition = CONDITION if condition is None else condition
    data = ROOT / f"{task.bench}.sf1"
    written = read_plans(ROOT / "goldens" / f"{task.bench}.sf1" / f"{task.mode}.plans.txt")[task.query]
    stats, tables, shape = RuledStatistics(Statistics(data)), ParquetTables(data), mode_shape(task.mode)
    samples = Samples.load(samples_path(data)) if condition is Condition.SAMPLED else None
    start = time.monotonic()
    files = {}
    ordered, estimates, files["ordered.txt"] = decided(written, stats, shape.lanes, condition, samples, order)
    plan = ordered.plan
    observer = InFlight(plan, tables, shape.batching, estimates, filtering=in_flight)
    run = run_adaptive(plan, stats, tables, shape.lanes, CpuBackendSelector(), CORPUS_BUDGET, threshold=math.inf,
                       fidelity=Fidelity.ENGINE, observer=observer)
    files["survivors.txt"] = render_survivors(observer)
    try:
        held_to_duckdb(task.bench, task.query, answer(run.results), output_schema(written),
                       duckdb_sections(task.bench)[task.query])
        mismatch = None
    except AssertionError as error:
        mismatch = str(error)
    final, driver = run.plans[-1], run.drivers[-1]
    return StageRun(task, time.monotonic() - start, render_run(final, driver, Fidelity.ENGINE),
                    render_run(final, driver), mismatch, files, fired_line(ordered, observer))


def decided(written: EngineNode, stats, lanes: int, condition: Condition, samples: Samples | None,
            order: bool = True):
    """What a stage decides before the run, at plan time: the ordering (none for F, which keeps
    `written`'s), the estimates of the plan it runs and its `.ordered.txt` section."""
    ordered = ordering(written, stats, lanes, condition, samples, reorder=order)
    estimates = estimator(ordered.plan, stats, samples=samples if condition is Condition.SAMPLED else None).estimates
    return ordered, estimates, render_ordered(ordered, estimates, condition)


def fired_line(ordered: Ordering, observer: InFlight) -> str:
    """Filters fired, scans pruned, clusters reordered, clusters walled, guard reverts."""
    clusters = ordered.clusters
    reverted = ordered.guard is not None and ordered.guard.reverted
    return (f"fired filters={observer.filters} pruned={observer.pruned} "
            f"reordered={0 if reverted else sum(c.reordered for c in clusters)} "
            f"walled={sum(c.walled for c in clusters)} reverts={int(reverted)}\n")


# -- the files -------------------------------------------------------------------------------

def render_ordered(ordered: Ordering, estimates: dict, condition: Condition) -> str:
    lines, guard = [], ordered.guard
    for cluster in ordered.clusters:
        lines.append(f"cluster {cluster.mj} {_verdict(cluster) if guard is not None else 'written'}")
        lines += [f"  relation {_ordinal(ordinal)} {name}" for ordinal, name in cluster.relations]
        lines.append("  asked " + (" ".join(cluster.asked) if cluster.asked else "-"))
        lines.append(f"  condition {condition.value if cluster.condition else '-'} {cluster.condition or '-'}")
        lines.append(f"  order {_tree(cluster.tree, cluster)}")
    if guard is not None:
        lines.append(f"guard {'written' if guard.reverted else 'ordered'} written={guard.written} "
                     f"ordered={guard.ordered}")
    for at, node in enumerate(preorder(ordered.plan)):
        here = estimates[id(node)]
        lines.append(f"node {at} {node.kind} rows={int(whole(here.rows))} "
                     f"width={int(whole(row_width(node.schema, here.columns)))} "
                     f"ndv={','.join(str(int(whole(c.ndv))) for c in here.columns) or '-'} "
                     f"null_ppm={','.join(str(int(whole(c.null_share * 1_000_000))) for c in here.columns) or '-'}")
        lines += [f"  default {predicate}" for predicate in here.defaults]
    if ordered.plan is not ordered.written:
        lines.append("plan")
        lines += ["  " + line for line in plan_text(ordered.plan).splitlines()]
    return "".join(line + "\n" for line in lines)


def render_survivors(observer: InFlight) -> str:
    lines = []
    for record in observer.records:
        lines.append(f"build {','.join(map(str, record.build)) or '-'} keys={','.join(record.keys) or '-'} "
                     f"estimated={record.estimated} rows={record.rows} "
                     f"outside_started={'yes' if record.outside_started else 'no'}")
        for scan in record.scans:
            fate = (f"survivors={','.join(map(str, scan.survivors)) or '-'}" if scan.survivors is not None
                    else f"skipped {scan.skipped}" if scan.skipped is not None else "untouched")
            lines.append(f"  scan {_ordinal(scan.ordinal)} {'started' if scan.started else 'unstarted'} {fate}")
    return "".join(line + "\n" for line in lines) or "no build\n"


def _verdict(cluster: ClusterOrder) -> str:
    if cluster.lack is not None:
        return f"walled {cluster.lack}"
    if cluster.walled:
        return "walled condition"
    return "reordered" if cluster.reordered else "kept"


def _ordinal(ordinal: int | None) -> str:
    return "-" if ordinal is None else str(ordinal)


def _tree(tree, cluster: ClusterOrder) -> str:
    if isinstance(tree, int):
        return _ordinal(cluster.relations[tree][0])
    return f"({_tree(tree[0], cluster)} {_tree(tree[1], cluster)})"
