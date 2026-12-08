"""An engine plan run under `Fidelity.ENGINE`: rows laned by the engine's hash, and the empty case as
the engine answers it (architecture.md, "The scheduling rule") — a scatter emits no empty batch, an
accumulator over no arrival emits nothing but a keyless init's identity row, a join whose build lane
got nothing answers what its type owes, and a sink that received nothing answers one empty batch
under its input columns, recorded as no node's emission. Each beside today's answer under
`Fidelity.PANDAS`, which the switch leaves as it was."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/plans/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.plans"

import json

from ..corpus import execute
from ..harness import main
from .test_engine_nodes import ROWS, SCAN, T, U, tables
from ...fidelity import Fidelity
from ...operators.murmur3 import lane_ids
from ...plans.engine_nodes import build
from ...plans.engine_plan import parse_plans
from ...plans.engine_run import render_run

ENGINE, PANDAS = Fidelity.ENGINE, Fidelity.PANDAS
#: `t` on two lanes, the second reading nothing
LOPSIDED = ("GpuLoadParquet: table=t, projections=[k@0, v@1, s@2], partition_groups=[[[0,1,2,3]],[]], "
            f"lanes=2, batches=multiple, {T}")


def ran(tree: str, fidelity: Fidelity):
    """The answer, and per node in pre-order its kind and `batch_rows`."""
    plan = parse_plans(f"== q\n{tree}\n", "test")["q"]
    got, driver = execute(build(plan, tables(), fidelity=fidelity), fidelity=fidelity)
    lines = render_run(plan, driver, fidelity).splitlines()[1:]
    nodes = [(kind.split(":")[0].strip(), json.loads(detail.split("batch_rows=")[1].split()[0]))
             for kind, detail in zip(lines[::2], lines[1::2])]
    return got, nodes


def test_a_scatter_lanes_each_row_by_the_engine_s_hash():
    tree = f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {T}
    GpuEmitPartitions: hash=[s@2, k@0], lanes=4, batches=multiple, hashed_on=[s@2, k@0], {T}
      GpuMergePartitions: lanes=1, batches=multiple, {T}
        {SCAN}"""
    _, nodes = ran(tree, ENGINE)
    lanes = lane_ids(ROWS, ["s", "k"], ["Utf8", "Int64"], 4)
    assert [sum(lane) for lane in nodes[2][1]] == [int((lanes == lane).sum()) for lane in range(4)]
    # No empty batch leaves a scatter, under either fidelity.
    assert all(0 not in lane for lane in nodes[2][1])
    _, pandas = ran(tree, PANDAS)
    assert [sum(lane) for lane in pandas[2][1]] != [sum(lane) for lane in nodes[2][1]]


def test_an_accumulator_over_no_arrival_emits_nothing():
    tree = f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {T}
    GpuCoalesceAllBatches: lanes=2, batches=single, {T}
      {LOPSIDED}"""
    got, nodes = ran(tree, ENGINE)
    assert nodes[2] == ("GpuCoalesceAllBatches", [[7], []]) and len(got) == 7
    assert ran(tree, PANDAS)[1][2] == ("GpuCoalesceAllBatches", [[7], [0]])
    sorted_ = f"GpuSort: by=[k@0 asc nulls_last], lanes=2, batches=multiple, {T}\n        {LOPSIDED}"
    for accumulator, below in (
            (f"GpuAccumulateBatchesAndSort: by=[k@0 asc nulls_last], lanes=2, batches=single, {T}", sorted_),
            (f"GpuAggregateBatches: group_by=[k@0, v@1, s@2], aggs=[], lanes=2, batches=single, {T}", LOPSIDED)):
        tree = f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {T}
    {accumulator}
      {below}"""
        assert ran(tree, ENGINE)[1][2][1] == [[7], []], accumulator
        assert ran(tree, PANDAS)[1][2][1] == [[7], [0]], accumulator


