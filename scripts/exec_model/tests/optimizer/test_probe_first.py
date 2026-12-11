"""Lost builds run first (`optimizer/probe_first.py`) over toy tables: a candidate lost on the
ordered plan sends every candidate first, a pair a weaker build reaches is no loss and names that
build, a pre-run prunes at plan time with a non-inner join in the cluster and the answer stands,
its measured figures overlay a four-lane build behind the planner's null-key filter, and the bound
admits the pre-runs or none."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

import dataclasses
import math

import pyarrow as pa

from ..harness import main
from .test_cardinality import dataset
from ...optimizer.disassembly import reassembled
from ...optimizer.dynamic_filters import Batching
from ...optimizer.multijoin import clusters, named, numbered
from ...optimizer.names import relation_name
from ...optimizer.probe_first import (is_lost, lost_test, overlaid, planned_pre_runs, probe_first, pruned, ran,
                                      render_probe_first)
from ...optimizer.rule_r import Condition, Ordering, RuledStatistics, ordering
from ...optimizer.pipeline import mode_shape
from ...plans.cost_model import load as load_cost_model
from ...plans.engine_nodes import build
from ...plans.engine_plan import parse_plans, preorder
from ...plans.engine_run import CORPUS_BUDGET, execute
from ...plans.tables import ParquetTables

TABLES = {
    # a fact ordered on k and on j, two rows a row group
    "f": pa.table({"k": list(range(1, 9)), "j": list(range(1, 9)), "x": list(range(10, 90, 10))}),
    "d": pa.table({"k": list(range(1, 9)), "c": list(range(1, 9))}),
    "e": pa.table({"j": list(range(1, 9)), "v": list(range(1, 9))}),
    "g": pa.table({"k": list(range(1, 9))}),
    # a dimension whose first key is NULL
    "n": pa.table({"k": [None, 1, 2, 3, 4, 5, 6, 7], "c": [1, 1, 2, 3, 4, 5, 6, 7]}),
}
ONE = "lanes=1, batches=multiple"
F = (f"GpuLoadParquet: table=f, projections=[k@0, j@1, x@2], partition_groups=[[[0],[1],[2],[3]]], {ONE}, "
     "schema=[k:Int64, j:Int64, x:Int64]")


def dim(table: str, key: str, other: str, predicate: str, depth: int) -> str:
    """`table` filtered by `predicate` to its key, coalesced as a build, at `depth`."""
    pad = "  " * depth
    return (f"GpuCoalesceAllBatches: lanes=1, batches=single, schema=[{key}:Int64]\n"
            f"{pad}  GpuFilter: predicate={predicate}, projection=[{key}@0], {ONE}, schema=[{key}:Int64]\n"
            f"{pad}    GpuLoadParquet: table={table}, projections=[{key}@0, {other}@1], partition_groups=[[[0]]], "
            f"{ONE}, schema=[{key}:Int64, {other}:Int64]")


#: d's k ≤ 2 and e's j ≤ 3, each reaching f: f's group 0 alone survives both
TWO = f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(j@0, j@1)], projection=[k@1, j@2, x@3], {ONE}, schema=[k:Int64, j:Int64, x:Int64]
    {dim("e", "j", "v", "v@1 <= 3", 2)}
    GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@1, j@2, x@3], {ONE}, schema=[k:Int64, j:Int64, x:Int64]
      {dim("d", "k", "c", "c@1 <= 2", 3)}
      {F}
"""


def stats_and_tables():
    stats = dataset({"f": 2}, TABLES)
    return RuledStatistics(stats), ParquetTables(stats.directory)


def written(text: str):
    return numbered(named(parse_plans(f"== q\n{text}", "test")["q"]))


def in_order(plan, tree):
    """`plan`'s one cluster disassembled into `tree`, over its relations by name."""
    [cluster] = clusters(plan)
    index = {relation_name(relation.root).split(" ")[0]: at for at, relation in enumerate(cluster.relations)}

    def mapped(node):
        return index[node] if isinstance(node, str) else (mapped(node[0]), mapped(node[1]))

    return reassembled(plan, 1, lambda _: mapped(tree))


def answer(plan, tables):
    """The rows, each value as text: a NULL reads back as NaN, which equals nothing."""
    got, _ = execute(build(plan, tables), CORPUS_BUDGET)
    return sorted(tuple(str(value) for value in row) for row in got.itertuples(index=False))


