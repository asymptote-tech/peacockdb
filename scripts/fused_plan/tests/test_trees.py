"""`trees.py`: the recorded trees, read into nodes."""

import pathlib

import small_trees
import trees
from harness import main

TREE = """
GpuUnload | 1 8
  GpuHashJoin: join_type=Inner, on=[(k@0, `a, [b`@1)], projection=[`a, [b`@1], lanes=1 | 5 40
    GpuCoalesceAllBatches: lanes=1, batches=single | 3 24
      GpuLoadParquet: table=small, projections=[k@4], partition_groups=[[[0]]], lanes=1 | 3 24
    GpuLoadParquet: table=big, projections=[a@0, b@7], partition_groups=[[[2,3],[5]]], lanes=1 | 9 72
"""


def test_a_node_has_its_children_rows_and_bytes():
    q = small_trees.query("q1", TREE)
    join = q.nodes[1]
    assert [n.kind for n in q.nodes] == ["GpuUnload", "GpuHashJoin", "GpuCoalesceAllBatches",
                                         "GpuLoadParquet", "GpuLoadParquet"]
    assert [c.index for c in join.children] == [2, 4]
    assert (join.rows, join.bytes) == (5, 40)
    assert q.nodes[4].parent is join


def test_a_quoted_name_keeps_its_comma_and_bracket():
    join = small_trees.query("q1", TREE).nodes[1]
    assert join.fields["join_type"] == "Inner"
    assert join.items("projection") == ["`a, [b`@1"]
    assert join.items("on") == ["(k@0, `a, [b`@1)"]


def test_a_scan_has_its_table_columns_and_row_groups_of_every_lane():
    small, big = [n for n in small_trees.query("q1", TREE).nodes if n.is_scan]
    assert (small.table, small.columns, small.row_groups) == ("small", ("k",), (0,))
    assert (big.table, big.columns, big.row_groups) == ("big", ("a", "b"), (2, 3, 5))


def test_the_batches_of_a_node_add_up():
    body = ("GpuLimit: fetch=1\n"
            "  time_us=[[1,2],[3]] total_us=6 batch_rows=[[10,20],[5]] batch_bytes=[[80,160],[40]]\n"
            "--- run ---\ndevice_us=6\n")
    node = trees.read_query("q", body).nodes[0]
    assert (node.rows, node.bytes) == (35, 280)


def test_a_sizes_file_has_the_rows_and_bytes_of_each_node_and_no_time():
    import tempfile
    path = pathlib.Path(tempfile.mkdtemp()) / "small.sizes.txt"
    path.write_text("# measured\n== q1\nGpuLimit: fetch=1\n  batch_rows=[[35]] batch_bytes=[[280]]\n"
                    "  GpuLoadParquet: table=t, projections=[a@0], partition_groups=[[[0]]]\n"
                    "    batch_rows=[[40]] batch_bytes=[[320]]\n")
    q = trees.sized_queries(path)["q1"]
    assert [(n.kind, n.rows, n.bytes) for n in q.nodes] == [("GpuLimit", 35, 280),
                                                            ("GpuLoadParquet", 40, 320)]
    assert q.nodes[1].parent is q.nodes[0]


def test_a_section_with_no_measurement_is_left_out():
    text = ("== q1\n" + small_trees.recorded(TREE) + "\n== q2\nstatus=failed reason=no\n"
            "\n== q3\n" + small_trees.recorded(TREE))
    assert list(trees.read_queries(text)) == ["q1", "q3"]


def test_today_s_run_comes_from_section_all_alone():
    load = "@1 GpuLoadParquet: table=a\n  time_us=[[1]] total_us=1 batch_rows=[[1]] batch_bytes=[[{}]]\n"
    text = ("== first3\n--- batch ---\nreads=[a:9]\n--- tree ---\n" + load.format(7)
            + "--- run ---\n== all\n--- batch ---\nreads=[a:8,b:1]\n--- tree ---\nroot 0:\n"
            + load.format("800,30") + "root 1:\n@1\n--- run ---\nload_us=5\n")
    assert trees.read_fused_run(text) == trees.FusedRun({"a": 8, "b": 1}, 830, 5, ())


def test_today_s_re_reads_have_their_table_and_their_reason():
    text = ("== all\n--- batch ---\nreads=[a:2]\n"
            "hold query=q3 table=a hold=GpuHashJoin choice=buffer above=2 bytes=8 reread_us=1 why=fits: 8 <= 9\n"
            "hold query=q4 table=a hold=GpuHashJoin choice=re-read above=- bytes=8 reread_us=1 "
            "why=too large: 8 > 7\n--- tree ---\n--- run ---\nload_us=5\n")
    assert trees.read_fused_run(text).re_reads == (("a", "too large"),)


def test_a_section_has_its_load_and_device_time():
    q = trees.read_query("q1", "GpuUnload\n--- run ---\nrun_us=9\ndevice_us=7\nload_us=4\n")
    assert (q.load_us, q.device_us) == (4, 7)


def test_the_committed_files_hold_22_and_79_queries():
    assert trees.planned("tpch") == [f"q{i}" for i in range(1, 23)]
    assert len(trees.planned("tpcds")) == 79
    assert trees.fused_run("tpch").passes["lineitem"] == 8


def test_today_s_run_reads_a_table_once_and_once_more_per_re_read():
    for dataset, table in (("tpch", "lineitem"), ("tpcds", "store_sales")):
        today = trees.fused_run(dataset)
        assert today.passes[table] == 1 + sum(t == table for t, _ in today.re_reads), table


def test_today_s_run_has_a_load_in_its_tree_per_pass():
    """The bytes are read off the tree, and the passes off the `reads=` line."""
    for dataset in ("tpch", "tpcds"):
        path = trees.RESULTS / "fused" / f"{dataset}.sf40" / "tp1_single.fused.txt"
        body = dict(trees.sections(path.read_text()))["all"]
        assert body.count("GpuLoadParquet: ") == sum(trees.fused_run(dataset).passes.values())


if __name__ == "__main__":
    raise SystemExit(main(globals()))
