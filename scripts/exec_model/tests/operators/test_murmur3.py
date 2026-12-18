"""The engine's lane hash, vectorised: comet's murmur3 at seed 42 over each key as the engine hands it
to comet (`spark_partitioning.rs`), the key encoded by its declared type, since a frame has lost it.

The expected values are comet 0.6.0's own test vectors (`hash_funcs/murmur3.rs`), and, for the
encodings that are the engine's rather than comet's, the values comet's `spark_compatible_murmur3_hash`
gives over the bytes the engine hands it: a decimal's unscaled value as 16 little-endian bytes, an
unsigned value widened, a NaN canonicalized, a second key chained on the first's hash."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/operators/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.operators"

import numpy as np
import pandas as pd

from ..harness import main, raises
from ...operators.murmur3 import SEED, float_hashes, hashes, lane_ids


def hashed(values, type_text, dtype=None):
    frame = pd.DataFrame({"k": pd.Series(values, dtype=dtype)})
    return [int(h) for h in hashes(frame, ["k"], [type_text])]


def test_integers_are_comet_s_vectors_at_their_width():
    i32 = [1, 0, -1, 2**31 - 1, -2**31]
    assert hashed(i32, "Int32") == [0xdea578e3, 0x379fae8f, 0xa0590e3d, 0x07fb67e7, 0x2b1f0fc6]
    # Int8 hashes as an i32, as comet widens it.
    assert hashed([1, 0, -1], "Int8") == [0xdea578e3, 0x379fae8f, 0xa0590e3d]
    i64 = [1, 0, -1, 2**63 - 1, -2**63]
    assert hashed(i64, "Int64") == [0x99f0149d, 0x9c67b85d, 0xc8008529, 0xa05b5d7b, 0xcd1e64fb]


def test_floats_are_comet_s_vectors_and_negative_zero_is_zero():
    values = [1.0, 0.0, -0.0, -1.0, 99999999999.99999999999, -99999999999.99999999999]
    assert hashed(values, "Float64") == [0xe4876492, 0x9c67b85d, 0x9c67b85d, 0x13d81357, 0xb87e1595, 0xa0eef9f9]
    assert hashed(values, "Float32", "float32") == \
        [0xe434cc39, 0x379fae8f, 0x379fae8f, 0xdc0da8eb, 0xcbdc340f, 0xc0361c86]


def test_strings_are_comet_s_vectors_their_tail_bytes_signed():
    values = ["hello", "bar", "", "😁", "天地", "a", "ab", "abc", "abcd", "abcde"]
    expected = [3286402344, 2486176763, 142593372, 885025535, 2395000894, 1485273170, 0xfa37157b,
                1322437556, 0xe860e5cc, 814637928]
    assert hashed(values, "Utf8") == expected
    assert hashed(values, "Utf8", "object") == expected
    assert hashed(["Customer#000000001-ü-tail"], "LargeUtf8") == [3230807560]


def test_a_decimal_is_its_unscaled_value_at_the_declared_scale_in_sixteen_bytes():
    # The frame holds a decimal as float64; the engine casts every decimal to Decimal128(38, s).
    assert hashed([12.34, -12.34, 0.0], "Decimal128(15, 2)") == [926976821, 2043868783, 3994604197]
    assert hashed([0.5], "Decimal128(7, 1)") == [1972189829]
    assert hashed([123456789012.0], "Decimal128(12, 0)") == [2047734051]
    assert hashed([-0.000001], "Decimal128(19, 6)") == [3084642629]
    # Precision 38 is already the width the engine hashes.
    assert hashed([1234.0], "Decimal128(38, 0)") == [926976821]


def test_a_decimal_at_a_wide_scale_is_its_value_not_its_float_s_noise():
    """At scale 15 a decimal's unscaled value passes int64 above 9223 and has more digits than a
    float64 holds: the value is the shortest decimal within the float's noise, rebuilt in 128 bits
    (tpcds q75's `sales_amt`, `Decimal128(31,15)`: cents summed in float, 380.6399999999994 for
    380.64, laned apart from the engine before)."""
    floats = [1234.56, 12345.67, -98765.4321, 0.3 - 0.1, 380.6399999999994]
    assert hashed(floats, "Decimal128(31, 15)") == [3993119957, 320396066, 3211870834, 1807527882, 1006050055]
    assert hashed([1e20], "Decimal128(38, 15)") == [1076992967]  # 36 digits, past a default context's 28


def test_unsigned_dates_booleans_and_timestamps_hash_as_the_engine_widens_them():
    assert hashed([200], "UInt8") == [371175355]
    assert hashed([4_000_000_000], "UInt32") == [2702924294]
    assert hashed([np.uint64(2**64 - 1)], "UInt64", "uint64") == [3355477289]
    assert hashed([True, False], "Boolean") == [3735386339, 933211791]
    assert hashed([pd.Timestamp("1995-01-01")], "Date32") == [2799838959]
    assert hashed([pd.Timestamp(1_000_000_000_123, unit="ns")], "Timestamp(Nanosecond, None)") == [2651822398]


def test_every_nan_is_one_canonical_nan_though_a_frame_holds_none():
    # A frame holds a NaN as a NULL (`frame.py`), so the canonical bits are reached by the encoding
    # alone: f64 NaN, -NaN and a signalling payload all hash as Rust's `f64::NAN`.
    signalling = np.frombuffer(np.uint64(0x7FF0000000000001).tobytes(), "<f8")[0]
    values = np.array([np.nan, -np.nan, signalling])
    assert [int(h) for h in float_hashes(values, 8)] == [3013608911] * 3
    singles = np.array([0x7FC00000, 0xFFC00000, 0x7F800001], dtype=np.uint32).view(np.float32)
    assert [int(h) for h in float_hashes(singles, 4)] == [3945705866] * 3


def test_a_null_key_leaves_the_hash_where_it_was():
    assert hashed([None, 5], "Int64", "float64") == [SEED] + hashed([5], "Int64")
    assert hashed([None], "Utf8") == [SEED]
    assert hashed([pd.NaT], "Date32", "datetime64[s]") == [SEED]


def test_a_second_key_hashes_from_the_first_s_hash():
    frame = pd.DataFrame({"a": [7], "b": ["MAIL"]})
    assert [int(h) for h in hashes(frame, ["a", "b"], ["Int32", "Utf8"])] == [811191059]
    frame = pd.DataFrame({"a": [-3], "b": [2.50]})
    assert [int(h) for h in hashes(frame, ["a", "b"], ["Int64", "Decimal128(10, 2)"])] == [3381076568]
    # A null first key: the second starts from the seed.
    frame = pd.DataFrame({"a": [None], "b": ["MAIL"]})
    assert [int(h) for h in hashes(frame, ["a", "b"], ["Int64", "Utf8"])] == hashed(["MAIL"], "Utf8")


def test_the_lane_is_spark_s_pmod_of_the_hash_as_a_signed_int():
    frame = pd.DataFrame({"k": ["hello", "ab", "bar"]})
    assert list(lane_ids(frame, ["k"], ["Utf8"], 4)) == [0, 3, 3]
    assert list(lane_ids(frame.iloc[2:], ["k"], ["Utf8"], 3)) == [1]


def test_a_type_with_no_engine_encoding_is_refused():
    with raises(ValueError, match="Interval"):
        hashed([1], "Interval(DayTime)")


if __name__ == "__main__":
    raise SystemExit(main(globals()))
