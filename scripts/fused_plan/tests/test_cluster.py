"""`cluster.py`: the loaded bytes and the peak of one pass over several queries, counted by hand."""

import small_trees  # noqa: F401
from cluster import Cluster
from flow import Flow
from harness import main
from passes import Tables
from small_trees import GROUP, query, scan
from test_memory import TWO_JOINS
from widths import Widths


def cluster(texts, chunk=10**9):
    queries = {name: query(name, text) for name, text in texts.items()}
    # A scan of `b` alone, outside the cluster, fixes the widths of `ab` and `bc`.
    alone = query("alone", scan("f", "b", 4))
    widths = Widths([s for q in (*queries.values(), alone) for s in q.scans], GROUP)
    return Cluster({n: Flow(q) for n, q in queries.items()}, Tables(widths, chunk))


def counting(table, columns, groups=4):
    """A query that filters `table` to a half and counts."""
    rows = groups * GROUP
    return ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            f"    GpuFilter: predicate=x, lanes=1 | {rows // 2} {rows * 4 * len(columns)}\n"
            + scan(table, columns, groups, depth=3))


def test_a_pass_feeds_every_ready_scan_of_its_table():
    c = cluster({"q1": counting("f", "a"), "q2": counting("f", "b"), "q3": TWO_JOINS})
    done = c.run(c.start, "f", frozenset())
    assert done.fed == (("q1", 0), ("q2", 0))
    assert c.waiting(done.state, "f") == [("q3", 2)]
    assert done.read.bytes == 2 * 4 * 800


def test_the_peak_of_a_pass_has_one_chunk_and_the_outputs_of_one_query():
    """Chunks of two groups: 200 rows of two columns, 3200 bytes. The larger filter of the two
    queries gives 1600 * 2 bytes over four groups, so 1600 per chunk. Two states of 8 bytes."""
    c = cluster({"q1": counting("f", "a"), "q2": counting("f", "ab")}, chunk=3200)
    done = c.run(c.start, "f", frozenset())
    assert (done.parts.stored, done.parts.held) == (16, 0)
    assert (done.parts.chunk, done.parts.outputs, done.parts.query) == (3200, 1600, "q2")
    assert done.peak == 16 + 3200 + 1600


def test_what_another_query_keeps_is_in_the_peak():
    c = cluster({"q1": counting("f", "a"), "q3": TWO_JOINS})
    after = c.run(c.start, "a", frozenset()).state
    assert c.stored_bytes(after) == 2400
    # q1's state 8, q3's build of a 2400, four groups of f for q1 3200, its filter 1600.
    assert c.run(after, "f", frozenset()).peak == 8 + 2400 + 3200 + 1600


def test_a_pass_frees_what_its_scans_read_last_before_the_work_after_it():
    """Only q1 reads the build of 40000 bytes. After the pass over `g`, the projection of q2 gives
    60000 bytes beside its state of 8, and the build is not there."""
    q1 = raw("g", "a", "d").replace("GpuCoalesceAllBatches: lanes=1 | 100 800",
                                    "GpuCoalesceAllBatches: lanes=1 | 0 40000")
    q2 = ("GpuUnload | 1 8\n  GpuProject: exprs=[], lanes=1 | 1 60000\n"
          "    GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n" + scan("g", "a", 4, depth=3))
    c = cluster({"q1": q1, "q2": q2})
    done = c.run(c.run(c.start, "d", frozenset()).state, "g", frozenset())
    assert done.parts.after_pass and done.peak == 60008


def raw(table, columns, build, groups=4):
    """A query whose scan of `table` has no filter, and waits for `build`."""
    size = groups * GROUP * 8 * len(columns)
    return ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            f"    GpuHashJoin: join_type=Inner, on=[(k@0, a@0)], lanes=1 | 1 {size}\n"
            "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
            + scan(build, ["k"], depth=4) + "\n"
            + scan(table, columns, groups, depth=3))


def test_two_scans_with_no_filter_hold_one_copy_of_their_columns():
    """`ab` and `bc` need 6400 bytes each. One copy of `abc` is 9600."""
    c = cluster({"q1": raw("f", "ab", "d"), "q2": raw("f", "bc", "d")})
    both = frozenset({("q1", 1), ("q2", 1)})
    done = c.run(c.start, "f", both)
    assert done.held == both and done.read.bytes == 9600
    assert [(h.members, h.shared, h.bytes) for h in done.state.holds] == [(both, True, 9600)]
    assert done.peak == 9600 + 9600
    # The pass over d completes both builds. The copy goes when the last of its scans ends.
    last = c.run(done.state, "d", frozenset())
    assert last.state.holds == ()
    assert c.is_done(last.state)
    # Builds 2 * 2400, the copy, one state of 8 and the join's output of one query.
    assert last.peak == 2 * 2400 + 9600 + 8 + 6400


def test_a_shared_copy_drops_the_columns_that_no_scan_left_needs():
    """`ab` and `bc` in one copy of 9600 bytes. When q1 ends, `b` and `c` stay: 6400 bytes."""
    c = cluster({"q1": raw("f", "ab", "d"), "q2": raw("f", "bc", "e")})
    held = c.run(c.start, "f", frozenset({("q1", 1), ("q2", 1)})).state
    after = c.run(held, "d", frozenset()).state
    assert [(h.members, h.bytes) for h in after.holds] == [(frozenset({("q2", 1)}), 6400)]


def test_each_scan_holds_its_own_rows_when_that_is_less():
    """`a` and `b` share no column, so one copy saves nothing."""
    c = cluster({"q1": raw("f", "a", "d"), "q2": raw("f", "b", "d")})
    done = c.run(c.start, "f", frozenset({("q1", 1), ("q2", 1)}))
    assert [(len(h.members), h.shared, h.bytes) for h in done.state.holds] == [
        (1, False, 3200), (1, False, 3200)]


WIDER = (
    "GpuUnload | 1 8\n"
    "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
    "    GpuHashJoin: join_type=Inner, on=[(b@0, f@0)], lanes=1 | 20 160\n"
    "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("b", ["b"], depth=4) + "\n"
    "      GpuHashJoin: join_type=Inner, on=[(a@0, f@0)], lanes=1 | 400 6400\n"
    "        GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("a", ["a"], depth=5) + "\n"
    + scan("f", ["b"], groups=4, depth=4))


def test_a_scan_with_no_filter_holds_its_columns_when_a_join_makes_its_rows_wider():
    """The rows before the join with `b` take 6400 bytes, and the columns of `f` 3200. A scan held
    as its columns has passed no join, so the build of `a` stays too."""
    c = cluster({"q1": WIDER})
    after_a = c.run(c.start, "a", frozenset()).state
    done = c.run(after_a, "f", frozenset({("q1", 2)}))
    assert [(h.shared, h.bytes) for h in done.state.holds] == [(True, 3200)]
    assert (done.parts.stored, done.parts.held, done.parts.outputs) == (2400, 3200, 0)
    assert c.stored_bytes(done.state) == 2400
    # The replay runs both joins: 6400 + 160, beside two builds, the held 3200 and a state of 8.
    last = c.run(done.state, "b", frozenset())
    assert last.peak == 2 * 2400 + 3200 + 8 + 6560 and c.is_done(last.state)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
