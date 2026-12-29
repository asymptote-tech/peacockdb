"""`recorded.py`: the recorded trees as the engine's plan text, numbered in pre-order. The
executor's own sizes files read the same way."""

import support  # noqa: F401
import small_trees
from harness import main
from recorded import preorder, read_recorded

TREE = """
GpuUnload | 2 16
  GpuHashJoin: join_type=Inner, on=[(k@0, a@0)], projection=[a@1], lanes=1, batches=multiple | 2 16
    GpuCoalesceAllBatches: lanes=1, batches=single | 3 24
      GpuLoadParquet: table=small, projections=[k@4], partition_groups=[[[0]]], lanes=1, batches=multiple | 3 24
    GpuLoadParquet: table=big, projections=[a@0], partition_groups=[[[2,3],[5]]], lanes=1, batches=multiple | 9 72
"""


def section(name, text, timed=True):
    body = small_trees.recorded(text)
    return f"== {name}\n" + (body if timed else body.replace("device_us=1\n", "status=failed\n"))


def test_a_tree_is_numbered_in_preorder_with_its_recorded_sizes():
    q = read_recorded(section("q1", TREE))["q1"]
    assert [n.kind for n in q.nodes] == ["GpuUnload", "GpuHashJoin", "GpuCoalesceAllBatches",
                                         "GpuLoadParquet", "GpuLoadParquet"]
    assert q.nodes[1].fields["join_type"] == "Inner"
    assert (q.rows, q.bytes) == ([2, 2, 3, 3, 9], [16, 16, 24, 24, 72])
    assert q.flow_query.nodes[3].row_groups == (0,)


def test_a_section_with_no_device_time_is_left_out():
    text = section("q1", TREE) + section("q2", TREE, timed=False)
    assert list(read_recorded(text)) == ["q1"]


def test_a_sizes_file_of_the_executor_reads_as_its_trees_with_no_time():
    sized = ("== q1\n" + "\n".join(
        line.partition(" | ")[0] + f"\n{' ' * (len(line) - len(line.lstrip()) + 2)}batch_rows=[[1]] "
        f"batch_bytes=[[8]] by=q1/0:1 state_rows=2 state_bytes=16"
        for line in TREE.strip("\n").splitlines()) + "\n")
    assert read_recorded(sized) == {}
    q = read_recorded(sized, timed=False)["q1"]
    assert [n.kind for n in q.nodes][:2] == ["GpuUnload", "GpuHashJoin"]
    assert (q.rows, q.bytes) == ([1] * 5, [8] * 5)
    assert q.lines == [line.partition(" | ")[0] for line in TREE.strip("\n").splitlines()]


def test_a_node_keeps_the_rows_of_each_recorded_batch():
    text = section("q1", TREE).replace("batch_rows=[[9]]", "batch_rows=[[4,0],[5]]", 1)
    assert read_recorded(text)["q1"].batches == [[2], [2], [3], [3], [4, 0, 5]]


def test_preorder_walks_the_first_child_first():
    q = read_recorded(section("q1", TREE))["q1"]
    assert [n.kind for n in preorder(q.root)] == [n.kind for n in q.nodes]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
