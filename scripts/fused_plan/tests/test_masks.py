"""`masks.py`: which readers of a filter can take a mask, and the cost of a projection.

A reader can take it when it uses the rows within the chunk and drops the hidden ones. The
tests have the probe side by join type, a join where nulls are equal, and an aggregate with and
without keys. They also have a projection, a build side and held rows."""

import small_trees  # noqa: F401
import trees
from flow import Flow
from harness import main
from masks import Mask, choose_masks, reader_takes_mask
from small_trees import query, scan

FILTER = "GpuFilter: predicate=x, lanes=1 | 100 1600"
WIDE = ["l_orderkey", "l_suppkey"]


def probed(join, extra="", side="probe", between=()):
    """A filter on one side of a join, `between` nodes above the filter."""
    lines = [f"GpuHashJoin: {join}on=[(a@0, l_orderkey@0)]{extra}, lanes=1 | 5 40"]
    other = scan("b", ["a"], depth=1)
    chain = [f"{'  ' * (i + 1)}{node}" for i, node in enumerate((*between, FILTER))]
    chain.append(scan("lineitem", WIDE, groups=8, depth=len(between) + 2))
    return "\n".join(lines + ([other] + chain if side == "probe" else chain + [other]))


def grouped(keys, extra="", columns=WIDE, between=()):
    chain = [f"{'  ' * (i + 1)}{node}" for i, node in enumerate((*between, FILTER))]
    return "\n".join([f"GpuAggregate: group_by=[{keys}]{extra}, aggs=[count(1) as n], lanes=1 | 5 40",
                      *chain, scan("lineitem", columns, groups=8, depth=len(between) + 2)])


def takes(text):
    q = query("q1", text)
    return reader_takes_mask(next(n for n in q.nodes if n.kind == "GpuFilter"))


def test_the_probe_side_of_a_join_that_drops_the_row():
    for kind in ("Inner", "LeftSemi", "LeftAnti", "Left", "LeftMark", "RightSemi"):
        assert takes(probed(f"join_type={kind}, ")), kind


def test_the_probe_side_of_a_join_that_gives_the_hidden_rows():
    for kind in ("Right", "RightAnti", "Full"):
        assert not takes(probed(f"join_type={kind}, ")), kind


def test_a_join_where_nulls_are_equal():
    for side in ("probe", "build"):
        assert not takes(probed("join_type=Inner, ", ", null_equals_null=true", side)), side


def test_an_aggregate_with_no_group_key():
    assert takes(grouped(""))


def test_an_aggregate_whose_keys_are_all_not_null():
    assert takes(grouped("l_orderkey@0, l_suppkey@1"))


def test_an_aggregate_with_a_key_that_can_be_null():
    assert not takes(grouped("l_orderkey@0, ss_store_sk@1", columns=["l_orderkey", "ss_store_sk"]))


def test_an_aggregate_over_grouping_sets():
    """The engine sets the keys that a set leaves out to null, so a skip of null keys would lose
    every subtotal."""
    assert not takes(grouped("l_orderkey@0", ", grouping_sets=[[], [l_orderkey@0]]"))


def test_a_key_that_an_outer_join_fills_with_nulls():
    text = ("GpuAggregate: group_by=[l_orderkey@1], aggs=[count(1) as n], lanes=1 | 5 40\n"
            "  " + FILTER + "\n"
            "    GpuHashJoin: join_type=Left, on=[(a@0, l_orderkey@0)], lanes=1 | 5 40\n"
            + scan("b", ["a"], depth=3) + "\n" + scan("lineitem", WIDE, depth=3))
    assert not takes(text)


PROJECT = "GpuProject: exprs=[l_orderkey@0, l_suppkey@1 + 1 as s], lanes=1 | 100 1600"


def test_a_projection_is_what_its_own_reader_is():
    assert takes(probed("join_type=Inner, ", between=(PROJECT,)))
    assert takes(probed("join_type=Inner, ", between=(PROJECT, PROJECT)))
    assert not takes(probed("join_type=Right, ", between=(PROJECT,)))
    assert takes(grouped("l_orderkey@0", between=(PROJECT,)))
    assert not takes(grouped("s@1", between=(PROJECT,)))


def test_a_build_side_and_any_other_reader():
    assert not takes(probed("join_type=Inner, ", side="build"))
    for kind in ("GpuCoalesceAllBatches: lanes=1", "GpuSort: by=[], lanes=1", "GpuUnion: lanes=1",
                 "GpuLimit: fetch=1", "GpuFilter: predicate=y", "GpuUnload"):
        assert not takes(f"{kind} | 100 1600\n  {FILTER}\n"
                         + scan("lineitem", WIDE, groups=8, depth=2)), kind
    assert not takes("GpuNestedLoopJoin: join_type=Inner, filter=x, lanes=1 | 5 40\n"
                     + scan("b", ["a"], depth=1) + f"\n  {FILTER}\n"
                     + scan("lineitem", WIDE, groups=8, depth=2))


def masks(text, held=()):
    return choose_masks(Flow(query("q1", text)), dict(held))


def test_a_mask_is_one_bit_per_row_of_the_filter_s_input():
    """800 rows in, 100 bytes of mask in place of 1600 bytes of rows. The join gets 700 rows more."""
    got = masks(probed("join_type=Inner, "))
    assert got == {2: Mask(filter=2, bytes=100, projections=(), hidden_rows=700, saved=1500)}


def test_held_rows_are_copied():
    """The filter's reader is the join that waits, so its rows are kept and not read in the chunk."""
    assert masks(probed("join_type=Inner, "), held={1: 0}) == {}


def test_a_projection_under_a_mask_computes_every_row():
    """The mask saves 1500 bytes, and the projection gives 8 times its 160 bytes: 1120 more."""
    small = "GpuProject: exprs=[l_orderkey@0], lanes=1 | 100 {}"
    got = masks(probed("join_type=Inner, ", between=(small.format(160),)))
    assert got[3].projections == ((2, 1280),) and got[3].saved == 1500 - 1120
    assert masks(probed("join_type=Inner, ", between=(small.format(800),))) == {}


def test_no_mask_of_a_recorded_plan_is_on_a_forbidden_reader():
    for dataset in trees.DATASETS:
        for name in trees.planned(dataset):
            q = trees.recorded_queries(dataset)[name]
            for at in choose_masks(Flow(q), {}):
                assert reader_takes_mask(q.nodes[at]), (dataset, name, at)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
