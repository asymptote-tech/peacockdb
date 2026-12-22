"""`chunks.py`: the row groups and columns of each chunk, and the chunk read from its file."""

from types import SimpleNamespace

import pyarrow.parquet as pq

import small_batch
from chunks import GROUP, chunk_groups, read_chunk
from harness import main, raises

#: The rows of each row group of a table of 5 row groups.
GROUP_ROWS = [4, 4, 4, 2, 2]


def read(chunks, runs):
    """A pass's read: the rows of each chunk, and `(columns, row groups)` of each run."""
    return SimpleNamespace(chunks=[SimpleNamespace(rows=r) for r in chunks], runs=runs)


def test_a_chunk_takes_the_row_groups_that_hold_its_rows():
    got = chunk_groups(read([8, 6, 2], [({"b", "a"}, [0, 1, 2, 3]), ({"a"}, [4])]), GROUP_ROWS)
    assert got == [([0, 1], ["a", "b"]), ([2, 3], ["a", "b"]), ([4], ["a"])]


def test_row_groups_past_the_last_chunk_are_refused():
    with raises(ValueError, "outrun its chunks"):
        chunk_groups(read([8], [({"a"}, [0, 1, 2])]), GROUP_ROWS)


def test_a_chunk_that_ends_inside_a_row_group_is_refused():
    with raises(ValueError, "a chunk of 6 rows ends inside row group 1"):
        chunk_groups(read([6, 6], [({"a"}, [0, 1, 2])]), GROUP_ROWS)


def test_a_chunk_with_no_row_group_is_refused():
    with raises(ValueError, "1 chunks of the pass have no row group"):
        chunk_groups(read([8, 4], [({"a"}, [0, 1])]), GROUP_ROWS)


def test_a_chunk_has_the_row_group_of_each_row():
    files = small_batch.write_tables(small_batch.folder())
    frame = read_chunk(pq.ParquetFile(files["orders"]), [1], ["o_orderkey"], [4, 2])
    assert frame.columns == ["o_orderkey", GROUP]
    assert frame[GROUP].to_list() == [1, 1] and frame["o_orderkey"].to_list() == [5, 6]


def test_a_file_whose_row_groups_hold_other_rows_than_the_widths_is_refused():
    files = small_batch.write_tables(small_batch.folder())
    with raises(ValueError, r"row groups \[0, 1\] hold \[4, 2\] rows in the file, and \[4, 4\]"):
        read_chunk(pq.ParquetFile(files["orders"]), [0, 1], ["o_orderkey"], [4, 4])


if __name__ == "__main__":
    raise SystemExit(main(globals()))
