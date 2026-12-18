"""A batch's bytes in the engine's widths: `common.rs`'s `type_structural_size` per column of the
declared type, plus the strings' content bytes, which a batch of Arrow arrays is read for. The
prototype prices so behind `Fidelity.ENGINE`; under `Fidelity.PANDAS` a batch is pandas' bytes.

`overhead` is what a batch boundary adds: the validity bitmap and Boolean's packing rounded up to
a whole byte, and a string's one offset more than its rows. Taken out, a node's bytes are linear
in its rows and content, so two runs that cut the same rows into different batches agree.
"""

from __future__ import annotations

import re
from fractions import Fraction

#: Bytes a row of each fixed-width type holds, its validity bit aside.
_FIXED = {
    "Int8": 1, "UInt8": 1, "Int16": 2, "UInt16": 2, "Int32": 4, "UInt32": 4, "Float32": 4, "Date32": 4,
    "Int64": 8, "UInt64": 8, "Float64": 8, "Date64": 8,
}
#: Bytes an offset takes, for the types whose content is counted apart.
_OFFSETS = {"Utf8": 4, "LargeUtf8": 8}
_TIMESTAMP = re.compile(r"Timestamp\((Second|Millisecond|Microsecond|Nanosecond), [^)]*\)")


def structural_size(type_text: str, rows: int) -> int:
    """A column of `rows` rows of the declared type, its content aside."""
    bitmap = (rows + 7) // 8
    if type_text == "Boolean":
        return bitmap + (rows + 7) // 8
    if type_text in _FIXED:
        return bitmap + rows * _FIXED[type_text]
    if type_text in _OFFSETS:
        return bitmap + (rows + 1) * _OFFSETS[type_text]
    if type_text.startswith("Decimal128("):
        return bitmap + rows * 16
    if _TIMESTAMP.fullmatch(type_text):
        return bitmap + rows * 8
    raise ValueError(f"type `{type_text}` has no width in type_structural_size")


def is_string(type_text: str) -> bool:
    return type_text in _OFFSETS


def batch_bytes(types, rows: int, content: int) -> int:
    """A batch of `rows` rows under `types`, its string columns holding `content` bytes."""
    return sum(structural_size(t, rows) for t in types) + content


def overhead(types, rows: int) -> Fraction:
    """What `batch_bytes` charges a batch of `rows` rows beyond each row's share: a bitmap's (and a
    Boolean's data's) rounding to whole bytes, and a string's extra offset."""
    rounding = Fraction((rows + 7) // 8) - Fraction(rows, 8)
    total = Fraction(0)
    for t in types:
        total += rounding * (2 if t == "Boolean" else 1)
        total += _OFFSETS.get(t, 0)
    return total