def test_a_lane_whose_arrivals_held_no_row_still_emits_its_one_batch():
    tree = f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {T}
    GpuCoalesceAllBatches: lanes=2, batches=single, {T}
      GpuFilter: predicate=k@0 > 100, lanes=2, batches=multiple, {T}
        {SCAN}"""
    assert ran(tree, ENGINE)[1][2] == ("GpuCoalesceAllBatches", [[0], [0]])


def test_a_keyless_init_answers_its_identity_row_once_where_nothing_went_out():
    state = "schema=[n:Int64]"
    tree = f"""GpuUnload
  GpuAggregateBatches: group_by=[], aggs=[sum(n@0) as n], lanes=1, batches=single, {state}
    GpuMergePartitions: lanes=1, batches=multiple, {state}
      GpuAggregate: group_by=[], aggs=[count(k@0) as n], lanes=2, batches=multiple, {state}
        GpuFilter: predicate=k@0 > 4, lanes=2, batches=multiple, {T}
          {SCAN}"""
    got, nodes = ran(tree, ENGINE)
    # The first lane's two batches hold k = 5,1 and 4,2: a row, then none, dropped uncalled. The
    # second's holds 3,6,7: a row. No lane is left to answer its identity.
    assert nodes[3] == ("GpuAggregate", [[1], [1]]) and got["n"].tolist() == [3]
    assert ran(tree, PANDAS)[1][3] == ("GpuAggregate", [[1, 1], [1]])
    tree = tree.replace(SCAN, LOPSIDED).replace("k@0 > 4", "k@0 > 100")
    got, nodes = ran(tree, ENGINE)
    # One lane's only arrival held no row; the other got none: each answers the identity once.
    assert nodes[3] == ("GpuAggregate", [[1], [1]]) and got["n"].tolist() == [0]
    assert ran(tree, PANDAS)[1][3] == ("GpuAggregate", [[1], []])


def test_a_grouped_init_over_nothing_answers_nothing():
    state = "schema=[s:Utf8, n:Int64]"
    tree = f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {state}
    GpuAggregate: group_by=[s@2], aggs=[count(k@0) as n], lanes=2, batches=multiple, {state}
      {LOPSIDED}"""
    # t's s holds six values.
    assert ran(tree, ENGINE)[1][2] == ("GpuAggregate", [[6], []])


def join_over_a_lopsided_build(join_type: str) -> str:
    """u's keys 1, 2, 2, 9 probing a build of its k = 2 alone, on two lanes: the engine's hash puts 2
    in lane 0 and 1 and 9 in lane 1, so lane 1's build gets nothing."""
    return f"""GpuUnload
  GpuMergePartitions: lanes=1, batches=multiple, {U}
    GpuHashJoin: join_type={join_type}, on=[(k@0, k@0)], lanes=2, batches=multiple, {U}
      GpuCoalesceAllBatches: lanes=2, batches=single, schema=[k:Int64]
        GpuEmitPartitions: hash=[k@0], lanes=2, batches=multiple, hashed_on=[k@0], schema=[k:Int64]
          GpuFilter: predicate=k@0 = 2, lanes=1, batches=multiple, schema=[k:Int64]
            GpuLoadParquet: table=u, projections=[k@0], partition_groups=[[[0,1]]], lanes=1, batches=multiple, schema=[k:Int64]
      GpuEmitPartitions: hash=[k@0], lanes=2, batches=multiple, hashed_on=[k@0], {U}
        GpuLoadParquet: table=u, projections=[k@0, w@1], partition_groups=[[[0],[1]]], lanes=1, batches=multiple, {U}"""


def test_a_join_whose_build_lane_got_nothing_owes_its_probe_rows_where_its_type_keeps_them():
    got, nodes = ran(join_over_a_lopsided_build("RightAnti"), ENGINE)
    assert nodes[3] == ("GpuCoalesceAllBatches", [[2], []])
    assert sorted(got["k"]) == [1, 9]


def test_a_join_whose_build_lane_holds_no_row_drains_its_probe_where_it_owes_nothing():
    got, nodes = ran(join_over_a_lopsided_build("RightSemi"), ENGINE)
    # Lane 0 answers each of its two probe batches; lane 1 lets its probe batches go uncalled.
    assert nodes[2] == ("GpuHashJoin", [[1, 1], []])
    assert sorted(got["k"]) == [2, 2]


def test_a_sink_that_received_nothing_answers_one_empty_batch_under_its_input_columns():
    tree = """GpuUnload
  GpuEmpty: lanes=1, batches=single, schema=[k:Int64, s:Utf8]"""
    got, nodes = ran(tree, ENGINE)
    assert list(got.columns) == ["k", "s"] and len(got) == 0
    # The empty relation emits no batch, and the answer is no node's emission: the root prints none.
    assert nodes == [("GpuUnload", [[]]), ("GpuEmpty", [[]])]
    assert ran(tree, PANDAS)[1] == [("GpuUnload", [[0]]), ("GpuEmpty", [[0]])]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
