"""The reference's stages over `written`, each a worker of `reference.generate_reference`, run under
`Fidelity.ENGINE`, the answer held to DuckDB's: `F` the written plan with filters in flight
(`in_flight.InFlight`); `O` the plan ordered under rule R, q20's condition and the guard
(`rule_r.ordering`); `OF` `O`'s plan with filters in flight; `OPF` `O` with lost builds run first
(`probe_first.py`), `OF`'s run where `O`'s plan stands; `stop` `OPF` replanned at a build more than
`DEFAULT_THRESHOLD` times off, `OPF`'s run where none is and nothing ran first. Each writes, beside
its `.costs.txt`, what it decided: `.ordered.txt` per cluster and per node, `.survivors.txt` per
`BuildDone`; `stop` its costs alone (`optimizer.md`, "The reference's stages"). Every figure is a
whole number.
"""

from __future__ import annotations

import dataclasses
import math
import time

from ..engine.node import CpuBackendSelector
from ..fidelity import Fidelity
from ..plans.answers import duckdb_sections, held_to_duckdb
from ..plans.engine_plan import EngineNode, plan_text, preorder, read_plans
from ..plans.engine_run import CORPUS_BUDGET, answer, render_run
from ..plans.goldens import ROOT
from ..plans.tables import ParquetTables
from .cardinality import Estimator, estimator
from .cost import row_width, whole
from .in_flight import InFlight
from ..plans.cost_model import load as load_cost_model
from .pipeline import ModeShape, mode_shape
from .probe_first import probe_first, render_probe_first
from .replan import DEFAULT_THRESHOLD, Planner, run_adaptive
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


def run_probe_first(task, reference):
    return _probed(task, reference, math.inf)


def run_stop(task, reference):
    """`OPF`'s run of the query where it ran nothing first and none of its builds would stop it,
    else `OPF`'s made again with the stop. After pre-runs, `OPF`'s survivors may be `OF`'s, whose
    estimates lack the pre-runs' figures."""
    from ..reference import StageRun, reused_section

    made = reused_section(reference, task.bench, "OPF", task.mode, task.query, "costs.txt")
    survivors = reused_section(reference, task.bench, "OPF", task.mode, task.query, "survivors.txt")
    if "probes=0" in _fired(made).split() and not any(stops(line) for line in survivors.splitlines()):
        return StageRun(task, 0.0, "", "", None, {}, _fired(made) + " stops=0\n", reused=made)
    return dataclasses.replace(_probed(task, reference, DEFAULT_THRESHOLD), files={})


WORKERS = {"F": run_filters, "O": run_order, "OF": run_order_filters, "OPF": run_probe_first, "stop": run_stop}


def reads_samples(stage: str) -> bool:
    return stage in WORKERS and CONDITION is Condition.SAMPLED


def _setting(task, condition: Condition):
    """The query's written plan, and the statistics, tables, mode and samples its stage reads."""
    data = ROOT / f"{task.bench}.sf1"
    written = read_plans(ROOT / "goldens" / f"{task.bench}.sf1" / f"{task.mode}.plans.txt")[task.query]
    samples = Samples.load(samples_path(data)) if condition is Condition.SAMPLED else None
    return written, RuledStatistics(Statistics(data)), ParquetTables(data), mode_shape(task.mode), samples


def _stage(task, order: bool, in_flight: bool, condition: Condition | None = None):
    condition = CONDITION if condition is None else condition
    written, stats, tables, shape, samples = _setting(task, condition)
    start = time.monotonic()
    ordered, _, text = decided(written, stats, shape.lanes, condition, samples, order)
    planner = StagePlanner(stats, tables, shape, condition, samples, filtering=in_flight)
    return _ran(task, written, ordered.plan, planner, math.inf, start, {"ordered.txt": text},
                lambda run: fired_line(ordered, planner.observers))


def _probed(task, reference, threshold: float):
    """`OPF` at `threshold`: `OF`'s run where nothing can stop and O's plan stands."""
    from ..reference import StageRun, reused_section

    written, stats, tables, shape, samples = _setting(task, CONDITION)
    start = time.monotonic()
    first, _, text = decided(written, stats, shape.lanes, CONDITION, samples)
    made = probe_first(first, stats, tables, shape, CONDITION, samples, load_cost_model())
    text += "".join(line + "\n" for line in render_probe_first(made))
    ordered = made.ordering if made.admitted else first
    if made.admitted:
        sampled = samples if CONDITION is Condition.SAMPLED else None
        estimates = estimator(ordered.plan, stats, samples=sampled, overlay=made.overlay).estimates
        text += "second order\n" + "".join("  " + line + "\n" for line in
                                            render_ordered(ordered, estimates, CONDITION).splitlines())
    files = {"ordered.txt": text}
    probes = tuple((run.cpu, run.pandas) for run in made.runs)
    if plan_text(ordered.plan) == plan_text(first.plan) and threshold == math.inf:
        # Nothing ran first, or what did left O's plan: OF's run, and the pre-runs paid.
        files["survivors.txt"] = reused_section(reference, task.bench, "OF", task.mode, task.query, "survivors.txt")
        costs = reused_section(reference, task.bench, "OF", task.mode, task.query, "costs.txt")
        return StageRun(task, time.monotonic() - start, "", "", None, files,
                        _fired(costs) + f" probes={len(made.runs)}\n", probes, reused=costs)
    planner = StagePlanner(stats, tables, shape, CONDITION, samples, made.overlay)

    def fired(run) -> str:
        line = fired_line(ordered, planner.observers).rstrip("\n") + f" probes={len(made.runs)}"
        return line + (f" stops={len(run.replans)}\n" if threshold != math.inf else "\n")

    return _ran(task, written, ordered.plan, planner, threshold, start, files, fired, probes)


