"""`engine.py`: a plan of the fused-plan script, run over small tables.

Each test plans small recorded trees, runs the plan text, and checks the answers. Every node gives
the rows that its tree records.
"""

import re
from decimal import Decimal as D

import support  # noqa: F401  (the import paths first)
import engine
import small_batch
from engine import Batch, file_types
from harness import main, raises
from small_batch import scan_line
from support import rows
from watch import Watch

#: Sums of the quantities per order key, over 3 chunks of one row group each.
GROUPED = "\n".join([
    "GpuUnload | 6 96",
    "  GpuAccumulateBatchesAndSort: by=[l_orderkey@0 asc nulls_last], lanes=1, batches=single, "
    "sorted_on=[l_orderkey@0 asc nulls_last] | 6 96",
    "    GpuAggregateBatches: group_by=[l_orderkey@0], aggs=[sum(sum(lineitem.l_quantity)@1) as "
    "sum(lineitem.l_quantity)], final=[sum(lineitem.l_quantity)@1], lanes=1, batches=single | 6 96",
    "      GpuAggregate: group_by=[l_orderkey@0], aggs=[sum(l_quantity@1) as sum(lineitem.l_quantity)], "
    "lanes=1, batches=multiple | 6 96",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 4, 3, 12),
])

#: A self join of lineitem: the probe scan waits for the build, so its rows are held.
SELF_JOIN = "\n".join([
    "GpuUnload | 1 16",
    "  GpuAggregateBatches: group_by=[], aggs=[sum(sum(lineitem.l_quantity)@0) as "
    "sum(lineitem.l_quantity)], final=[sum(lineitem.l_quantity)@0], lanes=1, batches=single | 1 16",
    "    GpuAggregate: group_by=[], aggs=[sum(l_quantity@2) as sum(lineitem.l_quantity)], lanes=1, "
    "batches=multiple | 1 16",
    "      GpuHashJoin: join_type=Inner, on=[(l_orderkey@0, l_orderkey@0)], lanes=1, "
    "batches=multiple | 4 96",
    "        GpuCoalesceAllBatches: lanes=1, batches=single | 2 16",
    "          GpuFilter: predicate=l_quantity@1 > 10.00, projection=[l_orderkey@0], lanes=1, "
    "batches=multiple | 2 16",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 6, 3, 12),
    "        GpuFilter: predicate=l_quantity@1 > 2.00, lanes=1, batches=multiple | 10 240",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 5, 3, 12),
])

#: The orders that have a line over 9: a LeftSemi join gives its rows at the end. Its probe filter
#: writes a mask.
SEMI = "\n".join([
    "GpuUnload | 2 64",
    "  GpuAccumulateBatchesAndSort: by=[o_orderkey@0 asc nulls_last], lanes=1, batches=single, "
    "sorted_on=[o_orderkey@0 asc nulls_last] | 2 64",
    "    GpuHashJoin: join_type=LeftSemi, on=[(o_orderkey@0, l_orderkey@0)], lanes=1, "
    "batches=multiple | 2 64",
    "      GpuCoalesceAllBatches: lanes=1, batches=single | 6 192",
    scan_line("orders", ["o_orderkey", "o_orderpriority"], 4, 2, 6),
    "      GpuFilter: predicate=l_quantity@1 > 9.00, projection=[l_orderkey@0], lanes=1, "
    "batches=multiple | 3 2400",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 4, 3, 12),
])

#: A Left join gives its unmatched orders after the last row of the union that probes it. The join
#: gets 3 batches: one per branch of the union, and its 4 unmatched orders. The sort with a fetch
#: keeps up to 3 rows of each batch. These are 2 of the first branch, 1 of the second and 3 of the
#: unmatched, 6 in all.
LEFT = "\n".join([
    "GpuUnload: skip=0, fetch=3 | 3 48",
    "  GpuMergeSortedPartitions: by=[o_orderkey@0 asc nulls_last], fetch=3, lanes=1, batches=single, "
    "sorted_on=[o_orderkey@0 asc nulls_last] | 3 48",
    "    GpuSort: by=[o_orderkey@0 asc nulls_last], fetch=3, lanes=1, batches=multiple, "
    "sorted_on=[o_orderkey@0 asc nulls_last] | 6 96",
    "      GpuHashJoin: join_type=Left, on=[(o_orderkey@0, l_orderkey@0)], "
    "projection=[o_orderkey@0, l_quantity@2], lanes=1, batches=multiple | 7 112",
    "        GpuCoalesceAllBatches: lanes=1, batches=single | 6 48",
    scan_line("orders", ["o_orderkey"], 5, 2, 6),
    "        GpuMergePartitions: lanes=1, batches=multiple | 3 48",
    "          GpuUnion: lanes=2, batches=multiple | 3 48",
    "            GpuProject: exprs=[l_orderkey@0, l_quantity@1], lanes=1, batches=multiple | 2 32",
    "              GpuFilter: predicate=l_quantity@1 < 3.00, lanes=1, batches=multiple | 2 32",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 8, 3, 12),
    "            GpuProject: exprs=[l_orderkey@0, l_quantity@1], lanes=1, batches=multiple | 1 16",
    "              GpuFilter: predicate=l_quantity@1 > 11.00, lanes=1, batches=multiple | 1 16",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 8, 3, 12),
])


