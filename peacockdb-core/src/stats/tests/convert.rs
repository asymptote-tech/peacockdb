//! A footer's bound as an `i128`, read by the type the plan declares for its column.

use datafusion::arrow::datatypes::{DataType, TimeUnit};
use datafusion::scalar::ScalarValue;

use crate::stats::scalar_as_i128;

#[test]
fn a_bound_of_the_declared_type_reads_in_the_key_summary_s_units() {
    let cases = [
        (ScalarValue::Int8(Some(-5)), DataType::Int8, -5),
        (
            ScalarValue::Int64(Some(i64::MIN)),
            DataType::Int64,
            i128::from(i64::MIN),
        ),
        (
            ScalarValue::UInt64(Some(u64::MAX)),
            DataType::UInt64,
            i128::from(u64::MAX),
        ),
        (ScalarValue::Date32(Some(19_000)), DataType::Date32, 19_000),
        (
            ScalarValue::Date64(Some(86_400_000)),
            DataType::Date64,
            86_400_000,
        ),
        (
            ScalarValue::TimestampMillisecond(Some(-3), None),
            DataType::Timestamp(TimeUnit::Millisecond, None),
            -3,
        ),
        (
            ScalarValue::TimestampNanosecond(Some(7), Some("+01:00".into())),
            DataType::Timestamp(TimeUnit::Nanosecond, Some("+01:00".into())),
            7,
        ),
        (
            ScalarValue::Decimal128(Some(12_345), 15, 2),
            DataType::Decimal128(15, 2),
            12_345,
        ),
    ];
    for (value, declared, read) in cases {
        assert_eq!(scalar_as_i128(&value, &declared), Some(read), "{value:?}");
    }
}

/// The footer stores a decimal at the file's precision, which the plan may widen.
#[test]
fn a_decimal_of_the_declared_scale_is_read_at_any_precision() {
    let value = ScalarValue::Decimal128(Some(-400), 5, 2);
    assert_eq!(
        scalar_as_i128(&value, &DataType::Decimal128(25, 2)),
        Some(-400)
    );
    assert_eq!(scalar_as_i128(&value, &DataType::Decimal128(25, 3)), None);
}

#[test]
fn a_bound_of_another_type_has_none() {
    let cases = [
        (ScalarValue::Int32(Some(1)), DataType::Int64),
        (ScalarValue::Date32(Some(1)), DataType::Int32),
        (
            ScalarValue::TimestampMillisecond(Some(1), None),
            DataType::Timestamp(TimeUnit::Microsecond, None),
        ),
        (
            ScalarValue::TimestampMillisecond(Some(1), None),
            DataType::Timestamp(TimeUnit::Millisecond, Some("+01:00".into())),
        ),
        (ScalarValue::Decimal128(Some(1), 5, 2), DataType::Int64),
    ];
    for (value, declared) in cases {
        assert_eq!(
            scalar_as_i128(&value, &declared),
            None,
            "{value:?} as {declared}"
        );
    }
}

#[test]
fn a_null_or_a_type_with_no_key_summary_has_none() {
    assert_eq!(
        scalar_as_i128(&ScalarValue::Int64(None), &DataType::Int64),
        None
    );
    assert_eq!(
        scalar_as_i128(&ScalarValue::Float64(Some(1.0)), &DataType::Float64),
        None
    );
    assert_eq!(
        scalar_as_i128(&ScalarValue::Utf8(Some("a".into())), &DataType::Utf8),
        None
    );
}
