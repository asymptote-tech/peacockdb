"""`engine.py`: a plan that does not fit its trees, or a line out of order, is refused by name.
Every check that needs no rows runs before the first read."""

import pyarrow.parquet as pq

import small_batch
from engine import Batch, file_types
from harness import main, raises
from test_engine import GROUPED, LEFT, SELF_JOIN, SEMI


def run_changed(trees, change):
    """The plan of `trees`, changed by `change(text)`, run over the small tables."""
    text, queries, widths = small_batch.planned(trees, 1)
    changed = change(text)
    assert changed != text
    files = small_batch.write_tables(small_batch.folder())
    return Batch(changed, queries, files, widths, file_types(files)).run()


def test_a_line_whose_nodes_are_not_its_stream_is_refused():
    with raises(ValueError, r"q1/1: the plan has nodes \[5\], and the stream passes \[7\]"):
        run_changed({"q1": SELF_JOIN}, lambda t: t.replace("GpuFilter node=7 rows=10",
                                                           "GpuFilter node=5 rows=10"))


def test_a_line_of_a_later_pass_is_refused_before_the_first_read():
    """The first pass's table has no file, so a read would fail first."""
    text, queries, widths = small_batch.planned({"q1": SEMI}, 1)
    changed = text.replace("GpuFilter node=5 rows=12", "GpuFilter node=4 rows=12")
    files = small_batch.write_tables(small_batch.folder())
    types = file_types(files)
    files["orders"] = files["orders"].with_name("absent.parquet")
    with raises(ValueError, r"q1/1: the plan has nodes \[4\], and the stream passes \[5\]"):
        Batch(changed, queries, files, widths, types).run()


def test_a_file_whose_row_groups_are_not_the_widths_is_refused_before_the_first_read():
    text, queries, widths = small_batch.planned({"q1": SEMI}, 1)
    files = small_batch.write_tables(small_batch.folder())
    table = pq.read_table(files["lineitem"])
    pq.write_table(table, files["lineitem"], row_group_size=6)
    with raises(ValueError, r"lineitem: the file has row groups of \[6, 6\] rows, and the widths "
                            r"\[4, 4, 4\]"):
        Batch(text, queries, files, widths, file_types(files)).run()


def test_a_mask_on_a_node_that_is_no_filter_is_refused():
    with raises(ValueError, "q1: node 3 has a mask and is no filter"):
        run_changed({"q1": SELF_JOIN}, lambda t: t.replace(
            "GpuHashJoin node=3 rows=4 bytes=96 build=4",
            "GpuHashJoin node=3 rows=4 bytes=96 build=4 mask=yes hides=1"))


def test_a_read_that_is_not_the_chunks_of_the_pass_is_refused():
    with raises(ValueError, "pass over lineitem: the plan reads"):
        run_changed({"q1": GROUPED}, lambda t: t.replace("columns=[l_orderkey,l_quantity]",
                                                         "columns=[l_orderkey]"))


def test_shares_that_do_not_add_up_to_one_are_refused():
    with raises(ValueError, "q2: the shares of node 7 add up to 0.9000"):
        run_changed({"q1": GROUPED, "q2": LEFT}, lambda t: t.replace(
            "GpuUnion node=7 rows=3 bytes=48 share=0.6667", "GpuUnion node=7 rows=3 bytes=48 share=0.5667"))


def test_a_drain_before_the_last_feed_of_its_result_is_refused():
    def early(text):
        first = text.index("  peak ")
        return text[:first] + "  drain q1 node=2 to=1 as=state\n" + text[first:]
    with raises(ValueError, "q1: node 2 is drained before its last feed"):
        run_changed({"q1": SEMI}, early)


def test_a_finish_before_the_last_probe_row_is_refused():
    def early(text):
        first = text.index("  peak ")
        return text[:first] + "  finish q1 node=2 rows=2 bytes=64\n" + text[first:]
    with raises(ValueError, "q1: join 2 finishes before its last probe row"):
        run_changed({"q1": SEMI}, early)


def test_a_plan_that_ends_before_the_answer_is_refused():
    with raises(ValueError, "q1: the plan ends before the answer is complete"):
        run_changed({"q1": GROUPED}, lambda t: t.replace("  drain q1 node=1 to=0 as=answer\n", ""))


if __name__ == "__main__":
    raise SystemExit(main(globals()))
