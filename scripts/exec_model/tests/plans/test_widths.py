"""A batch priced in the engine's widths (`common.rs`, `type_structural_size`), and the part of it a
batch boundary adds: what the cost test takes out of both sides before it compares them."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/plans/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.plans"

from fractions import Fraction

from ..harness import main, raises
from ...plans.widths import batch_bytes, overhead, structural_size


def test_each_type_is_its_bitmap_and_its_data_as_common_rs_counts_them():
    rows = 10
    bitmap = 2
    expected = {
        "Boolean": bitmap + 2, "Int8": bitmap + 10, "UInt8": bitmap + 10, "Int16": bitmap + 20,
        "UInt16": bitmap + 20, "Int32": bitmap + 40, "UInt32": bitmap + 40, "Float32": bitmap + 40,
        "Date32": bitmap + 40, "Int64": bitmap + 80, "UInt64": bitmap + 80, "Float64": bitmap + 80,
        "Date64": bitmap + 80, "Timestamp(Nanosecond, None)": bitmap + 80,
        "Timestamp(Second, None)": bitmap + 80, "Decimal128(15, 2)": bitmap + 160,
        "Decimal128(38,6)": bitmap + 160, "Utf8": bitmap + 44, "LargeUtf8": bitmap + 88,
    }
    assert {t: structural_size(t, rows) for t in expected} == expected


def test_no_rows_is_the_offsets_alone():
    assert structural_size("Int64", 0) == 0
    assert structural_size("Utf8", 0) == 4
    assert structural_size("LargeUtf8", 0) == 8


def test_a_type_common_rs_does_not_name_is_refused():
    with raises(ValueError, match="List"):
        structural_size("List(Int64)", 3)


def test_a_batch_is_every_column_s_structure_plus_its_string_content():
    # tpch q1's partial aggregate at one row, as the engine's -mini.cpu.txt prints it.
    types = ["Utf8", "Utf8"] + ["Decimal128(25, 2)"] * 2 + ["Decimal128(38, 4)", "Decimal128(38, 6)"]
    assert batch_bytes(types, 1, 2) == 2 * (1 + 8) + 4 * (1 + 16) + 2


def test_the_overhead_is_what_a_batch_costs_beyond_its_rows_share():
    # Bitmap rounding up to a whole byte, per column and Boolean's packing again, and one offset more
    # than rows for a string.
    assert overhead(["Int64"], 8) == 0
    assert overhead(["Int64"], 9) == Fraction(7, 8)
    assert overhead(["Boolean"], 1) == Fraction(14, 8)
    assert overhead(["Utf8"], 0) == 4
    assert overhead(["LargeUtf8", "Int32"], 16) == 8


def test_bytes_less_overhead_is_linear_in_rows_so_batch_boundaries_cancel():
    types = ["Utf8", "Boolean", "Decimal128(15, 2)", "Int32"]
    whole = batch_bytes(types, 23, 100) - overhead(types, 23)
    split = sum(batch_bytes(types, r, c) - overhead(types, r) for r, c in [(5, 30), (0, 0), (18, 70)])
    assert whole == split


if __name__ == "__main__":
    raise SystemExit(main(globals()))