#: The lines per order key, over a union of two filters of lineitem. Each branch is one batch of the
#: partial aggregate. The first (quantity under 7) has the keys 1 to 3, the second (over 4) the
#: keys 3 to 6. So the partial aggregate gives 3 + 4 = 7 rows, and the merge 6.
UNION_COUNTED = "\n".join([
    "GpuUnload | 6 96",
    "  GpuAggregateBatches: group_by=[l_orderkey@0], aggs=[sum(count(*)@1) as count(*)], "
    "final=[count(*)@1], lanes=1, batches=single | 6 96",
    "    GpuAggregate: group_by=[l_orderkey@0], aggs=[count(1) as count(*)], lanes=1, "
    "batches=multiple | 7 112",
    "      GpuMergePartitions: lanes=1, batches=multiple | 14 224",
    "        GpuUnion: lanes=2, batches=multiple | 14 224",
    "          GpuFilter: predicate=l_quantity@1 < 7.00, lanes=1, batches=multiple | 6 96",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 6, 3, 12),
    "          GpuFilter: predicate=l_quantity@1 > 4.00, lanes=1, batches=multiple | 8 128",
    scan_line("lineitem", ["l_orderkey", "l_quantity"], 6, 3, 12),
])


def run(trees, chunk=1, budget=10**9):
    text, queries, widths = small_batch.planned(trees, chunk, budget)
    files = small_batch.write_tables(small_batch.folder())
    return text, queries, Batch(text, queries, files, widths, file_types(files)).run()


def answer(result, name):
    schema, frame = result.queries[name].answer
    return rows(frame, schema)


def recorded_rows_kept(queries, result):
    for name, q in queries.items():
        got = [t.rows for t in result.queries[name].tallies]
        assert got == q.rows, (name, got, q.rows)


def test_a_pass_of_several_chunks_aggregates_every_chunk():
    text, queries, result = run({"q1": GROUPED})
    assert " chunks=3 " in text
    assert answer(result, "q1") == [(k, D(s)) for k, s in
                                    zip(range(1, 7), ["3.00", "7.00", "11.00", "15.00", "19.00", "23.00"])]
    recorded_rows_kept(queries, result)


def test_a_scan_gets_the_rows_of_its_own_row_groups_alone():
    some = GROUPED.replace(scan_line("lineitem", ["l_orderkey", "l_quantity"], 4, 3, 12),
                           scan_line("lineitem", ["l_orderkey", "l_quantity"], 4, [0, 2], 8))
    some = some.replace("| 6 96", "| 4 64")
    text, queries, result = run({"q1": some, "q2": SELF_JOIN})
    assert "groups=[0-2]" in text
    assert answer(result, "q1") == [(1, D("3.00")), (2, D("7.00")), (5, D("19.00")), (6, D("23.00"))]
    recorded_rows_kept(queries, result)


def test_held_rows_go_on_when_the_build_side_is_complete():
    text, queries, result = run({"q1": SELF_JOIN})
    assert "  held q1/1 " in text and "  replay q1/1 " in text
    assert answer(result, "q1") == [(D("46.00"),)]
    recorded_rows_kept(queries, result)


def test_a_mask_hides_rows_that_its_join_drops_and_a_semi_join_gives_rows_at_its_end():
    text, queries, result = run({"q1": SEMI})
    assert "mask=yes hides=9" in text and "  finish q1 " in text
    assert answer(result, "q1") == [(5, "2-HIGH"), (6, "5-LOW")]
    recorded_rows_kept(queries, result)
    mask = next(t for t in result.queries["q1"].tallies if t.hidden)
    assert (mask.rows, mask.hidden) == (3, 9)


def test_a_left_join_gives_its_unmatched_rows_after_its_last_probe_row():
    # Alone, every scan of the pass over lineitem filters, and the plan drops rows early.
    text, queries, result = run({"q1": GROUPED, "q2": LEFT})
    assert "share=" in text and "applied=yes" not in text
    assert answer(result, "q2") == [(1, D("1.00")), (1, D("2.00")), (2, None)]
    recorded_rows_kept(queries, result)


def test_a_partial_aggregate_gives_the_groups_of_each_batch_and_merges_them_all():
    _, queries, result = run({"q1": UNION_COUNTED})
    assert answer(result, "q1") == [(1, 2), (2, 2), (3, 4), (4, 2), (5, 2), (6, 2)]
    assert [t.rows for t in result.queries["q1"].tallies][:3] == [6, 6, 7]
    recorded_rows_kept(queries, result)
    # Each batch of the partial aggregate is credited to the line of its branch.
    brought = result.queries["q1"].brought
    assert sorted((line, rows) for (line, node), rows in brought.items() if node == 2) == \
        [("q1/0", 3), ("q1/1", 4)]
    # The partial aggregate keeps a state per chunk of each branch: 2 + 1 + 0, then 0 + 2 + 2.
    states = result.queries["q1"].states
    assert {node: tally.rows for node, tally in states.items()} == {1: 6, 2: 7}


