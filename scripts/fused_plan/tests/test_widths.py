"""`widths.py`: rows of a row group, and the width of each column."""

import small_trees
import trees
from harness import main, raises
from small_trees import GROUP, query
from widths import Widths, nnls


def scans(*lines):
    """Scans of table `t`: each line is `(columns, row groups, rows, bytes)`."""
    nodes = []
    for i, (columns, groups, rows, size) in enumerate(lines):
        projections = ", ".join(f"{c}@{j}" for j, c in enumerate(columns.split()))
        ids = ",".join(map(str, groups))
        nodes += query(f"q{i}", f"GpuLoadParquet: table=t, projections=[{projections}], "
                                f"partition_groups=[[[{ids}]]], lanes=1 | {rows} {size}").scans
    return nodes


def test_a_fit_never_gives_a_negative_width():
    assert list(nnls([[1, 0], [1, 1]], [4, 3]).round(6)) == [3.5, 0]


def test_the_last_row_group_holds_the_rest():
    w = Widths(scans(("a", [0, 1, 2], 230, 230 * 4)), GROUP)
    assert w.group_rows("t") == [100, 100, 30]
    assert w.rows("t", [1, 2]) == 130


def test_a_scan_whose_row_groups_do_not_hold_its_rows_is_refused():
    with raises(ValueError, "q1"):
        Widths(scans(("a", [0, 1, 2], 230, 920), ("a", [0], 90, 360)), GROUP)


def test_three_scans_fix_three_widths():
    w = Widths(scans(("a b", [0], 100, 1200), ("b c", [0], 100, 2400), ("a c", [0], 100, 2000)), GROUP)
    assert [round(w.bytes("t", [c], [0]) / 100, 6) for c in "abc"] == [4, 8, 16]
    assert round(w.bytes("t", "ac", [0])) == 2000
    assert w.largest_error()[0] < 1e-9


def test_columns_always_read_together_have_one_sum():
    w = Widths(scans(("a b", [0], 100, 1200), ("a b c", [0], 100, 2000)), GROUP)
    assert round(w.bytes("t", ["a"], [0]) / 100 + w.bytes("t", ["b"], [0]) / 100, 6) == 12
    assert [round(x) for x in w.range("t", {"a": [0], "b": [0], "c": [0]})] == [2000, 2000]


def test_an_open_width_gives_a_range_and_the_planner_gets_its_low_end():
    """`a` is read with `b` and with `c`, never alone: a + b = 12, a + c = 12. All three take from
    12 bytes a row, where `b` and `c` are 0, to 24, where `a` is 0."""
    w = Widths(scans(("a b", [0], 100, 1200), ("a c", [0], 100, 1200)), GROUP)
    assert [round(x) for x in w.range("t", {"a": [0], "b": [0], "c": [0]})] == [1200, 2400]
    assert round(w.bytes("t", "abc", [0])) == 1200


def test_the_fit_of_the_committed_scans_is_exact_to_a_thousandth():
    for dataset in trees.DATASETS:
        recorded = trees.recorded_queries(dataset)
        w = Widths([s for q in recorded.values() for s in q.scans], measured=trees.measured(dataset))
        assert w.largest_error()[0] < 1e-3, (dataset, w.largest_error())


if __name__ == "__main__":
    raise SystemExit(main(globals()))