def test_one_lost_candidate_sends_every_candidate_first():
    # e builds over f ⋈ d with f as d's build: d no longer reaches f's k, e still reaches its j.
    stats, tables = stats_and_tables()
    plan = written(TWO)
    found = lost_test(plan, in_order(plan, ("e", ("f", "d"))), tables)
    assert [(c.build, [(p.scan, p.column, p.reached_by) for p in c.pairs]) for c in found] == [
        ((0,), [(2, "j", (0,))]), ((1,), [(2, "k", None)])]
    assert is_lost(found)
    pre_runs = planned_pre_runs(plan, found, stats, load_cost_model(), None)
    assert [pre.candidate.build for pre in pre_runs] == [(0,), (1,)]


def test_a_pair_a_weaker_build_reaches_is_no_loss_and_names_that_build():
    # d's keys reach f directly as written; on the other plan d ⋈ g builds over f.
    _, tables = stats_and_tables()
    plan = written(f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@1, j@2, x@3], {ONE}, schema=[k:Int64, j:Int64, x:Int64]
    {dim("d", "k", "c", "c@1 <= 2", 2)}
    {F}
""")
    other = parse_plans(f"""== q
GpuUnload
  GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@1, j@2, x@3], {ONE}, schema=[k:Int64, j:Int64, x:Int64]
    GpuCoalesceAllBatches: lanes=1, batches=single, schema=[k:Int64]
      GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@0], {ONE}, schema=[k:Int64]
        {dim("d", "k", "c", "c@1 <= 2", 4)}
        GpuLoadParquet: table=g, projections=[k@0], partition_groups=[[[0]]], {ONE}, schema=[k:Int64]
    {F}
""", "test")["q"]
    ordinals = {"d": 0, "f": 1, "g": 2}
    other = _with_ordinals(other, ordinals)
    [candidate] = lost_test(plan, other, tables)
    assert [(p.scan, p.column, p.reached_by) for p in candidate.pairs] == [(1, "k", (0, 2))]
    assert not is_lost((candidate,))


def test_a_pre_run_prunes_at_plan_time_with_a_non_inner_join_in_the_cluster():
    # f keeps its rows through a left join to g, then d's keys meet f's k: d's pre-run leaves f its
    # group 0, and the plan ordered over the pruned scan answers as written.
    stats, tables = stats_and_tables()
    plan = written(f"""GpuUnload
  GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@1, x@2, g@3], {ONE}, schema=[k:Int64, x:Int64, g:Int64]
    {dim("d", "k", "c", "c@1 <= 2", 2)}
    GpuHashJoin: join_type=Left, on=[(k@0, k@0)], projection=[k@0, x@2, k@3], {ONE}, schema=[k:Int64, x:Int64, g:Int64]
      GpuCoalesceAllBatches: lanes=1, batches=single, schema=[k:Int64, j:Int64, x:Int64]
        {F}
      GpuFilter: predicate=k@0 >= 2, {ONE}, schema=[k:Int64]
        GpuLoadParquet: table=g, projections=[k@0], partition_groups=[[[0]]], {ONE}, schema=[k:Int64]
""")
    [cluster] = clusters(plan)
    assert cluster.holds_non_inner
    found = lost_test(plan, plan, tables)
    runs = [ran(pre, tables) for pre in planned_pre_runs(plan, found, stats, load_cost_model(), None)]
    pruned_plan, scans = pruned(plan, runs, tables, Batching.ONE_PER_ROW_GROUP)
    assert [(s.scan, s.before, s.after) for s in scans] == [(1, (0, 1, 2, 3), (0,))]
    [scan] = [node for node in preorder(pruned_plan) if node.fields.get("table") == "f"]
    assert scan.fields["partition_groups"] == "[[[0]]]"
    second = ordering(pruned_plan, stats, 1, overlay=overlaid(pruned_plan, runs))
    assert answer(second.plan, tables) == answer(plan, tables) and len(answer(plan, tables)) == 2


def test_the_overlay_runs_through_a_four_lane_build_behind_the_null_key_filter():
    # n's keys ≤ 2 by c: NULL, 1 and 2, three rows; the planner's filter above the merge drops the
    # NULL, so the shuffle and the coalesce hold two.
    stats, tables = stats_and_tables()
    plan = written(f"""GpuUnload
  GpuMergePartitions: {ONE}, schema=[k:Int64, x:Int64]
    GpuHashJoin: join_type=Inner, on=[(k@0, k@0)], projection=[k@1, x@3], lanes=4, batches=multiple, schema=[k:Int64, x:Int64]
      GpuCoalesceAllBatches: lanes=4, batches=single, hashed_on=[k@0], schema=[k:Int64]
        GpuEmitPartitions: hash=[k@0], lanes=4, batches=multiple, hashed_on=[k@0], schema=[k:Int64]
          GpuFilter: predicate=k@0 IS NOT NULL, {ONE}, schema=[k:Int64]
            GpuMergePartitions: {ONE}, schema=[k:Int64]
              GpuFilter: predicate=c@1 <= 2, projection=[k@0], lanes=4, batches=multiple, schema=[k:Int64]
                GpuLoadParquet: table=n, projections=[k@0, c@1], partition_groups=[[[0]],[],[],[]], lanes=4, batches=multiple, schema=[k:Int64, c:Int64]
      GpuEmitPartitions: hash=[k@0], lanes=4, batches=multiple, hashed_on=[k@0], schema=[k:Int64, j:Int64, x:Int64]
        {F}
