"""The adaptive loop: run a plan; where a build comes out further than `threshold` times off its
estimate, stop, turn every build the run has made into a `GpuMemorySource`, optimize the plan again
with those sizes known, and run it with a new driver. Nothing but the builds had started, so nothing
runs twice; a replan that would repeat work is refused. A memory source is estimated at its true
size, so a run replans at most once per scan or join no memory source covers when it starts.
A `Planner` says how each plan is estimated, ordered again and observed: FULL's by default, the
stages' under the engine's fidelity (`stages.StagePlanner`), whose builds keep a lane that got
nothing as None and whose scans keep the mapping a filter in flight swapped.
"""

from __future__ import annotations

import itertools
from dataclasses import dataclass, field

import pandas as pd

from ..engine.adaptive import AdaptiveDriver, BuildDone, Extraction, Observer, hashed_names
from ..fidelity import Fidelity
from .cardinality import Estimate, Estimator, estimator, measured
from .cost import whole
from .dynamic_filters import remapped_scans
from ..plans.engine_nodes import build
from ..plans.engine_plan import EngineNode, preorder
from .join_order import ordered
from .multijoin import replaced
from .names import described, described_sources, dropped_by_source, join_words, sourced
from .report import BuildMiss, Kept, Replan
from ..engine.node import BackendSelector
from ..engine.single_partition_driver import BUILD_SLOT
from .stats import Statistics

DEFAULT_THRESHOLD = 2.0


class WithMaterialized:
    """`tables` and the frames by lane of the memory sources a replanned plan reads, by name."""

    def __init__(self, tables, frames: dict[str, list[pd.DataFrame]]):
        self._tables, self._frames = tables, frames

    def __getattr__(self, name):
        return getattr(self._tables, name)

    def materialized(self, name: str) -> list[pd.DataFrame]:
        return self._frames[name]


@dataclass
class AdaptiveRun:
    results: list = field(default_factory=list)
    #: one per plan run, the last one run to its end
    drivers: list[AdaptiveDriver] = field(default_factory=list)
    plans: list[EngineNode] = field(default_factory=list)
    #: builds off their estimate where something outside the builds had started
    refused: list[BuildMiss] = field(default_factory=list)
    #: one per new driver: the build it stopped at, what it kept, the order made again
    replans: list[Replan] = field(default_factory=list)
    #: the memory sources' measured estimates, by name
    known: dict[str, Estimate] = field(default_factory=dict)


class Planner:
    """FULL's: each plan estimated over the statistics and the memory sources, ordered again by
    `join_order.ordered`, and observed by nothing."""

    def __init__(self, stats: Statistics, lanes: int):
        self.stats, self.lanes = stats, lanes

    def estimated(self, plan: EngineNode, known: dict[str, Estimate]) -> Estimator:
        return estimator(plan, self.stats, known)

    def ordered(self, plan: EngineNode, known: dict[str, Estimate]) -> tuple[EngineNode, tuple]:
        """The plan ordered again with `known`, and the DPhyp calls its `Replan` records."""
        plan, orders = ordered(plan, self.stats, self.lanes, known=known)
        return plan, tuple(orders)

    def observer(self, plan: EngineNode, planned: Estimator) -> Observer | None:
        return None


