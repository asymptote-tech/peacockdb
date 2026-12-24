"""`memory.py`: what one query keeps before, during and after each pass, counted by hand."""

import small_trees  # noqa: F401
from flow import Flow
from harness import main, raises
from memory import QueryMemory
from small_trees import query, scan

# Bytes: the build of c is 800 + 16 * 100 = 2400. The build of o is 80 + 16 * 10 + 10 = 250.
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
C, O, L = 0, 1, 2


def memory(text=SEMI, chunk=10**9):
    return QueryMemory(Flow(query("q1", text)), chunk)


def test_a_scan_is_ready_when_the_builds_on_its_path_are_complete():
    m = memory()
    assert m.ready(m.start) == {C, O}
    after_o = m.step(m.start, (O,), ()).state
    assert m.ready(after_o) == {C, L}
    assert m.ready(m.step(after_o, (C, L), ()).state) == set()


def test_a_scan_that_waits_is_not_fed():
    m = memory()
    with raises(ValueError, "waits"):
        m.step(m.start, (L,), ())


def test_a_build_stays_to_its_last_reader_and_a_state_to_the_stream_it_starts():
    m = memory()
    o = m.step(m.start, (O,), ())
    assert (o.during, o.outputs, o.events, o.after) == (250, {O: 80}, (), 250)
    # The semi join gives its 56 bytes while its build is still there. They wait for c.
    l = m.step(o.state, (L,), ())
    assert (l.during, l.outputs, [e.bytes for e in l.events], l.after) == (250, {L: 0}, [306], 56)
    # The rows of the semi join probe c: 2456 stored and 40 of the join.
    c = m.step(l.state, (C,), ())
    assert (c.during, [e.bytes for e in c.events], c.after) == (2456, [2496], 0)
    assert m.is_done(c.state) and not m.is_done(l.state)


def test_held_rows_stop_before_the_join_that_waits():
    m = memory()
    point = m.hold_point(m.start, L)
    assert (point.bytes, point.rows, point.filtered) == (2400, 300, False)
    held = m.step(m.start, (), ((L, point.passed),))
    assert (held.during, held.outputs, held.events, held.after) == (0, {L: 0}, (), 0)
    assert m.ready(held.state) == {C, O}
    # The build of o completes, the held rows probe it, and the semi join gives its rows.
    o = m.step(held.state, (O,), ())
    assert [(e.kind, e.bytes) for e in o.events] == [("replay", 250), ("finish", 306)]
    assert (o.released, o.after) == ((L,), 56)


TWO_JOINS = (
    "GpuUnload | 1 8\n"
    "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
    "    GpuHashJoin: join_type=Inner, on=[(b@0, f@0)], lanes=1 | 20 160\n"
    "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("b", ["b"], depth=4) + "\n"
    "      GpuHashJoin: join_type=Inner, on=[(a@0, f@0)], lanes=1 | 60 480\n"
    "        GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("a", ["a"], depth=5) + "\n"
    "        GpuFilter: predicate=f@0 > 1, lanes=1 | 200 1600\n"
    + scan("f", ["f"], groups=4, depth=5))


def test_held_rows_pass_the_joins_whose_builds_are_complete():
    """With `a` complete and `b` not, the rows of `f` pass the filter and the first join. The build
    of `a` is then free, though `f` has not ended."""
    m = memory(TWO_JOINS, chunk=240)
    b, a, f = 0, 1, 2
    after_a = m.step(m.start, (a,), ()).state
    point = m.hold_point(after_a, f)
    assert (point.passed, point.bytes, point.filtered) == (1, 480, True)
    held = m.step(after_a, (), ((f, 1),))
    assert (held.during, held.outputs, held.after) == (2400, {f: 1600 + 480}, 0)
    # Held rows go on in chunks of 240 of their 480 bytes, so half of the join's 160 at a time.
    last = m.step(held.state, (b,), ())
    assert [(e.kind, e.bytes) for e in last.events[:1]] == [("replay", 2400 + 8 + 80)]
    assert last.after == 0 and m.is_done(last.state)


def test_held_rows_wait_for_the_work_between_the_last_scan_and_the_build():
    """The build side is an aggregate over `o`. When the scan of `o` ends, its state must first go
    on into the build."""
    m = memory("GpuUnload | 1 8\n"
               "  GpuHashJoin: join_type=Inner, on=[(o@0, l@0)], lanes=1 | 5 40\n"
               "    GpuFilter: predicate=x, lanes=1 | 2 16\n"
               "      GpuAggregate: group_by=[o@0], aggs=[], lanes=1 | 10 80\n"
               + scan("o", ["o"], depth=4) + "\n"
               + scan("l", ["l"], groups=3, depth=2))
    held = m.step(m.start, (), ((1, 0),)).state
    assert [e.kind for e in m.step(held, (0,), ()).events] == ["drain", "replay"]