""")
    [candidate] = lost_test(plan, plan, tables)
    [pre] = planned_pre_runs(plan, (candidate,), stats, load_cost_model(), None)
    assert [node.kind for node in preorder(pre.plan)] == [
        "GpuUnload", "GpuMergePartitions", "GpuFilter", "GpuLoadParquet"]
    [run] = [ran(pre, tables)]
    pruned_plan, _ = pruned(plan, [run], tables, Batching.ONE_PER_LANE)
    overlay = overlaid(pruned_plan, [run])
    side = pruned_plan.children[0].children[0].children[0]
    path = [side, *side.children, *side.children[0].children]
    path += [path[-1].children[0], path[-1].children[0].children[0]]
    assert [node.kind for node in path] == ["GpuCoalesceAllBatches", "GpuEmitPartitions", "GpuFilter",
                                            "GpuMergePartitions", "GpuFilter"]
    figures = [(overlay[id(node)].rows, overlay[id(node)].columns[0].ndv, overlay[id(node)].columns[0].null_share)
               for node in path]
    assert figures == [(2, 2, 0.0)] * 3 + [(3, 2, 1 / 3)] * 2, figures
    assert all(overlay[id(node)].defaults == () for node in path)


def test_the_bound_admits_every_pre_run_or_none():
    stats, tables = stats_and_tables()
    plan = written(TWO)
    first = Ordering(in_order(plan, ("e", ("f", "d"))), plan, (), None)
    shape = mode_shape("tp1-rowgroup")
    found = planned_pre_runs(plan, lost_test(plan, first.plan, tables), stats, load_cost_model(), None)
    shares = sorted(pre.share for pre in found)
    assert 0 < shares[0] < shares[1] < 1
    for bound, admitted in ((shares[1], True), ((shares[0] + shares[1]) / 2, False), (math.inf, True)):
        made = probe_first(first, stats, tables, shape, Condition.NONE, None, load_cost_model(), bound)
        assert made.admitted is admitted and len(made.runs) == (2 if admitted else 0), bound
        assert (made.ordering is not None) is admitted
    made = probe_first(first, stats, tables, shape, Condition.NONE, None, load_cost_model(), math.inf)
    assert answer(made.ordering.plan, tables) == answer(plan, tables)


def test_pre_runs_are_numbered_from_one_by_their_lowest_loader():
    """The engine's multi-plan section numbers pre-run `k` the same build, from 1."""
    stats, tables = stats_and_tables()
    plan = written(TWO)
    first = Ordering(in_order(plan, ("e", ("f", "d"))), plan, (), None)
    made = probe_first(first, stats, tables, mode_shape("tp1-rowgroup"), Condition.NONE, None, load_cost_model(),
                       math.inf)
    heads = [line.split()[:3] for line in render_probe_first(made) if line.startswith("pre-run ")]
    assert [k for _, k, _ in heads] == ["1", "2"], heads
    builds = [min(int(o) for o in build.removeprefix("build=").split(",")) for _, _, build in heads]
    assert builds == sorted(builds), heads


def _with_ordinals(plan, ordinals: dict[str, int]):
    """`plan` with each loader numbered by its table."""
    return dataclasses.replace(plan, children=[_with_ordinals(child, ordinals) for child in plan.children],
                               ordinal=ordinals.get(plan.fields.get("table"), plan.ordinal))


if __name__ == "__main__":
    raise SystemExit(main(globals()))
