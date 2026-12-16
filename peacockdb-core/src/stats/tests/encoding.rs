//! A value's encoding, which both counts read: one NaN, one zero, and a set's tuple whose
//! columns' lengths keep it apart from another with the same concatenation.

use std::sync::Arc;

use datafusion::arrow::array::{Float32Array, Float64Array, Int64Array, StringArray};

use crate::stats::Method;
use crate::stats::count::{Distinct, count_table};
use crate::stats::encode::Physical;
use crate::tests::parquet::{scratch, write_table};

fn encoded(value: &impl Physical) -> Vec<u8> {
    let mut out = Vec::new();
    value.encode(&mut out);
    out
}

/// Two NaN payloads, a negative NaN, the canonical one and `f32`'s, each widened.
fn nans() -> [f64; 5] {
    [
        f64::from_bits(0x7ff8_0000_0000_0001),
        f64::from_bits(0x7ff0_0000_0000_0002),
        -f64::NAN,
        f64::NAN,
        f64::from(f32::from_bits(0x7fc0_0003)),
    ]
}

#[test]
fn every_nan_is_one_value_and_negative_zero_is_zero() {
    for nan in nans() {
        assert_eq!(encoded(&nan), encoded(&f64::NAN), "{:x}", nan.to_bits());
    }
    assert_eq!(encoded(&f32::from_bits(0xffc0_0001)), encoded(&f64::NAN));
    assert_eq!(encoded(&-0.0f64), encoded(&0.0f64));
    assert_eq!(encoded(&-0.0f32), encoded(&0.0f64));
    assert_eq!(encoded(&1.5f32), encoded(&1.5f64));
    assert_ne!(encoded(&1.0f64), encoded(&f64::NAN));
}

#[test]
fn an_integer_is_its_value_widened_and_a_string_carries_its_length() {
    assert_eq!(encoded(&-2i32), encoded(&-2i64));
    assert_eq!(encoded(&-2i64), (-2i64).to_le_bytes());
    assert_eq!(encoded(&true), [1]);
    let bytes = datafusion::parquet::data_type::ByteArray::from("ab");
    assert_eq!(encoded(&bytes), [2, 0, 0, 0, b'a', b'b']);
}

/// Float columns of every NaN, both zeros and one other value: three values, exactly and
/// estimated alike, and a HyperLogLog fed the variants reads as one fed the canonical values.
#[test]
fn nans_and_zeros_count_once_exactly_and_estimated() {
    let dir = scratch("nans");
    let doubles: Vec<f64> = nans().into_iter().chain([-0.0, 0.0, 1.0]).collect();
    let floats: Vec<f32> = [
        f32::NAN,
        -f32::NAN,
        f32::from_bits(0x7fc0_0003),
        -0.0,
        0.0,
        1.0,
    ]
    .into_iter()
    .chain([1.0, 1.0])
    .collect();
    let path = write_table(
        &dir,
        "f",
        vec![
            ("d", Arc::new(Float64Array::from(doubles))),
            ("r", Arc::new(Float32Array::from(floats))),
        ],
        3,
    );
    for method in [Method::Exact, Method::Estimated] {
        let entry = count_table(&path, &[], method).expect("counted").entry();
        let ndv: Vec<u64> = entry.columns.iter().map(|(_, c)| c.ndv).collect();
        assert_eq!(ndv, [3, 3], "{method:?}");
    }

    let mut plain = Distinct::new(Method::Estimated);
    let mut variants = Distinct::new(Method::Estimated);
    for i in 0..100_000i64 {
        plain.insert(&encoded(&i));
        variants.insert(&encoded(&i));
    }
    plain.insert(&encoded(&f64::NAN));
    plain.insert(&encoded(&0.0f64));
    for value in nans().into_iter().chain([-0.0, 0.0]) {
        variants.insert(&encoded(&value));
    }
    assert_eq!(plain.count().1, Method::Estimated, "past the threshold");
    assert_eq!(variants.count(), plain.count());
}

/// `("ab", "c")` and `("a", "bc")` concatenate alike; their lengths keep them two tuples.
#[test]
fn a_set_whose_concatenations_collide_counts_both_tuples() {
    let dir = scratch("collide");
    let path = write_table(
        &dir,
        "t",
        vec![
            ("x", Arc::new(StringArray::from(vec!["ab", "a", "ab"]))),
            ("y", Arc::new(StringArray::from(vec!["c", "bc", "c"]))),
        ],
        8,
    );
    let set = vec!["x".to_string(), "y".to_string()];
    for method in [Method::Exact, Method::Estimated] {
        let entry = count_table(&path, std::slice::from_ref(&set), method)
            .expect("counted")
            .entry();
        assert_eq!(
            (entry.sets[0].ndv, entry.sets[0].method),
            (2, Method::Exact),
            "{method:?}"
        );
    }
    let ab = datafusion::parquet::data_type::ByteArray::from("ab");
    let c = datafusion::parquet::data_type::ByteArray::from("c");
    let a = datafusion::parquet::data_type::ByteArray::from("a");
    let bc = datafusion::parquet::data_type::ByteArray::from("bc");
    assert_ne!(
        [encoded(&ab), encoded(&c)].concat(),
        [encoded(&a), encoded(&bc)].concat()
    );
}

/// Exact up to 65,536 values and estimated past them, in an estimated count; the exact count
/// never estimates.
#[test]
fn an_estimated_count_is_exact_up_to_65536_values() {
    let mut exact = Distinct::new(Method::Exact);
    let mut estimated = Distinct::new(Method::Estimated);
    for i in 0..65_536i64 {
        exact.insert(&encoded(&i));
        estimated.insert(&encoded(&i));
    }
    assert_eq!(estimated.count(), (65_536, Method::Exact));
    exact.insert(&encoded(&65_536i64));
    estimated.insert(&encoded(&65_536i64));
    assert_eq!(exact.count(), (65_537, Method::Exact));
    assert_eq!(estimated.count().1, Method::Estimated);
}

/// A column of NULLs alone counts 0, and NULLs are no value of a column that has others.
#[test]
fn nulls_are_not_values() {
    let dir = scratch("nulls");
    let path = write_table(
        &dir,
        "t",
        vec![
            ("none", Arc::new(Int64Array::from(vec![None::<i64>; 4]))),
            (
                "some",
                Arc::new(Int64Array::from(vec![None, Some(1), Some(1), None])),
            ),
        ],
        8,
    );
    let entry = count_table(&path, &[], Method::Exact)
        .expect("counted")
        .entry();
    let ndv: Vec<u64> = entry.columns.iter().map(|(_, c)| c.ndv).collect();
    assert_eq!(ndv, [0, 1]);
}