def run_adaptive(plan: EngineNode, stats: Statistics, tables, lanes: int, selector: BackendSelector,
                 budget: int | None = None, threshold: float = DEFAULT_THRESHOLD,
                 prefetch: bool = False, kept: dict | None = None, taken: set[str] | None = None,
                 fidelity: Fidelity = Fidelity.PANDAS, planner: Planner | None = None) -> AdaptiveRun:
    """`plan` run to its answer, replanned where a build is off by more than `threshold`; `lanes`
    is the mode's, for the joins a replan makes anew. `kept` are the memory sources `plan` may
    read — the builds dynamic filters' probe plans made — by name: (side, frames). `taken` are the
    names other runs of the query gave their memory sources; this run's join them. Each driver
    runs at `fidelity` and hands its `BuildDone`s to the observer `planner` gives its plan; a
    replan carries the mappings that observer swapped into the plan it orders again."""
    planner = planner or Planner(stats, lanes)
    run, frames = AdaptiveRun(), {name: lanes for name, (_, lanes) in (kept or {}).items()}
    known = run.known
    known.update(kept_estimates(kept or {}, stats))
    while True:
        planned = planner.estimated(plan, known)

        def stops(event) -> bool:
            if not isinstance(event, BuildDone):
                return False
            miss = _miss(event, planned, fidelity)
            if miss.q_error <= threshold:
                return False
            if driver.extraction() is None:
                run.refused.append(miss)
                return False
            return True

        driver = AdaptiveDriver(plan, build(plan, WithMaterialized(tables, frames), fidelity=fidelity), selector,
                                budget, stops, prefetch=prefetch, fidelity=fidelity,
                                observer=planner.observer(plan, planned))
        run.plans.append(plan)
        run.drivers.append(driver)
        run.results = driver.run()
        if driver.stopped is None:
            return run
        made = {}
        swapped = _swapped(plan, driver)
        plan = _with_memory_sources(plan, driver.extraction(), planned, known, frames,
                                    set() if taken is None else taken, made)
        plan = remapped_scans(plan, swapped)
        dropped = dropped_by_source(plan, *made.values())
        plan, orders = planner.ordered(plan, known)
        kept = tuple(Kept(name, sum(len(frame) for frame in frames[name] if frame is not None),
                          described(side, dropped.get(name, frozenset())), described_sources(side))
                     for name, side in made.items())
        run.replans.append(Replan(_miss(driver.stopped, planned, fidelity), kept, orders))


def kept_estimates(kept: dict, stats: Statistics) -> dict[str, Estimate]:
    """The measured estimates of builds kept as memory sources, by name — `kept` as
    `dynamic_filters.apply` returns it: (the side they replace, their frames by lane), in the
    order made, so a side that reads an earlier one from memory is estimated over it."""
    known = {}
    for name, (side, lanes) in kept.items():
        known[name] = measured(estimator(side, stats, known).estimates[id(side)], lanes, hashed_names(side))
    return known


def _with_memory_sources(plan: EngineNode, extraction: Extraction, planned: Estimator,
                         known: dict[str, Estimate], frames: dict, taken: set[str], made: dict[str, EngineNode]
                         ) -> EngineNode:
    """`plan` with each extracted build's side a memory source over its frames, laid out as the
    side was; `known`, `frames` and `taken` gain them by name, and `made` each side. A side that is
    one already stays."""
    for join, lanes in extraction.builds.values():
        side = join.children[BUILD_SLOT]
        if side.kind == "GpuMemorySource":
            continue
        name = next(f"m{n}" for n in itertools.count(len(frames)) if f"m{n}" not in taken | frames.keys())
        taken.add(name)
        known[name] = measured(planned.estimates[id(side)], lanes, hashed_names(side))
        frames[name] = lanes
        made[name] = side
        plan = replaced(plan, side, sourced(name, side))
    return plan


def _swapped(plan: EngineNode, driver: AdaptiveDriver) -> dict[int, list]:
    """The mappings `driver`'s observer swapped, by `id` of the scan in `plan`."""
    return {id(node): driver.mappings[driver.engine_ids[id(node)]] for node in preorder(plan)
            if driver.engine_ids[id(node)] in driver.mappings}


def _miss(event: BuildDone, planned: Estimator, fidelity: Fidelity) -> BuildMiss:
    """The build against its estimate, whole under the engine's fidelity, as the engine rounds it."""
    join = event.join
    estimate = planned.estimates[id(join.children[BUILD_SLOT])].rows
    return BuildMiss(join_words(join), event.rows, whole(estimate) if fidelity is Fidelity.ENGINE else estimate,
                     join.mj)