# The union has the 100 rows of `t` and the 300 of `u`. The join above it gives 640 bytes in all.
UNION = (
    "GpuUnload | 1 8\n"
    "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
    "    GpuHashJoin: join_type=Inner, on=[(d@0, a@0)], lanes=1 | 40 640\n"
    "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("d", ["d"], depth=4) + "\n"
    "      GpuMergePartitions: lanes=1 | 400 3200\n"
    "        GpuUnion: lanes=2 | 400 3200\n"
    "          GpuProject: exprs=[a@0], lanes=1 | 100 800\n"
    + scan("t", ["a"], depth=6) + "\n"
    "          GpuProject: exprs=[a@0], lanes=1 | 300 2400\n"
    + scan("u", ["a"], groups=3, depth=6))


def test_a_scan_below_a_union_makes_only_the_rows_of_its_branch():
    """The union and the merge copy nothing. Of the join, `t` makes a quarter and `u` the rest."""
    m = memory(UNION)
    d, t, u = 0, 1, 2
    after_d = m.step(m.start, (d,), ()).state
    assert m.step(after_d, (t, u), ()).outputs == {t: 800 + 160, u: 2400 + 480}


def test_the_held_rows_of_a_scan_below_a_union_are_those_of_its_branch():
    """The rows of `u` stop at the join above the union, and go on in chunks of half of them."""
    m = memory(UNION, chunk=1200)
    d, t, u = 0, 1, 2
    point = m.hold_point(m.start, u)
    assert (point.bytes, point.rows) == (2400, 300)
    held = m.step(m.start, (), ((u, point.passed),))
    assert held.outputs == {u: 2400}
    assert [(e.kind, e.made) for e in m.step(held.state, (d,), ()).events] == [("replay", 240)]


def test_a_state_below_a_union_goes_on_as_its_branch_alone():
    """Two aggregates of 10 and 30 rows, and a projection of 640 bytes over their union."""
    m = memory("GpuUnload | 1 8\n"
               "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
               "    GpuProject: exprs=[a@0], lanes=1 | 40 640\n"
               "      GpuUnion: lanes=2 | 40 320\n"
               "        GpuAggregate: group_by=[a@0], aggs=[], lanes=1 | 10 80\n"
               + scan("t", ["a"], depth=5) + "\n"
               "        GpuAggregate: group_by=[a@0], aggs=[], lanes=1 | 30 240\n"
               + scan("u", ["a"], groups=3, depth=5))
    events = m.step(m.start, (0, 1), ()).events
    assert [(e.kind, e.made) for e in events[:2]] == [("drain", 160), ("drain", 480)]


# Over two unions: `t` has 100 of the 400 rows of the inner one, and that one 400 of the 800 rows of
# the outer one. The bytes of the branches do not follow their rows. The filter keeps half.
NESTED = (
    "GpuUnload | 1 8\n"
    "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
    "    GpuHashJoin: join_type=Inner, on=[(d@0, a@0)], lanes=1 | 80 640\n"
    "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
    + scan("d", ["d"], depth=4) + "\n"
    "      GpuFilter: predicate=x, lanes=1 | 400 4000\n"
    "        GpuUnion: lanes=2 | 800 8000\n"
    "          GpuUnion: lanes=2 | 400 3600\n"
    "            GpuProject: exprs=[a@0], lanes=1 | 100 1200\n"
    + scan("t", ["a"], depth=7) + "\n"
    "            GpuProject: exprs=[a@0], lanes=1 | 300 2400\n"
    + scan("u", ["a"], groups=3, depth=7) + "\n"
    "          GpuProject: exprs=[a@0], lanes=1 | 400 4400\n"
    + scan("v", ["a"], groups=4, depth=6))


def test_the_share_of_a_branch_is_over_every_union_above_it():
    """`t` brings 1/8 of the rows above both unions: 500 bytes of the filter and 80 of the join."""
    m = memory(NESTED)
    after_d = m.step(m.start, (0,), ()).state
    assert m.step(after_d, (1,), ()).outputs == {1: 1200 + 500 + 80}


def test_held_rows_above_a_union_are_the_share_of_the_branch():
    """The rows of `t` stop after the filter, which copies, above both unions."""
    m = memory(NESTED)
    point = m.hold_point(m.start, 1)
    assert (point.bytes, point.rows) == (500, 50)


def test_held_rows_at_a_union_have_the_bytes_of_the_branch():
    """With no filter, the last copy is the projection below the unions. Its 1200 bytes are not an
    eighth of the 8000 of the outer union."""
    m = memory(NESTED.replace("GpuFilter: predicate=x, lanes=1 | 400 4000",
                              "GpuMergePartitions: lanes=1 | 800 8000"))
    point = m.hold_point(m.start, 1)
    assert (point.bytes, point.rows) == (1200, 100)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
