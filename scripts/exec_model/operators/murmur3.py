"""The engine's lane hash over a frame: comet's Spark murmur3 at seed 42, vectorised, each key encoded
as `spark_partitioning.rs` hands it to comet. A frame has lost its keys' types (`plans/tables.py`),
so each key is encoded by its declared type: an integer of up to 32 bits, a date, a Boolean, a UInt8
or UInt16 as four bytes; a 64-bit integer, a UInt32 and a timestamp as eight; a UInt64 by its bits;
a float by its bits, NaN canonical, -0.0 as 0; a decimal as its unscaled value in sixteen bytes, the
float read as the shortest decimal within its noise; a string by its UTF-8 bytes, the tail after the
last whole word a signed byte at a time. A NULL key leaves a row's hash where it was.
architecture.md, "Rehash and the comet hash", has the departures.
"""

from __future__ import annotations

import decimal
import re

import numpy as np
import pandas as pd
import pyarrow as pa

SEED = 42

_C1, _C2 = np.uint32(0xCC9E2D51), np.uint32(0x1B873593)
_FOUR = frozenset({"Int8", "Int16", "Int32", "UInt8", "UInt16", "Date32", "Boolean"})
_EIGHT = frozenset({"Int64", "UInt32", "UInt64", "Date64"})
_TIMESTAMP = re.compile(r"Timestamp\((Second|Millisecond|Microsecond|Nanosecond), [^)]*\)")
_UNITS = {"Second": "s", "Millisecond": "ms", "Microsecond": "us", "Nanosecond": "ns"}
_DECIMAL = re.compile(r"Decimal128\(\d+, ?(\d+)\)")
#: Rust's `f64::NAN` and `f32::NAN`, the one NaN the engine hashes
_NAN64, _NAN32 = np.uint64(0x7FF8000000000000), np.uint32(0x7FC00000)


def lane_ids(frame: pd.DataFrame, keys: list[str], types: list[str], lanes: int) -> np.ndarray:
    """Each row's lane: Spark's `pmod` of its hash read as an i32."""
    return np.mod(hashes(frame, keys, types).view(np.int32).astype(np.int64), lanes)


def hashes(frame: pd.DataFrame, keys: list[str], types: list[str]) -> np.ndarray:
    """Each row's hash over `keys`, of the declared `types`, the second key hashed from the first's."""
    h = np.full(len(frame), SEED, dtype=np.uint32)
    for key, type_text in zip(keys, types):
        values = frame[key]
        valid = values.notna().to_numpy()
        if type_text in ("Utf8", "LargeUtf8"):
            h[valid] = _string_hash(values[valid], h[valid])
        else:
            words = _words(values[valid], type_text)
            h[valid] = _fixed_hash(words, h[valid])
    return h


def float_hashes(values: np.ndarray, width: int) -> np.ndarray:
    """`values`' hashes from the seed as floats of `width` bytes: what a float key's bits give."""
    return _fixed_hash(_float_words(values, width), np.full(len(values), SEED, dtype=np.uint32))


def _words(values: pd.Series, type_text: str) -> list[np.ndarray]:
    """The little-endian 32-bit words of each value as the engine's array holds it."""
    if type_text in _FOUR or type_text in _EIGHT:
        width = 4 if type_text in _FOUR else 8
        if type_text in ("Date32", "Date64"):
            unit = "D" if type_text == "Date32" else "ms"
            ints = values.to_numpy().astype(f"datetime64[{unit}]").astype(np.int64)
        elif type_text == "UInt64":
            ints = values.to_numpy().astype(np.uint64).view(np.int64)
        else:
            ints = values.to_numpy().astype(np.int64)
        return _int_words(ints, width)
    if type_text in ("Float32", "Float64"):
        return _float_words(values.to_numpy(), 4 if type_text == "Float32" else 8)
    if (timestamp := _TIMESTAMP.fullmatch(type_text)) is not None:
        unit = _UNITS[timestamp[1]]
        return _int_words(values.to_numpy().astype(f"datetime64[{unit}]").astype(np.int64), 8)
    if (decimal := _DECIMAL.fullmatch(type_text)) is not None:
        return _decimal_words(values.to_numpy(dtype=np.float64), int(decimal[1]))
    raise ValueError(f"type `{type_text}` has no encoding in the engine's lane hash")


#: How far, relative, a float may sit from the decimal it carries: a sum of cents in float64 drifts
#: by up to 1.4e-14 (tpcds q75); a decimal of 13 or more significant digits is past telling apart.
_DECIMAL_NOISE = 1e-12


