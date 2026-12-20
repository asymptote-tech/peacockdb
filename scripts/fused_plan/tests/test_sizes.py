"""`sizes.py` and `measure_sizes.py`: the decoded bytes of each row group, read from a file."""

import datetime
import pathlib
import tempfile

import pyarrow as pa
import pyarrow.parquet as pq

import small_trees
import trees
from harness import main, raises
from measure_sizes import measure
from passes import Tables
from sizes import Column, parse, render
from small_trees import query
from widths import Widths

#: Row groups of 8, 16 and 4 rows. `n` has 2 bytes a row, and `s` has another length in each group.
TEXT = "# a comment\nrows\t8 16 4\nn\t2\t1\ns\t4\t1\t80 16 400\nkey\t8\t0\n"


def scan(columns, groups, rows, size):
    """A recorded scan of `t`."""
    projections = ", ".join(f"{c}@{i}" for i, c in enumerate(columns))
    return query("q1", f"GpuLoadParquet: table=t, projections=[{projections}], partition_groups="
                       f"[[[{','.join(map(str, groups))}]]], lanes=1 | {rows} {size}").scans[0]


def test_the_file_is_read_back_as_written():
    table = parse(TEXT)
    assert table.group_rows == [8, 16, 4] and table.rows == 28 and table.groups == 3
    assert table.columns["s"] == Column(4, True, (80, 16, 400))
    assert parse(render(table.group_rows, table.columns, "# a comment\n")).columns == table.columns


def test_a_row_group_has_its_values_a_bit_per_row_and_the_length_of_its_strings():
    table = parse(TEXT)
    assert table.measure(["n"]) == ([8 * 2 + 1, 16 * 2 + 2, 4 * 2 + 0.5], 1)
    assert table.measure(["s"]) == ([8 * 4 + 1 + 80, 16 * 4 + 2 + 16, 4 * 4 + 0.5 + 400], 1)
    assert table.measure(["key"])[0] == [64, 128, 32]
    assert table.bytes(["n", "s"], [0, 2]) == 17 + 113 + 8.5 + 416.5


def test_a_column_that_only_some_row_groups_need_counts_there():
    table = parse(TEXT)
    assert table.range({"n": (0, 1, 2), "s": (1,)}) == (59.5 + 82, 59.5 + 82)


def test_chunks_of_row_groups_of_other_sizes():
    """The groups take 17 + 113, 34 + 82 and 8.5 + 416.5 bytes. The first two fit in 250."""
    scans = [scan("ns", [0, 1, 2], 28, 671)] * 2
    widths = Widths(scans, measured={"t": parse(TEXT)})
    read = Tables(widths, 250).read(scans)
    assert [(c.rows, c.bytes) for c in read.chunks] == [(24, 246), (4, 425)] and read.bytes == 671


def test_a_scan_is_compared_with_the_file():
    """Eight rows of `n` take 17 bytes."""
    assert Widths([scan("n", [0], 8, 17)], measured={"t": parse(TEXT)}).largest_error()[0] == 0
    assert Widths([scan("n", [0], 8, 34)], measured={"t": parse(TEXT)}).largest_error()[0] == 0.5
    with raises(ValueError, "q1"):
        Widths([scan("n", [0], 9, 17)], measured={"t": parse(TEXT)})


def test_the_script_reads_a_parquet_file():
    """A string counts its bytes and not its letters. A null takes its place and no text."""
    day, time = datetime.date(2013, 7, 1), datetime.datetime(2013, 7, 1, 2, 3)
    table = pa.table({"n": pa.array([1, 2, None], pa.int16()), "d": [day] * 3, "t": [time] * 3,
                      "k": pa.array([1, 2, 3], pa.int64()), "s": ["", "да", None]},
                     schema=pa.schema([("n", pa.int16()), ("d", pa.date32()), ("t", pa.timestamp("us")),
                                       pa.field("k", pa.int64(), nullable=False), ("s", pa.string())]))
    with tempfile.TemporaryDirectory() as folder:
        path = pathlib.Path(folder) / "t.parquet"
        pq.write_table(table, path, row_group_size=2)
        rows, columns = measure(path)
    assert rows == [2, 1]
    assert columns == {"n": Column(2, True), "d": Column(4, True), "t": Column(8, True),
                       "k": Column(8, False), "s": Column(4, True, (4, 0))}


def test_the_committed_sizes_are_those_of_every_recorded_scan():
    recorded = trees.recorded_queries("clickbench")
    scans = [s for q in recorded.values() for s in q.scans]
    table = trees.measured("clickbench")["hits"]
    assert len(scans) == 34 and (table.rows, table.groups) == (99_997_497, 813)
    assert Widths(scans, measured={"hits": table}).largest_error()[0] < 1e-6


if __name__ == "__main__":
    raise SystemExit(main(globals()))
