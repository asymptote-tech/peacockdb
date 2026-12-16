use std::sync::Arc;

use datafusion::arrow::array::{
    Array, Date32Array, Date64Array, Decimal128Array, Float64Array, Int8Array, Int64Array,
    TimestampMillisecondArray, TimestampNanosecondArray, UInt64Array,
};

use super::as_i128;

fn one(array: Arc<dyn Array>) -> Option<i128> {
    as_i128(array.as_ref(), 0)
}

#[test]
fn a_key_reads_as_i128_in_its_own_units() {
    assert_eq!(one(Arc::new(Int8Array::from(vec![-5]))), Some(-5));
    assert_eq!(
        one(Arc::new(Int64Array::from(vec![i64::MIN]))),
        Some(i128::from(i64::MIN))
    );
    assert_eq!(
        one(Arc::new(UInt64Array::from(vec![u64::MAX]))),
        Some(i128::from(u64::MAX))
    );
    assert_eq!(one(Arc::new(Date32Array::from(vec![19_000]))), Some(19_000));
    assert_eq!(
        one(Arc::new(Date64Array::from(vec![86_400_000]))),
        Some(86_400_000)
    );
    let zoned = TimestampNanosecondArray::from(vec![7]).with_timezone("+01:00");
    assert_eq!(one(Arc::new(zoned)), Some(7));
    assert_eq!(
        one(Arc::new(TimestampMillisecondArray::from(vec![-3]))),
        Some(-3)
    );
    let decimal = Decimal128Array::from(vec![12_345]).with_precision_and_scale(15, 2);
    assert_eq!(one(Arc::new(decimal.expect("a decimal"))), Some(12_345));
}

#[test]
fn a_null_or_another_type_has_none() {
    assert_eq!(one(Arc::new(Int64Array::from(vec![None::<i64>]))), None);
    assert_eq!(one(Arc::new(Float64Array::from(vec![1.0]))), None);
}
