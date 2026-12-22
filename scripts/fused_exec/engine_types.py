"""The types that the engine's plan text prints, and how a frame of the executor holds each.

A frame holds a decimal as its unscaled integer, in an Int128 column. The type of the column says
the scale. Polars rounds the product of two decimals to the larger scale, and DataFusion keeps
every digit.
"""

import decimal
import re
from dataclasses import dataclass

import polars as pl
import pyarrow as pa

MAX_PRECISION = 38
_DECIMAL = re.compile(r"Decimal128\((\d+),\s*(-?\d+)\)")
_TIMESTAMP = re.compile(r"Timestamp\((Second|Millisecond|Microsecond|Nanosecond), None\)")
_UNITS = {"Second": "ms", "Millisecond": "ms", "Microsecond": "us", "Nanosecond": "ns"}
_SIMPLE = {
    "Boolean": ("boolean", pl.Boolean, 1),
    "Int8": ("integer", pl.Int8, 1),
    "Int16": ("integer", pl.Int16, 2),
    "Int32": ("integer", pl.Int32, 4),
    "Int64": ("integer", pl.Int64, 8),
    "UInt8": ("integer", pl.UInt8, 1),
    "UInt16": ("integer", pl.UInt16, 2),
    "UInt32": ("integer", pl.UInt32, 4),
    "UInt64": ("integer", pl.UInt64, 8),
    "Float32": ("float", pl.Float32, 4),
    "Float64": ("float", pl.Float64, 8),
    "Utf8": ("string", pl.String, 4),
    "Date32": ("date", pl.Date, 4),
}
#: The integer types by width, signed, for the result of integer arithmetic.
_SIGNED = ["Int8", "Int16", "Int32", "Int64"]


@dataclass(frozen=True)
class EngineType:
    """`width` is the bytes of a value on the device, or of the offset of a string."""
    text: str
    kind: str
    polars: object
    width: int
    precision: int = 0
    scale: int = 0

    @property
    def is_numeric(self):
        return self.kind in ("integer", "float", "decimal")


def parse_type(text):
    found = _DECIMAL.fullmatch(text)
    if found:
        precision, scale = int(found[1]), int(found[2])
        return EngineType(f"Decimal128({precision},{scale})", "decimal", pl.Int128, 16,
                          precision, scale)
    found = _TIMESTAMP.fullmatch(text)
    if found:
        return EngineType(text, "timestamp", pl.Datetime(_UNITS[found[1]]), 8)
    if text not in _SIMPLE:
        raise ValueError(f"the executor has no type `{text}`")
    kind, dtype, width = _SIMPLE[text]
    return EngineType(text, kind, dtype, width)


def decimal_type(precision, scale):
    return parse_type(f"Decimal128({min(precision, MAX_PRECISION)},{scale})")


def wider_integer(a, b):
    """The integer type of an arithmetic over two integers, as DataFusion widens them."""
    if a.text.startswith("U") or b.text.startswith("U"):
        return a if a.width >= b.width else b
    return parse_type(_SIGNED[max(_SIGNED.index(a.text), _SIGNED.index(b.text))])


def as_decimal(t):
    """An integer or decimal type as a decimal that holds each of its values."""
    if t.kind == "decimal":
        return t
    digits = {1: 3, 2: 5, 4: 10, 8: 20}[t.width]
    return decimal_type(digits, 0)


def arrow_type_text(arrow_type):
    """A parquet column's type as the plan text prints it."""
    if pa.types.is_decimal(arrow_type):
        return f"Decimal128({arrow_type.precision},{arrow_type.scale})"
    if pa.types.is_string(arrow_type) or pa.types.is_large_string(arrow_type) \
            or pa.types.is_string_view(arrow_type):
        return "Utf8"
    if pa.types.is_timestamp(arrow_type) and arrow_type.tz is None:
        unit = {"s": "Second", "ms": "Millisecond", "us": "Microsecond", "ns": "Nanosecond"}
        return f"Timestamp({unit[arrow_type.unit]}, None)"
    names = {pa.bool_(): "Boolean", pa.int8(): "Int8", pa.int16(): "Int16", pa.int32(): "Int32",
             pa.int64(): "Int64", pa.uint8(): "UInt8", pa.uint16(): "UInt16",
             pa.uint32(): "UInt32", pa.uint64(): "UInt64", pa.float32(): "Float32",
             pa.float64(): "Float64", pa.date32(): "Date32"}
    if arrow_type not in names:
        raise ValueError(f"the executor reads no parquet column of type {arrow_type}")
    return names[arrow_type]


def value_of(t, raw):
    """The value of one cell. A decimal comes from its unscaled integer."""
    if raw is None or t.kind != "decimal":
        return raw
    return decimal.Decimal(raw).scaleb(-t.scale)