def _decimal_words(floats: np.ndarray, scale: int) -> list[np.ndarray]:
    """Each float's decimal as a `Decimal128(38, scale)`'s sixteen bytes. The decimal is the one of
    fewest places, up to the scale, within `_DECIMAL_NOISE` of the float: at a wide scale the
    unscaled value has more digits than the float and passes int64, so neither `rint(v × 10^s)`
    nor the float's exact binary value is the decimal the engine holds."""
    places = np.full(len(floats), scale)
    for k in range(scale - 1, -1, -1):
        near = np.abs(floats - np.round(floats, k)) <= _DECIMAL_NOISE * np.abs(floats)
        places = np.where(near, k, places)
    context = decimal.Context(prec=40, rounding=decimal.ROUND_HALF_UP)  # a Decimal128's 38 digits
    quantum, words = decimal.Decimal(1).scaleb(-scale), np.zeros((4, len(floats)), dtype=np.uint32)
    for at, (value, k) in enumerate(zip(floats, places)):
        exact = decimal.Decimal(f"{value:.{k}f}").quantize(quantum, context=context)
        unscaled = int(exact.scaleb(scale)) % (1 << 128)
        for word in range(4):
            words[word, at] = unscaled >> (32 * word) & 0xFFFFFFFF
    return list(words)


def _int_words(ints: np.ndarray, width: int) -> list[np.ndarray]:
    bits = ints.astype(np.int64).view(np.uint64)
    low = (bits & np.uint64(0xFFFFFFFF)).astype(np.uint32)
    return [low] if width == 4 else [low, (bits >> np.uint64(32)).astype(np.uint32)]


def _float_words(values: np.ndarray, width: int) -> list[np.ndarray]:
    if width == 4:
        floats = values.astype(np.float32)
        bits = np.where(np.isnan(floats), _NAN32, floats.view(np.uint32))
        return [np.where(floats == 0, np.uint32(0), bits)]
    floats = values.astype(np.float64)
    bits = np.where(np.isnan(floats), _NAN64, floats.view(np.uint64))
    bits = np.where(floats == 0, np.uint64(0), bits)
    return [(bits & np.uint64(0xFFFFFFFF)).astype(np.uint32), (bits >> np.uint64(32)).astype(np.uint32)]


def _fixed_hash(words: list[np.ndarray], h: np.ndarray) -> np.ndarray:
    for word in words:
        h = _mix_h1(h, _mix_k1(word))
    return _fmix(h, np.uint32(4 * len(words)))


def _string_hash(values: pd.Series, h: np.ndarray) -> np.ndarray:
    array = pa.array(values.to_numpy(dtype=object), type=pa.large_string())
    _, offsets_buffer, data_buffer = array.buffers()
    offsets = np.frombuffer(offsets_buffer, dtype=np.int64)[array.offset:array.offset + len(array) + 1]
    data = np.frombuffer(data_buffer, dtype=np.uint8) if data_buffer is not None else np.zeros(0, np.uint8)
    start, length = offsets[:-1], np.diff(offsets)
    whole = length // 4
    h = h.copy()
    for w in range(int(whole.max(initial=0))):
        at = whole > w
        i = start[at] + 4 * w
        word = (data[i].astype(np.uint32) | data[i + 1].astype(np.uint32) << np.uint32(8)
                | data[i + 2].astype(np.uint32) << np.uint32(16) | data[i + 3].astype(np.uint32) << np.uint32(24))
        h[at] = _mix_h1(h[at], _mix_k1(word))
    for t in range(3):
        at = length - 4 * whole > t
        byte = data[start[at] + 4 * whole[at] + t].view(np.int8).astype(np.int32).view(np.uint32)
        h[at] = _mix_h1(h[at], _mix_k1(byte))
    return _fmix(h, length.astype(np.uint32))


def _rotl(x: np.ndarray, r: int) -> np.ndarray:
    return (x << np.uint32(r)) | (x >> np.uint32(32 - r))


def _mix_k1(k: np.ndarray) -> np.ndarray:
    return _rotl(k * _C1, 15) * _C2


def _mix_h1(h: np.ndarray, k: np.ndarray) -> np.ndarray:
    return _rotl(h ^ k, 13) * np.uint32(5) + np.uint32(0xE6546B64)


def _fmix(h: np.ndarray, length) -> np.ndarray:
    h = h ^ length
    h = h ^ (h >> np.uint32(16))
    h = h * np.uint32(0x85EBCA6B)
    h = h ^ (h >> np.uint32(13))
    h = h * np.uint32(0xC2B2AE35)
    return h ^ (h >> np.uint32(16))
