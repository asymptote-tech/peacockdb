"""`causes.py`: each cause explains the differences of its kind, and no other."""

import support  # noqa: F401
import small_trees
from causes import LANES, PRICED_PER_BATCH, SORT_PER_BATCH, TIES, AnswerPlace, NodePlace
from harness import main
from outputs import NodeCheck
from recorded import read_recorded
from support import schema

KEYS = schema("k:Int64, s:Decimal128(25,2)")
SORTED = """
GpuSort: by=[k@0 asc nulls_last], fetch=2, lanes=1, batches=multiple | 4 98
  GpuLoadParquet: table=t, projections=[k@0, s@1], partition_groups=[[[0,1]]], lanes=1, batches=multiple | 9 147
"""
LANED = """
GpuAggregateBatches: group_by=[k@0], aggs=[sum(s@1) as s], final=[s@1], lanes=1, batches=single | 2 49
  GpuMergePartitions: lanes=1, batches=multiple | 6 146
    GpuAggregateBatches: group_by=[k@0], aggs=[sum(s@1) as s], lanes=3, batches=single | 6 146
      GpuAggregate: group_by=[k@0], aggs=[sum(s@1) as s], lanes=3, batches=single | 6 146
        GpuUnion: lanes=3, batches=single | 9 147
          GpuLoadParquet: table=t, projections=[k@0, s@1], partition_groups=[[[0]]], lanes=1, batches=multiple | 3 49
          GpuLoadParquet: table=u, projections=[k@0, s@1], partition_groups=[[[0]]], lanes=1, batches=multiple | 3 49
          GpuLoadParquet: table=v, projections=[k@0, s@1], partition_groups=[[[0]]], lanes=1, batches=multiple | 3 49
"""


def tree(text, batches=None):
    """The recorded tree of `text`. `batches` has the `batch_rows` text of some nodes, by node."""
    body = small_trees.recorded(text).splitlines()
    sized = [at for at, line in enumerate(body) if "batch_rows=" in line]
    for node, rows in (batches or {}).items():
        line = body[sized[node]]
        body[sized[node]] = line.replace(line[line.index("batch_rows="):].split()[0], f"batch_rows={rows}")
    return read_recorded("== q1\n" + "\n".join(body) + "\n")["q1"]


def checks(recorded, measured):
    """A `NodeCheck` per node: `measured` has the `(rows, bytes)` of some nodes, by node, and every
    other node meets its recording."""
    out = []
    for at, node in enumerate(recorded.nodes):
        rows, size = measured.get(at, (recorded.rows[at], recorded.bytes[at]))
        out.append(NodeCheck(at, node.kind, rows, recorded.rows[at], size, recorded.bytes[at], None,
                             [], False, (rows, size) != (recorded.rows[at], recorded.bytes[at])))
    return out


def place(recorded, index, measured, schemas=KEYS):
    return NodePlace(index, checks(recorded, measured), recorded, schemas)


def test_a_price_per_batch_explains_the_bytes_of_the_batches_of_a_node_with_its_rows():
    # 3 rows: 1 + 24 bytes of keys and 1 + 48 of decimals. 6 rows in one: 1 + 48 and 1 + 96.
    two = tree(SORTED.replace("| 4 98", "| 6 148"), {0: "[[3,3]]"})
    assert PRICED_PER_BATCH.explains(place(two, 0, {0: (6, 146)}))
    assert not PRICED_PER_BATCH.explains(place(two, 0, {0: (6, 145)}))
    assert not PRICED_PER_BATCH.explains(place(two, 0, {0: (5, 146)}))
    one = tree(SORTED.replace("| 4 98", "| 6 148"))
    assert not PRICED_PER_BATCH.explains(place(one, 0, {0: (6, 146)}))


def test_a_price_per_batch_does_not_explain_a_mask_that_differs_from_the_plan():
    two = tree(SORTED.replace("| 4 98", "| 6 148"), {0: "[[3,3]]"})
    held = place(two, 0, {0: (6, 146)})
    held.checks[0] = NodeCheck(0, "GpuSort", 6, 6, 146, 148, (7, 6, 1, 1), [], True, True)
    assert not PRICED_PER_BATCH.explains(held)


def test_lanes_explain_a_node_with_the_groups_of_the_final_aggregate_above_it():
    laned = tree(LANED, {3: "[[2],[2],[2]]"})
    for at in (1, 2):
        assert LANES.explains(place(laned, at, {1: (2, 49), 2: (2, 49)})), at
    assert not LANES.explains(place(laned, 1, {1: (3, 73)}))
    assert not LANES.explains(place(laned, 1, {1: (2, 49), 3: (5, 122)}))
    assert not LANES.explains(place(tree(LANED.replace("lanes=3, batches=single | 6", "lanes=1, "
                                                       "batches=single | 6")), 1, {1: (2, 49)}))
    assert not LANES.explains(place(laned, 0, {0: (1, 25)}))


def test_a_sort_per_batch_explains_the_limit_of_each_recorded_batch():
    sorted_ = tree(SORTED, {0: "[[2,2]]"})
    assert SORT_PER_BATCH.explains(place(sorted_, 0, {0: (2, 49)}))
    assert not SORT_PER_BATCH.explains(place(sorted_, 0, {0: (1, 25)}))
    assert not SORT_PER_BATCH.explains(place(tree(SORTED, {0: "[[3,1]]"}), 0, {0: (2, 49)}))


def test_ties_explain_a_wrong_answer_that_the_rust_check_holds_to_duckdb_in_any_order():
    assert TIES.explains(AnswerPlace("wrong", "#306"))
    assert not TIES.explains(AnswerPlace("wrong", "-"))
    assert not TIES.explains(AnswerPlace("ok", "#306"))


if __name__ == "__main__":
    raise SystemExit(main(globals()))
