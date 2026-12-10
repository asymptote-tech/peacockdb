"""The build gate under `Fidelity.ENGINE`: a join's lanes set their build only once every lane has
a batch or is done, so `BuildDone` sees the whole build whatever lane finishes last — lanes that
finish at different steps and a lane that gets nothing (on the corpus, `test_build_gate_corpus.py`).
Under `Fidelity.PANDAS` each lane still sets its build as its batch arrives."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/engine/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.engine"

from ..harness import main
from ..plans.test_engine_nodes import T, U, tables
from .mocks import MockSelector, coalesce_all, join, merge_partitions, sink, source
from ...engine.adaptive import AdaptiveDriver, BuildDone
from ...engine.node import CpuBackendSelector
from ...engine.partitioned_driver import PartitionedDriver
from ...engine.plan import Plan
from ...fidelity import Fidelity
from ...plans.engine_nodes import build
from ...plans.engine_plan import parse_plans

HASHED = "lanes=2, batches=multiple, hashed_on=[k@0]"
OUT = "schema=[k:Int64, w:Int64]"


def joined(build_side: str) -> str:
    """A two-lane join building on `build_side`, coalesced, and probing `u` hashed onto its lanes."""
    return f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {OUT}
    GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@0, w@4], lanes=2, batches=multiple, {OUT}
      GpuCoalesceAllBatches: lanes=2, batches=single, hashed_on=[k@0], {T}
{build_side}
      GpuEmitPartitions: hash=[k@0], {HASHED}, {U}
        GpuLoadParquet: table=u, projections=[k@0, w@1], partition_groups=[[[0],[1]]], lanes=1, batches=multiple, {U}
"""


def scattered(groups: str, depth: int, predicate: str | None = None) -> str:
    """`t`'s row groups `groups` on one lane, hashed onto two at `depth`, filtered first by `predicate`."""
    lines = [f"GpuEmitPartitions: hash=[k@0], {HASHED}, {T}"]
    if predicate is not None:
        lines.append(f"  GpuFilter: predicate={predicate}, lanes=1, batches=multiple, {T}")
    lines.append(f"{'  ' * len(lines)}GpuLoadParquet: table=t, projections=[k@0, v@1, s@2], "
                 f"partition_groups={groups}, lanes=1, batches=multiple, {T}")
    return "\n".join("  " * depth + line for line in lines)


#: every row has k = 5, so the scatter sends lane 1 nothing
EMPTY_LANE = joined(scattered("[[[0],[1],[2],[3]]]", 4, "k@0 = 5"))


def adaptive(text: str, observer=None) -> AdaptiveDriver:
    plan = parse_plans(f"== q\n{text}", "test")["q"]
    return AdaptiveDriver(plan, build(plan, tables(), fidelity=Fidelity.ENGINE), CpuBackendSelector(),
                          fidelity=Fidelity.ENGINE, observer=observer)


def steps_of(run, kind: str, call: str) -> list[tuple[int, int]]:
    """(step, lane) of each `call` a node named `kind`… made."""
    return [(event.step, event.lane) for event in run.trace if event.node.startswith(kind) and event.call == call]


def test_lanes_that_finish_at_different_steps_set_their_builds_in_one_step():
    # Lane 0 is built from one batch, lane 1 from three, so lane 0's build is made first.
    def run(fidelity):
        plan = sink("unload", merge_partitions("merge", join(
            "join", coalesce_all("build", source("b", [[1], [1, 1, 1]])), source("p", [[2], [2]]))))
        driver = PartitionedDriver(Plan.build(plan), MockSelector(), fidelity=fidelity)
        driver.run()
        return steps_of(driver, "join", "set_build"), steps_of(driver, "build", "mark_done_and_fetch")

    builds, made = run(Fidelity.ENGINE)
    assert sorted(lane for _, lane in builds) == [0, 1] and len({step for step, _ in builds}) == 1, builds
    assert builds[0][0] > max(step for step, _ in made), (builds, made)
    ungated, _ = run(Fidelity.PANDAS)
    assert len({step for step, _ in ungated}) == 2, ungated


def test_a_lane_that_gets_nothing_is_done_for_the_gate_and_held_as_its_own_entry():
    seen = []
    driver = adaptive(EMPTY_LANE, observer=lambda run, event, lanes: seen.append(lanes))
    driver.run()
    [event] = driver.events
    assert isinstance(event, BuildDone) and event.rows == 1
    [lanes] = seen
    assert len(lanes) == 2 and [lane is None for lane in lanes].count(True) == 1, lanes


if __name__ == "__main__":
    raise SystemExit(main(globals()))
