"""The replan: a build far off its estimate stops the run, the builds made so far
become memory sources, and a new driver runs the plan optimized again — with nothing the old one
started run twice, and the same answer. Where something outside the builds has started, the
replan is refused and the run goes on. Under the engine's fidelity a build lane that got nothing
stays empty through the replan, and the mappings filters in flight swapped are the replan's."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"


from dataclasses import replace

import pyarrow as pa

from ..corpus import ParquetTables, execute, execute_lanes
from ..harness import main
from .test_cardinality import dataset, scan
from .test_multijoin import Q23, _indented
from ...engine.adaptive import BuildDone
from ...plans.engine_nodes import build
from ...plans.engine_plan import parse_plans
from ...engine.node import CpuBackendSelector
from ...fidelity import Fidelity
from ...optimizer.disassembly import reassembled
from ...optimizer.join_order import ordered
from ...optimizer.multijoin import clusters, named, numbered, replaced
from ...optimizer.names import sourced
from .test_in_flight import NESTED as IN_FLIGHT_NESTED, fact_rows
from ...optimizer.cardinality import estimator
from ...optimizer.pipeline import mode_shape
from ...optimizer.replan import WithMaterialized, kept_estimates, run_adaptive
from ...optimizer.rule_r import Condition
from ...optimizer.stages import StagePlanner, stops

# Dates of year 5 with keys 500..599: 100 rows, which the estimator, taking the two columns as
# independent, puts at 1000 · 1/10 · 1/10 = 10.
def year_five(depth):
    pad = "  " * depth
    return (f"GpuCoalesceAllBatches: lanes=1, batches=single, schema=[dk:Int64]\n"
            f"{pad}  GpuFilter: predicate=((y@1 = 5) AND (dk@0 >= 500)) AND (dk@0 < 600), projection=[dk@0], "
            f"lanes=1, batches=multiple, schema=[dk:Int64]\n"
            f"{pad}    {scan('dates', ['dk', 'y'])}")


L = "lanes=1, batches=multiple"
# spread builds first and is set; the year's dates then build under it, in its probe.
NESTED = f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(pk@0, dk@0)], projection=[dk@1, sk@2], {L}, schema=[dk:Int64, sk:Int64]
    GpuCoalesceAllBatches: lanes=1, batches=single, schema=[pk:Int64]
      {scan('spread', ['pk'])}
    GpuHashJoin: join_type=Inner, on=[(dk@0, sk@0)], {L}, schema=[dk:Int64, sk:Int64]
      {year_five(3)}
      {scan('sales', ['sk'])}
"""
# The union's left input streams to the sink before the year's dates are built on its right.
UNION = f"""GpuUnload
  GpuMergePartitions: {L}, schema=[dk:Int64]
    GpuUnion: lanes=2, batches=multiple, schema=[dk:Int64]
      {scan('spread', ['pk']).replace('schema=[pk:Int64]', 'schema=[dk:Int64]')}
      GpuHashJoin: join_type=Inner, on=[(dk@0, sk@0)], projection=[dk@0], {L}, schema=[dk:Int64]
        {year_five(4)}
        {scan('sales', ['sk'])}
"""
# The customers with orders, run whole as the semi join's build, then the year's dates, which stop
# the run: the replan reads that build from memory and the cluster inside it with it.
SEMI = f"""GpuUnload
  GpuHashJoin: join_type=RightSemi, on=[(ck@0, dk@0)], {L}, schema=[dk:Int64, sk:Int64]
    GpuAggregateBatches: group_by=[ck@0], aggs=[], lanes=1, batches=single, schema=[ck:Int64]
      GpuHashJoin: join_type=Inner, on=[(ck@0, ok@0)], projection=[ck@0], {L}, schema=[ck:Int64]
        GpuCoalesceAllBatches: lanes=1, batches=single, schema=[ck:Int64]
          {scan('cust', ['ck'])}
        {scan('orders', ['ok'])}
    GpuHashJoin: join_type=Inner, on=[(dk@0, sk@0)], {L}, schema=[dk:Int64, sk:Int64]
      {year_five(3)}
      {scan('sales', ['sk'])}
"""


def adaptive_run(text):
    """The run, and again reading ahead: the same answer, the same replans at the same events."""
    stats = dataset()
    tables = ParquetTables(stats.directory)
    plan = named(parse_plans(f"== q\n{text}", "test")["q"])
    want, _ = execute(build(plan, tables))
    runs = [run_adaptive(plan, stats, tables, lanes=1, selector=CpuBackendSelector(), prefetch=ahead)
            for ahead in (False, True)]
    for run in runs:
        got = sorted(row for batch in run.results for row in batch.frame.itertuples(index=False))
        assert got == sorted(want.itertuples(index=False))
    stops = [[(d.stopped and d.stopped.rows, d.steps) for d in run.drivers] for run in runs]
    assert stops[0] == stops[1] and len(runs[0].refused) == len(runs[1].refused)
    return runs[0]


