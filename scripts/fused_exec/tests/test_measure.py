"""`measure.py`: the bytes of a node's output in the layout that the engine charges."""

import support
from harness import main
from measure import Tally
from support import frame, schema


def test_a_node_of_three_short_strings_and_sums_takes_the_recorded_bytes():
    # tpch `aggregate-groupby` at sf40: 3 rows of `l_returnflag` and a decimal sum, 69 bytes.
    columns = schema("flag:Utf8, total:Decimal128(25,2)")
    tally = Tally(columns)
    tally.add(frame(columns, [("A", "1.00"), ("N", "2.00"), ("R", None)]))
    assert (tally.rows, tally.bytes) == (3, 69)


def test_the_layout_counts_the_total_rows_once_whatever_the_batches():
    columns = schema("b:Boolean, s:Utf8, n:Int32")
    tally = Tally(columns)
    tally.add(frame(columns, [(True, "ab", 1)] * 5))
    tally.add(frame(columns, [(False, None, 2)] * 6))
    # 11 rows. Each column has a bitmap of 2 bytes. The boolean takes 2 bytes, and the string 12 * 4
    # of offsets and 2 * 5 of text. The Int32 takes 11 * 4.
    assert (tally.rows, tally.bytes) == (11, 2 * 3 + 2 + 48 + 10 + 44)


def test_a_masked_batch_counts_the_rows_that_it_passes_and_those_that_it_hides():
    columns = schema("n:Int64")
    tally = Tally(columns)
    tally.add(frame(columns, [(1,), (2,), (3,)]).with_columns(__mask=support.pl.Series([True, False, True])))
    assert (tally.rows, tally.hidden, tally.bytes) == (2, 1, 1 + 16)


def test_no_batch_is_no_row_and_no_byte():
    assert (Tally(schema("n:Int64")).rows, Tally(schema("n:Int64")).bytes) == (0, 0)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
