"""`flow.py`: the streams of a tree, where each one stops, and the builds on its path."""

import small_trees  # noqa: F401
import trees
from flow import Flow
from harness import main
from join_session import session_bytes
from small_trees import query, scan


def names(nodes):
    return [n.kind for n in nodes]


SEMI = (
    "GpuUnload | 1 8\n"
    "  GpuHashJoin: join_type=Inner, on=[(c@0, o@0)], lanes=1 | 5 40\n"
    "    GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("c", ["c"], depth=3) + "\n"
    "    GpuHashJoin: join_type=LeftSemi, on=[(o@0, l@0)], lanes=1 | 7 56\n"
    "      GpuCoalesceAllBatches: lanes=1 | 10 80\n"
    "        GpuFilter: predicate=o@0 > 1, lanes=1 | 10 80\n"
    + scan("o", ["o"], depth=5) + "\n"
    + scan("l", ["l"], groups=3, depth=3))


def test_a_stream_stops_at_a_build_and_a_build_counts_its_hash_table():
    flow = Flow(query("q1", SEMI))
    c, o, _ = flow.scans
    assert (c.sink.kind, c.sink.bytes) == ("build", 800 + 16 * 100)
    assert names(o.nodes) == ["GpuFilter"]
    assert (o.sink.kind, o.sink.bytes) == ("build", 80 + 16 * 10 + 10)
    assert o.sink.node.kind == "GpuCoalesceAllBatches"


def test_a_semi_join_gives_its_rows_when_the_probe_ends():
    """The scan of `l` needs the build of `o`, and not the build of `c` above the semi join. The
    rows of the semi join then go on as a stream of their own."""
    flow = Flow(query("q1", SEMI))
    c, o, l = flow.scans
    semi = l.sink
    assert (semi.kind, semi.node.fields["join_type"], semi.bytes) == ("finish", "LeftSemi", 56)
    assert [b.node for b in l.builds] == [o.sink.node]
    assert (c.needs, o.needs, l.needs) == (frozenset(), frozenset(), frozenset({o.number}))
    last = semi.reader
    assert [b.node for b in last.builds] == [c.sink.node]
    assert last.sink.kind == "answer"


def test_an_aggregate_and_the_merge_above_it_are_two_stored_results():
    text = ("GpuUnload | 1 8\n"
            "  GpuAggregateBatches: group_by=[a@0], aggs=[], lanes=1 | 2 16\n"
            "    GpuAggregate: group_by=[a@0], aggs=[], lanes=1 | 3 24\n"
            + scan("t", ["a"], depth=3))
    one = Flow(query("q1", text)).scans[0]
    assert (one.sink.kind, one.sink.bytes) == ("state", 24)
    assert (one.sink.reader.sink.kind, one.sink.reader.sink.bytes) == ("state", 16)
    assert one.side == "aggregate"


def test_a_union_s_branches_stop_at_the_same_aggregate():
    text = ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            "    GpuMergePartitions: lanes=1 | 200 1600\n"
            "      GpuUnion: lanes=2 | 200 1600\n"
            + scan("t", ["a"], depth=4) + "\n" + scan("u", ["b"], depth=4))
    t, u = Flow(query("q1", text)).scans
    assert t.sink is u.sink and t.sink.feeders == [t, u]


def test_the_side_of_a_scan():
    flow = Flow(query("q1", SEMI))
    assert [s.side for s in flow.scans] == ["build", "build", "probe"]


def test_session_bytes_are_the_engine_s():
    """`src/plan/join.rs`: a keyed table takes 16 bytes a row, and a join that has a finish 1. A
    RightSemi or a RightAnti also keeps the distinct keys."""
    assert session_bytes("Inner", True, 8, 10) == 160
    assert session_bytes("Inner", False, 0, 10) == 0
    assert session_bytes("RightSemi", True, 8, 10) == 240
    assert session_bytes("Right", True, 8, 10) == 160
    for kind in ("Left", "Full", "LeftSemi", "LeftAnti", "LeftMark"):
        assert session_bytes(kind, True, 8, 10) == 170, kind
    assert session_bytes("Left", False, 0, 10) == 10


def test_every_planned_tree_flows_and_every_node_has_one_place():
    """Each node is a scan, in a stream, or a stored result, so none drops out of a count."""
    for dataset in trees.DATASETS:
        for name in trees.planned(dataset):
            q = trees.recorded_queries(dataset)[name]
            flow = Flow(q)
            seen = {s.source.index for s in flow.scans} | {k.node.index for k in flow.stored}
            seen |= {n.index for s in flow.streams for n in s.nodes}
            assert seen == set(range(len(q.nodes))), (dataset, name)


def joined(kind):
    """A probe of `f` that comes to an aggregate above a join of this kind. The key is one whose
    width the script knows."""
    return Flow(query("q1", "GpuUnload | 1 8\n"
                            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
                            f"    GpuHashJoin: join_type={kind}, on=[(l_orderkey@0, a@0)], lanes=1 | 9 72\n"
                            "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
                            + scan("d", ["l_orderkey"], depth=4) + "\n" + scan("f", ["a"], 2, depth=3)))


def test_a_join_that_gives_build_rows_alone_ends_the_path_of_its_probe():
    for kind in ("LeftSemi", "LeftAnti", "LeftMark"):
        probe = joined(kind).scans[1]
        assert (probe.sink.kind, probe.sink.node.kind) == ("finish", "GpuHashJoin"), kind


def test_a_join_that_gives_probe_rows_lets_them_go_on():
    for kind in ("Inner", "Left", "Right", "Full", "RightSemi", "RightAnti"):
        probe = joined(kind).scans[1]
        assert (probe.sink.kind, names(probe.nodes)) == ("state", ["GpuHashJoin"]), kind


if __name__ == "__main__":
    raise SystemExit(main(globals()))
