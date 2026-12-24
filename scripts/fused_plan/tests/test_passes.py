"""`passes.py`: the union that a pass reads, and its chunks."""

import small_trees  # noqa: F401
from harness import main
from passes import Tables
from small_trees import GROUP, query
from widths import Widths


def scan_of(name, columns, groups, rows=None):
    """A scan of `t`, 8 bytes a column."""
    projections = ", ".join(f"{c}@{i}" for i, c in enumerate(columns))
    rows = rows or GROUP * len(groups)
    return query(name, f"GpuLoadParquet: table=t, projections=[{projections}], partition_groups="
                       f"[[[{','.join(map(str, groups))}]]], lanes=1 | {rows} {rows * 8 * len(columns)}").scans[0]


def shape(scans, limit):
    """The read of `scans`. One more scan, outside the pass, gives the table its six row groups."""
    whole = scan_of("whole", "a", range(6))
    return Tables(Widths([*scans, whole], GROUP), limit).read(scans)


def test_a_pass_reads_each_needed_column_of_a_row_group_once():
    """`a` is needed in groups 0 to 3, `b` in 2 to 5: 4 + 4 groups of 800 bytes."""
    got = shape([scan_of("q1", "a", range(4)), scan_of("q2", "b", range(2, 6))], 10**9)
    assert got.bytes == 8 * 800


def test_a_chunk_stops_where_the_column_set_changes():
    """Sets {a}, {a, b}, {b}: three runs, two groups each."""
    got = shape([scan_of("q1", "a", range(4)), scan_of("q2", "b", range(2, 6))], 10**9)
    assert [(c.rows, c.bytes) for c in got.chunks] == [(200, 1600), (200, 3200), (200, 1600)]
    assert [c.scan_rows for c in got.chunks] == [(200, 0), (200, 200), (0, 200)]


def test_a_chunk_spans_groups_of_one_column_set_though_the_scans_differ():
    got = shape([scan_of("q1", "a", range(4)), scan_of("q2", "a", range(2, 6))], 10**9)
    assert [(c.rows, c.scan_rows) for c in got.chunks] == [(600, (400, 400))]


def test_a_chunk_is_at_most_the_limit():
    got = shape([scan_of("q1", "ab", range(5))], 2 * 1600 + 1)
    assert [c.bytes for c in got.chunks] == [3200, 3200, 1600]


def test_a_row_group_no_scan_needs_is_not_read():
    got = shape([scan_of("q1", "a", [0, 3])], 10**9)
    assert (got.bytes, got.groups) == (1600, 2)


def test_a_pass_for_one_scan_takes_its_recorded_bytes():
    """`a` alone is recorded at 820 bytes and `a` twice more at 800, so the fit is below 820."""
    one = scan_of("q1", "a", [0])
    one.bytes = 820
    others = [scan_of("q2", "a", [0]), scan_of("q3", "a", [0])]
    tables = Tables(Widths([one, *others], GROUP), 10**9)
    assert tables.read([one]).bytes == 820
    assert sum(c.bytes for c in tables.read([one]).chunks) == 820
    assert tables.read([one, others[0]]).bytes < 820


if __name__ == "__main__":
    raise SystemExit(main(globals()))
