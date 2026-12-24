//! A footer's bound as `i128`, through the key summary's conversion of an Arrow value.

use datafusion::arrow::datatypes::DataType;
use datafusion::scalar::ScalarValue;

pub(crate) fn scalar_as_i128(value: &ScalarValue, declared: &DataType) -> Option<i128> {
    let relabelled;
    let value = match (value, declared) {
        (ScalarValue::Decimal128(v, _, scale), DataType::Decimal128(precision, wanted))
            if scale == wanted =>
        {
            relabelled = ScalarValue::Decimal128(*v, *precision, *scale);
            &relabelled
        }
        _ => value,
    };
    if value.data_type() != *declared {
        return None;
    }
    let array = value.to_array().ok()?;
    crate::executor::key_value(array.as_ref(), 0, declared).ok()?
}
