"""Filters in flight over toy tables: a build's keys swap the mapping of an unstarted scan in its
join's probe region at its `BuildDone`, a scan two builds reach keeps the intersection of their
survivors, the driver refuses a scan outside the region or started, and no survivors leave the
lanes with nothing to read."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

import pathlib
import tempfile
from types import SimpleNamespace

import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq

from ..harness import main
from ...engine.adaptive import AdaptiveDriver
from ...engine.node import CpuBackendSelector
from ...fidelity import Fidelity
from ...optimizer.dynamic_filters import Batching
from ...optimizer.in_flight import BuildRecord, InFlight, ScanFate
from ...optimizer.multijoin import numbered
from ...optimizer.stages import render_survivors
from ...plans.engine_nodes import build
from ...plans.engine_plan import parse_plans, preorder
from ...plans.engine_run import answer
from ...plans.tables import ParquetTables

_DIR = tempfile.TemporaryDirectory()
F = "schema=[k:Int64, x:Int64]"
D = "schema=[k:Int64, c:Int64]"
ONE = "lanes=1, batches=multiple"


def tables() -> ParquetTables:
    """`f`, ordered on `k` = 1…8 in four row groups of two; `d`, the same keys with `c` = k."""
    for name, frame in (("f", pd.DataFrame({"k": range(1, 9), "x": range(10, 90, 10)})),
                        ("d", pd.DataFrame({"k": range(1, 9), "c": range(1, 9)}))):
        path = pathlib.Path(_DIR.name) / f"{name}.parquet"
        if not path.exists():
            pq.write_table(pa.Table.from_pandas(frame, preserve_index=False), path, row_group_size=2)
    return ParquetTables(pathlib.Path(_DIR.name))


def dimension(predicate: str, depth: int) -> str:
    """`d` filtered by `predicate`, coalesced into the batch a join builds from, at `depth`."""
    pad = "  " * depth
    return (f"{pad}GpuCoalesceAllBatches: lanes=1, batches=single, {D}\n"
            f"{pad}  GpuFilter: predicate={predicate}, {ONE}, {D}\n"
            f"{pad}    GpuLoadParquet: table=d, projections=[k@0, c@1], partition_groups=[[[0,1,2,3]]], {ONE}, {D}")


FACT = f"GpuLoadParquet: table=f, projections=[k@0, x@1], partition_groups=[[[0],[1],[2],[3]]], {ONE}, {F}"


def joined(predicate: str) -> str:
    return f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@2, x@3], {ONE}, {F}
{dimension(predicate, 2)}
    {FACT}
"""


#: an outer build keeping k 3…6, an inner one k 1…4: f reads group 1 alone
NESTED = f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@2, x@3], {ONE}, {F}
{dimension("(c@1 >= 3) AND (c@1 <= 6)", 2)}
    GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@2, x@3], {ONE}, {F}
{dimension("c@1 <= 4", 3)}
      {FACT}
"""


def run(text: str, filtering: bool = True):
    plan = numbered(parse_plans(f"== q\n{text}", "test")["q"])
    observer = InFlight(plan, tables(), Batching.ONE_PER_ROW_GROUP, _estimates(plan), filtering)
    driver = AdaptiveDriver(plan, build(plan, tables(), fidelity=Fidelity.ENGINE), CpuBackendSelector(),
                            fidelity=Fidelity.ENGINE, observer=observer)
    return plan, observer, driver, answer(driver.run())


def _estimates(plan):
    """Every node at ten rows: the records carry the estimate, nothing here reads it."""
    from ...optimizer.cardinality import Estimate

    found, stack = {}, [plan]
    while stack:
        node = stack.pop()
        found[id(node)] = Estimate(10.0, ())
        stack.extend(node.children)
    return found


def fact_rows(plan, driver) -> int:
    """The rows `f`'s scan read."""
    [scan] = [node for node in preorder(plan) if node.fields.get("table") == "f"]
    return sum(rows for lane in driver.emitted[driver.engine_ids[id(scan)]] for rows, _ in lane)


def test_a_build_swaps_the_mapping_of_an_unstarted_scan_in_its_probe_region():
    plan, observer, driver, got = run(joined("c@1 <= 2"))
    assert sorted(got["k"]) == [1, 2]
    [record] = observer.records
    assert record.build == (0,) and record.keys == ("k",) and record.rows == 2 and record.estimated == 10
    assert record.scans == (ScanFate(1, False, (0,)),), record.scans
    assert (observer.filters, observer.pruned) == (1, 1)
    assert fact_rows(plan, driver) == 2


def test_a_scan_two_builds_reach_keeps_the_intersection_of_their_survivors():
    plan, observer, driver, got = run(NESTED)
    assert sorted(got["k"]) == [3, 4]
    outer, inner = observer.records
    assert outer.scans == (ScanFate(1, False), ScanFate(2, False, (1, 2))), outer.scans
    assert inner.scans == (ScanFate(2, False, (1,)),), inner.scans
    assert observer.pruned == 2 and fact_rows(plan, driver) == 2


def test_no_survivors_leave_the_lanes_nothing_to_read():
    plan, observer, driver, got = run(joined("c@1 > 100"))
    assert len(got) == 0 and observer.records[0].scans == (ScanFate(1, False, ()),)
    assert fact_rows(plan, driver) == 0


def test_the_driver_refuses_a_scan_outside_the_probe_region_or_started():
    plan, _, driver, _ = run(joined("c@1 <= 2"))
    join = plan.children[0]
    dim, fact = join.children[0].children[0].children[0], join.children[1]
    assert driver.swap(join, dim, [[[0]]]) == "outside the probe region"
    assert driver.swap(join, fact, [[[0]]]) == "started"


def test_an_observer_that_does_not_filter_records_each_build_and_swaps_nothing():
    plan, observer, driver, got = run(joined("c@1 <= 2"), filtering=False)
    assert sorted(got["k"]) == [1, 2]
    [record] = observer.records
    assert record.build == (0,) and record.rows == 2 and record.scans == (ScanFate(1, False),), record
    assert (observer.filters, observer.pruned) == (0, 0) and fact_rows(plan, driver) == 8


def test_a_scan_the_driver_would_not_swap_is_written_skipped_with_its_reason():
    scans = (ScanFate(1, True, None, "started"), ScanFate(2, False, (0, 3)), ScanFate(3, False))
    text = render_survivors(SimpleNamespace(records=[BuildRecord((0,), ("k",), 10, 2, False, scans)]))
    assert text == ("build 0 keys=k estimated=10 rows=2 outside_started=no\n  scan 1 started skipped started\n"
                    "  scan 2 unstarted survivors=0,3\n  scan 3 unstarted untouched\n"), text


if __name__ == "__main__":
    raise SystemExit(main(globals()))
