"""`cost.py`: processing and the rows handed on, with and without masks."""

import small_trees  # noqa: F401
import trees
from cost import processing, rows_handed, weights
from flow import COPY_NOTHING, Flow
from harness import main
from masks import choose_masks
from small_trees import query
from test_masks import probed


def test_processing_leaves_out_the_loads_and_weighs_each_node():
    """The join's 40 bytes and the filter's 1600. The two scans do not count."""
    q = query("q1", probed("join_type=Inner, "))
    assert processing(q, {}) == 1640


def test_a_mask_replaces_the_bytes_of_its_filter():
    q = query("q1", probed("join_type=Inner, "))
    masks = choose_masks(Flow(q), {})
    assert processing(q, masks) == 1640 - 1500


def test_rows_handed_count_both_sides_of_a_join_and_the_hidden_rows():
    """100 rows of the build side and 100 of the filter. Under a mask the join gets all 800."""
    q = query("q1", probed("join_type=Inner, "))
    assert rows_handed(q, {}) == 200
    assert rows_handed(q, choose_masks(Flow(q), {})) == 900


def test_a_forwarding_node_costs_nothing():
    q = query("q1", "GpuUnion: lanes=2 | 10 80\n  GpuLoadParquet: table=t, projections=[a@0], "
                    "partition_groups=[[[0]]], lanes=1 | 10 80")
    assert processing(q, {}) == 0


def test_with_no_sharing_and_no_masks_each_query_gives_its_recorded_bytes():
    for dataset in trees.DATASETS:
        for name in trees.planned(dataset):
            q = trees.recorded_queries(dataset)[name]
            free = ("GpuLoadParquet", "GpuUnion", "GpuMergePartitions")
            assert processing(q, {}) == sum(n.bytes for n in q.nodes if n.kind not in free), name


def test_the_nodes_that_copy_nothing_are_those_of_weight_zero():
    assert COPY_NOTHING == {kind for kind, weight in weights().items() if not weight}


if __name__ == "__main__":
    raise SystemExit(main(globals()))