def test_a_build_off_its_estimate_is_replanned_with_every_build_made_so_far_kept():
    run = adaptive_run(NESTED)
    first = run.drivers[0]
    assert isinstance(first.stopped, BuildDone) and first.stopped.rows == 100
    extraction = first.extraction()
    # The year's dates and spread, which its join had set and not probed: all that had started.
    assert sorted(len(frame) for _, lanes in extraction.builds.values() for frame in lanes) == [100, 1000]
    assert first.started <= extraction.covered
    assert sum(node.kind == "GpuMemorySource" for node in _nodes(run.plans[1])) == 2
    assert not run.refused


def test_a_replan_is_refused_where_something_outside_the_builds_has_started():
    run = adaptive_run(UNION)
    assert len(run.drivers) == 1 and [event.rows for event in run.refused] == [100]


def test_a_replanned_cluster_keeps_its_id_when_one_before_it_is_read_from_memory():
    run = adaptive_run(SEMI)
    joins = [[(n.fields["join_type"], n.mj) for n in _nodes(plan) if n.kind == "GpuHashJoin"]
             for plan in run.plans]
    assert joins[0] == [("RightSemi", "MJ1"), ("Inner", "MJ2"), ("Inner", "MJ1")]
    assert {mj for _, mj in joins[1]} == {"MJ1"} and len(joins[1]) == 2
    assert [order.mj for order in run.replans[0].orders] == ["MJ1"]


def test_runs_that_share_their_taken_names_never_give_one_twice():
    # A probe's replans and the main run's name their memory sources from one set.
    stats = dataset()
    tables = ParquetTables(stats.directory)
    plan = named(parse_plans(f"== q\n{NESTED}", "test")["q"])
    taken = set()
    runs = [run_adaptive(plan, stats, tables, lanes=1, selector=CpuBackendSelector(), taken=taken)
            for _ in range(2)]
    names = [[kept.name for kept in replan.kept] for run in runs for replan in run.replans]
    assert names == [["m0", "m1"], ["m2", "m3"]] and taken == {"m0", "m1", "m2", "m3"}


def test_a_kept_build_that_reads_an_earlier_one_is_estimated_by_what_it_measured():
    # A second pass's build may read a first pass's from memory.
    stats = dataset()
    tables = ParquetTables(stats.directory)
    dates = parse_plans(f"== q\nGpuUnload\n  {year_five(1)}\n", "test")["q"].children[0]
    sold = parse_plans(f"""== q
GpuUnload
  GpuHashJoin: join_type=Inner, on=[(dk@0, sk@0)], projection=[sk@1], {L}, schema=[sk:Int64]
    GpuMemorySource: name=p0, lanes=1, batches=single, schema=[dk:Int64]
    {scan('sales', ['sk'])}
""", "test")["q"].children[0]
    first = execute_lanes(build(dates, tables))
    second = execute_lanes(build(sold, WithMaterialized(tables, {"p0": first})))
    estimates = kept_estimates({"p0": (dates, first), "p1": (sold, second)}, stats)
    assert [estimates[name].rows for name in ("p0", "p1")] == [100, sum(len(frame) for frame in second)]


# Three dates of year 5, estimated at 1000 · 3/1000 · 1/10 = 0.3: a build three times its estimate,
# on four lanes hashed on its key, at least one of them left with nothing.
FOUR_LANES = f"""GpuUnload
  GpuMergePartitions: {L}, schema=[dk:Int64, sk:Int64]
    GpuHashJoin: join_type=Inner, on=[(dk@0, sk@0)], lanes=4, batches=multiple, schema=[dk:Int64, sk:Int64]
      GpuCoalesceAllBatches: lanes=4, batches=single, hashed_on=[dk@0], schema=[dk:Int64]
        GpuEmitPartitions: hash=[dk@0], lanes=4, batches=multiple, hashed_on=[dk@0], schema=[dk:Int64]
          GpuFilter: predicate=((dk@0 >= 500) AND (dk@0 < 503)) AND (y@1 = 5), projection=[dk@0], {L}, schema=[dk:Int64]
            {scan('dates', ['dk', 'y'])}
      GpuEmitPartitions: hash=[sk@0], lanes=4, batches=multiple, hashed_on=[sk@0], schema=[sk:Int64]
        {scan('sales', ['sk'])}
"""


