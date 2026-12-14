"""`inputs.py` over the committed sf40 results: the tree reader must account for every timed
microsecond. A node it drops, or a shared read it counts twice, shows as a sum that differs
from the trailer the benchmark wrote.
"""

import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parents[1]
sys.path.insert(0, str(HERE))

import inputs  # noqa: E402

sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402


def test_unfused_reads_sum_to_load_us():
    for dataset in inputs.DATASETS:
        for query, timed in inputs.unfused(dataset).items():
            reads = sum(node.total_us for node in timed.nodes if node.is_read)
            assert reads == int(timed.run["load_us"]), (dataset, query)


def test_unfused_nodes_sum_to_device_us():
    for dataset in inputs.DATASETS:
        for query, timed in inputs.unfused(dataset).items():
            assert sum(n.total_us for n in timed.nodes) == int(timed.run["device_us"]), query


def test_a_fused_shared_read_counts_once():
    for dataset in inputs.DATASETS:
        for name, batch in inputs.fused(dataset).items():
            reads = sum(node.total_us for node in batch.nodes if node.is_read)
            assert reads == int(batch.run["load_us"]), (dataset, name)
            assert sum(n.total_us for n in batch.nodes) == int(batch.run["device_us"]), name


def test_a_read_names_its_table_columns_and_row_groups():
    q3 = inputs.unfused("tpch")["q3"]
    customer = next(n for n in q3.nodes if n.is_read and n.table == "customer")
    assert customer.columns == (0, 6)
    assert customer.row_groups == tuple(range(49))
    assert customer.rows == 6000000 and customer.bytes == 127501181


def test_a_node_knows_its_parent_and_a_shared_read_its_readers():
    q3 = inputs.unfused("tpch")["q3"]
    customer = next(n for n in q3.nodes if n.is_read and n.table == "customer")
    assert customer.parent.op == "GpuFilter" and customer in customer.parent.children
    first3 = inputs.fused("tpch")["first3"]
    lineitem = next(n for n in first3.nodes if n.is_read and n.shared == 1)
    assert len(lineitem.readers) == 2


def test_the_batch_set_is_the_counted_list():
    assert len(inputs.counted("tpch")) == 22
    assert len(inputs.counted("tpcds")) == 79


if __name__ == "__main__":
    raise SystemExit(main(globals()))
