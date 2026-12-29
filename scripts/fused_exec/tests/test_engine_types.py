"""`engine_types.py`: the types that the plan text prints, and how a frame holds each."""

import decimal

import polars as pl
import pyarrow as pa

import support  # noqa: F401
from engine_types import arrow_type_text, parse_type, value_of
from harness import main, raises


def test_a_decimal_has_its_precision_and_scale():
    t = parse_type("Decimal128(15,2)")
    assert (t.kind, t.precision, t.scale) == ("decimal", 15, 2)
    assert t.polars == pl.Int128


def test_each_printed_type_has_a_kind_and_a_frame_type():
    kinds = {text: (parse_type(text).kind, parse_type(text).polars) for text in
             ("Int32", "Int64", "UInt8", "Float64", "Utf8", "Date32", "Boolean")}
    assert kinds == {"Int32": ("integer", pl.Int32), "Int64": ("integer", pl.Int64),
                     "UInt8": ("integer", pl.UInt8), "Float64": ("float", pl.Float64),
                     "Utf8": ("string", pl.String), "Date32": ("date", pl.Date),
                     "Boolean": ("boolean", pl.Boolean)}


def test_an_unknown_type_is_refused():
    with raises(ValueError, match="Interval"):
        parse_type("Interval(MonthDayNano)")


def test_a_parquet_type_prints_as_the_engine_prints_it():
    assert [arrow_type_text(t) for t in (pa.int64(), pa.int32(), pa.string(), pa.large_string(),
                                         pa.decimal128(7, 2), pa.date32(), pa.float64(),
                                         pa.int16())] == \
        ["Int64", "Int32", "Utf8", "Utf8", "Decimal128(7,2)", "Date32", "Float64", "Int16"]


def test_a_decimal_value_comes_back_from_its_unscaled_integer():
    t = parse_type("Decimal128(15,2)")
    assert value_of(t, -125) == decimal.Decimal("-1.25")
    assert str(value_of(t, 100)) == "1.00"
    assert value_of(t, None) is None


if __name__ == "__main__":
    raise SystemExit(main(globals()))