def test_a_replan_under_the_engine_s_fidelity_keeps_a_build_lane_that_got_nothing():
    stats = dataset()
    tables = ParquetTables(stats.directory)
    plan = named(parse_plans(f"== q\n{FOUR_LANES}", "test")["q"])
    want, _ = execute(build(plan, tables))
    run = run_adaptive(plan, stats, tables, 4, CpuBackendSelector(), fidelity=Fidelity.ENGINE)
    [(_, lanes)] = run.drivers[0].extraction().builds.values()
    assert any(frame is None for frame in lanes) and sum(len(frame) for frame in lanes if frame is not None) == 3
    assert [kept.rows for replan in run.replans for kept in replan.kept] == [3]
    got = sorted(row for batch in run.results for row in batch.frame.itertuples(index=False))
    assert got == sorted(want.itertuples(index=False)) and len(got) == 30


def test_a_replan_keeps_the_mappings_filters_in_flight_swapped():
    # The outer build, planted at 100 rows where it makes 4, swaps f onto its groups 1 and 2 and
    # stops the run; the replan orders the cluster again with the build from memory and reads f so.
    stats = dataset(2, {"f": pa.table({"k": list(range(1, 9)), "x": list(range(10, 90, 10))}),
                        "d": pa.table({"k": list(range(1, 9)), "c": list(range(1, 9))})})
    tables = ParquetTables(stats.directory)
    plan = numbered(named(parse_plans(f"== q\n{IN_FLIGHT_NESTED}", "test")["q"]))
    outer = plan.children[0].children[0]
    planned = estimator(plan, stats).estimates[id(outer)]
    planner = StagePlanner(stats, tables, mode_shape("tp1-rowgroup"), Condition.NONE, None,
                           overlay={id(outer): replace(planned, rows=100.0)})
    run = run_adaptive(plan, stats, tables, 1, CpuBackendSelector(), fidelity=Fidelity.ENGINE, planner=planner)
    assert len(run.replans) == 1 and len(planner.orderings) == 1
    [scan] = [node for node in _nodes(run.plans[1]) if node.fields.get("table") == "f"]
    assert scan.fields["partition_groups"] == "[[[1],[2]]]"
    assert [cluster.reordered for cluster in planner.orderings[0].clusters] == [True]
    assert fact_rows(run.plans[1], run.drivers[1]) == 4
    assert sorted(row.k for batch in run.results for row in batch.frame.itertuples(index=False)) == [3, 4]


def test_a_survivors_build_line_stops_the_run_where_the_replan_s_test_would():
    # More than twice off, either way, a count under one read as one; nothing outside the builds started.
    line = "build 0,1 keys=k estimated={} rows={} outside_started={}"
    assert stops(line.format(10, 21, "no")) and stops(line.format(21, 10, "no")) and stops(line.format(0, 3, "no"))
    assert not stops(line.format(10, 20, "no")) and not stops(line.format(0, 2, "no"))
    assert not stops(line.format(10, 21, "yes")) and not stops("  scan 2 started survivors=-")
    # A key the plan names by an expression holds spaces (tpcds q59).
    assert stops("build 4,5 keys=s_store_id2,x.d_week_seq2 - Int64(52) estimated=10 rows=21 outside_started=no")


def test_a_replanned_one_row_side_is_a_wall_again():
    stats = dataset(tables={"ms": pa.table({"a": [1, 2, 3]}), "cust": pa.table({"c": [1, 2, 3]}),
                            "ss": pa.table({"sc": [1, 2, 2, 5], "q": [10, 20, 30, 40]})})
    tables = ParquetTables(stats.directory)
    unload = parse_plans(f"== q\nGpuUnload\n{_indented(Q23, 2)}\n", "test")["q"]
    before = reassembled(unload, 1, lambda cluster: ((0, 1), 2))
    [cross] = [node for node in _nodes(before) if node.kind == "GpuCrossJoin"]
    one_row = cross.children[0]
    frames = execute_lanes(build(one_row, tables))
    after = replaced(before, one_row, sourced("m0", one_row))
    [cluster] = clusters(after)
    assert [r.root.kind for r in cluster.relations] == ["GpuCrossJoin", "GpuLoadParquet"]
    assert cluster.one_row_relations == 0
    replanned, _ = ordered(after, stats, 1, known=kept_estimates({"m0": (one_row, frames)}, stats))
    want, _ = execute(build(before, tables))
    got, _ = execute(build(replanned, WithMaterialized(tables, {"m0": frames})))
    assert sorted(map(tuple, got.to_numpy().tolist())) == sorted(map(tuple, want.to_numpy().tolist())) == [
        (3, 10, 1), (3, 20, 2), (3, 30, 2)]


def _nodes(node):
    yield node
    for child in node.children:
        yield from _nodes(child)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
