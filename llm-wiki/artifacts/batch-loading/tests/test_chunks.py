"""`chunks.py`: the decoded width of each column, fitted over the reads, must give back every
read's measured `batch_bytes`. The simulator and the distinct-bytes count both stand on it.
"""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import chunks  # noqa: E402
import inputs  # noqa: E402

sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402


def test_nnls_solves_an_exact_system_and_keeps_weights_non_negative():
    x = chunks.nnls([[1, 0], [0, 1], [1, 1]], [2, 3, 5])
    assert abs(x[0] - 2) < 1e-9 and abs(x[1] - 3) < 1e-9
    assert min(chunks.nnls([[1, 1], [1, 2]], [1, 0])) >= 0


def test_widths_give_back_every_unfused_read():
    for dataset in inputs.DATASETS:
        geometry = chunks.geometry(dataset)
        for read in chunks.unfused_reads(dataset):
            if read.rows:
                modelled = geometry.bytes(read.table, read.columns, read.row_groups)
                assert abs(modelled / read.bytes - 1) < 0.01, (dataset, read)


def test_a_working_set_is_the_chunks_of_its_reads():
    q6 = chunks.working_sets("tpch", ["q6"])["q6"]
    assert {table for table, _, _ in q6} == {"lineitem"}
    assert len({column for _, column, _ in q6}) == 4


def test_widths_the_reads_do_not_fix_give_a_range_that_holds_the_fit():
    for dataset in inputs.DATASETS:
        union = set().union(*chunks.working_sets(dataset, inputs.counted(dataset)).values())
        low, high = chunks.distinct_range(dataset, union)
        point = chunks.distinct_bytes(dataset, union)
        assert low <= point * (1 + 1e-9) and point <= high * (1 + 1e-9), dataset
    low, high = chunks.distinct_range("tpcds", union)
    assert high > low * 1.01  # catalog_sales has more columns than independent reads


def test_a_range_over_two_columns_read_only_together():
    assert chunks.sum_range([[1.0, 1.0]], [10.0], [1.0, 0.0]) == (0.0, 10.0)
    assert chunks.sum_range([[1.0, 1.0], [1.0, 0.0]], [10.0, 4.0], [0.0, 1.0]) == (6.0, 6.0)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
