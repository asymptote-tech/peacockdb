//! A footer's bound as `i128`, through `executor`'s conversion of an Arrow value.

use datafusion::scalar::ScalarValue;

pub(crate) fn scalar_as_i128(value: &ScalarValue) -> Option<i128> {
    crate::executor::value_as_i128(value.to_array().ok()?.as_ref(), 0)
}