def test_queries_of_one_cluster_share_their_passes():
    text, queries, result = run({"q1": GROUPED, "q2": SELF_JOIN, "q3": SEMI, "q4": LEFT})
    assert text.count(" pass ") < 8
    assert answer(result, "q2") == [(D("46.00"),)]
    recorded_rows_kept(queries, result)
    assert [p.chunks for p in result.passes] == [int(word.split("=")[1]) for line in text.splitlines()
                                                 if line.startswith(" pass ")
                                                 for word in line.split() if word.startswith("chunks=")]


def test_some_queries_alone_read_the_chunks_of_the_whole_plan():
    trees = {"q1": GROUPED, "q2": SELF_JOIN, "q3": SEMI, "q4": LEFT}
    text, queries, widths = small_batch.planned(trees, 1)
    files = small_batch.write_tables(small_batch.folder())
    whole = Batch(text, queries, files, widths, file_types(files)).run()
    alone = Batch(text, queries, files, widths, file_types(files), only={"q3"}).run()
    assert list(alone.queries) == ["q3"] and answer(alone, "q3") == answer(whole, "q3")
    assert [p.chunks for p in alone.passes] == [p.chunks for p in whole.passes]


#: The orders alone, counted: its pass over orders ends it.
COUNTED = "\n".join([
    "GpuUnload | 1 8",
    "  GpuAggregateBatches: group_by=[], aggs=[sum(count(*)@0) as count(*)], final=[count(*)@0], "
    "lanes=1, batches=single | 1 8",
    "    GpuAggregate: group_by=[], aggs=[count(1) as count(*)], lanes=1, batches=multiple | 1 8",
    scan_line("orders", ["o_orderkey"], 3, 2, 6),
])


def test_a_query_is_done_when_its_answer_is_complete_and_its_joins_hold_no_build():
    text, queries, widths = small_batch.planned({"q1": GROUPED, "q3": SEMI, "q4": LEFT, "q5": COUNTED}, 1)
    files = small_batch.write_tables(small_batch.folder())
    batch = Batch(text, queries, files, widths, file_types(files))
    seen, builds = [], []
    passing, closing = batch._pass, engine.QueryRun.close

    def counted_pass(*args):
        seen.append("pass")
        return passing(*args)

    def checked_close(run):
        builds.extend(op.build for op in run.ops if isinstance(op, engine.Join))
        return closing(run)

    batch._pass, engine.QueryRun.close = counted_pass, checked_close
    try:
        batch.run(lambda name, result: seen.append(name))
    finally:
        engine.QueryRun.close = closing
    assert seen.index("q5") < seen.index("pass", 1)
    assert builds and all(b is None for b in builds)


class Where(Watch):
    """A watch that keeps every place that the run gives it."""

    def __init__(self):
        self.places = []
        super().__init__()

    @property
    def where(self):
        return self.places[-1] if self.places else None

    @where.setter
    def where(self, place):
        self.places.append(place)


def test_each_chunk_and_each_pass_print_a_line_and_the_watch_knows_the_line_that_runs():
    text, queries, widths = small_batch.planned({"q1": GROUPED}, 1)
    files = small_batch.write_tables(small_batch.folder())
    printed, watch = [], Where()
    Batch(text, queries, files, widths, file_types(files), watch=watch, log=printed.append).run()
    chunk = r"cluster 1 pass 1 lineitem: chunk {} of 3, \d+\.\d\d GiB resident, \d+ s"
    for at, line in enumerate(printed[:3], 1):
        assert re.fullmatch(chunk.format(at), line), line
    assert re.fullmatch(r"cluster 1 pass 1 lineitem: 3 chunks, \d+\.\d s, peak \d+\.\d\d GiB",
                        printed[3]), printed[3]
    assert len(printed) == 4
    assert "cluster 1 pass 1 lineitem, chunk 2 of 3, line q1/0" in watch.places, watch.places
    assert "cluster 1 pass 1 lineitem, line q1@1" in watch.places, watch.places


def test_a_plan_whose_drop_is_applied_is_refused():
    text, queries, widths = small_batch.planned({"q1": GROUPED}, 1)
    lines = text.splitlines()
    at = next(i for i, line in enumerate(lines) if line.startswith("  read "))
    lines.insert(at + 1, "  drop applied=yes rows=12 most=6 least=3 bytes=96")
    files = small_batch.write_tables(small_batch.folder())
    with raises(ValueError, "drop"):
        Batch("\n".join(lines) + "\n", queries, files, widths, file_types(files))


def test_a_pass_whose_chunks_differ_from_its_line_is_refused():
    text, queries, widths = small_batch.planned({"q1": GROUPED}, 1)
    files = small_batch.write_tables(small_batch.folder())
    with raises(ValueError, "chunks"):
        Batch(text.replace(" chunks=3 ", " chunks=2 "), queries, files, widths,
              file_types(files)).run()


if __name__ == "__main__":
    raise SystemExit(main(globals()))