def _ran(task, written: EngineNode, plan: EngineNode, planner: "StagePlanner", threshold: float, start: float,
         files: dict[str, str], fired, probes: tuple = ()):
    """`plan` run under `planner` to its answer, held to DuckDB's, with its first observer's
    survivors among `files`, and every run a stop cut short."""
    from ..reference import StageRun, output_schema

    run = run_adaptive(plan, planner.stats, planner.tables, planner.lanes, CpuBackendSelector(), CORPUS_BUDGET,
                       threshold=threshold, fidelity=Fidelity.ENGINE, planner=planner)
    files = files | {"survivors.txt": render_survivors(planner.observers[0])}
    try:
        held_to_duckdb(task.bench, task.query, answer(run.results), output_schema(written),
                       duckdb_sections(task.bench)[task.query])
        mismatch = None
    except AssertionError as error:
        mismatch = str(error)
    final, driver = run.plans[-1], run.drivers[-1]
    stopped = tuple((render_run(p, d, Fidelity.ENGINE), render_run(p, d))
                    for p, d in zip(run.plans[:-1], run.drivers[:-1]))
    return StageRun(task, time.monotonic() - start, render_run(final, driver, Fidelity.ENGINE),
                    render_run(final, driver), mismatch, files, fired(run), probes, stopped)


def stops(line: str) -> bool:
    """Whether a `.survivors.txt` build line is more than `DEFAULT_THRESHOLD` times off its estimate
    while only builds had started, as `replan._miss` measures it."""
    if not line.startswith("build ") or not line.endswith("outside_started=no"):
        return False
    # The last three words: a key the plan names by an expression holds spaces.
    words = dict(word.split("=") for word in line.split()[-3:])
    rows, estimate = max(int(words["rows"]), 1), max(int(words["estimated"]), 1)
    return max(rows / estimate, estimate / rows) > DEFAULT_THRESHOLD


def _fired(costs: str) -> str:
    """A costs section's `fired` line, without its end."""
    return next(line for line in costs.splitlines() if line.startswith("fired "))


class StagePlanner(Planner):
    """The stages' run: each plan estimated with the samples q20's `condition` reads and the
    pre-runs' measured `overlay`, ordered again under rule R, the condition and the guard, and
    observed by filters in flight (`filtering`) or by a record of its builds alone. Every observer
    made, and every ordering made again, is kept in turn."""

    def __init__(self, stats, tables, shape: ModeShape, condition: Condition, samples: Samples | None,
                 overlay: dict | None = None, filtering: bool = True):
        super().__init__(stats, shape.lanes)
        self.tables, self.shape, self.condition, self.filtering = tables, shape, condition, filtering
        self.samples = samples if condition is Condition.SAMPLED else None
        self.overlay = overlay or {}
        self.observers: list[InFlight] = []
        self.orderings: list[Ordering] = []

    def estimated(self, plan: EngineNode, known: dict) -> Estimator:
        return estimator(plan, self.stats, known, self.samples, overlay=self.overlay)

    def ordered(self, plan: EngineNode, known: dict) -> tuple[EngineNode, tuple]:
        found = ordering(plan, self.stats, self.lanes, self.condition, self.samples, known=known,
                         overlay=self.overlay)
        self.orderings.append(found)
        return found.plan, ()

    def observer(self, plan: EngineNode, planned: Estimator) -> InFlight:
        self.observers.append(InFlight(plan, self.tables, self.shape.batching, planned.estimates, self.filtering))
        return self.observers[-1]


def decided(written: EngineNode, stats, lanes: int, condition: Condition, samples: Samples | None,
            order: bool = True):
    """What a stage decides before the run, at plan time: the ordering (none for F, which keeps
    `written`'s), the estimates of the plan it runs and its `.ordered.txt` section."""
    ordered = ordering(written, stats, lanes, condition, samples, reorder=order)
    estimates = estimator(ordered.plan, stats, samples=samples if condition is Condition.SAMPLED else None).estimates
    return ordered, estimates, render_ordered(ordered, estimates, condition)


def fired_line(ordered: Ordering, observers: list[InFlight]) -> str:
    """Filters fired and scans pruned over every run, clusters reordered, clusters walled, guard
    reverts at plan time."""
    clusters = ordered.clusters
    reverted = ordered.guard is not None and ordered.guard.reverted
    return (f"fired filters={sum(o.filters for o in observers)} pruned={sum(o.pruned for o in observers)} "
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
