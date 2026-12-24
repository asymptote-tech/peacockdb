//! [`KeySummary`](super::KeySummary): the type gate, an Arrow value as an `i128`, the
//! reduction of one array and the merge of several.

use std::collections::BTreeSet;

use datafusion::arrow::array::{Array, AsArray};
use datafusion::arrow::compute::{max, min};
use datafusion::arrow::datatypes::{
    DataType, Date32Type, Date64Type, Decimal128Type, Int8Type, Int16Type, Int32Type, Int64Type,
    TimeUnit, TimestampMicrosecondType, TimestampMillisecondType, TimestampNanosecondType,
    TimestampSecondType, UInt8Type, UInt16Type, UInt32Type, UInt64Type,
};

use super::{KEY_VALUES_LIMIT, KeySummary};

pub(crate) fn has_summary(data_type: &DataType) -> bool {
    matches!(
        data_type,
        DataType::Int8
            | DataType::Int16
            | DataType::Int32
            | DataType::Int64
            | DataType::UInt8
            | DataType::UInt16
            | DataType::UInt32
            | DataType::UInt64
            | DataType::Date32
            | DataType::Date64
            | DataType::Timestamp(_, _)
            | DataType::Decimal128(_, _)
    )
}

/// `$body` with `$typed` bound to `$array` downcast to the primitive array of `$declared`,
/// which [`has_summary`] admits and `$array` holds.
macro_rules! with_primitive {
    ($array:expr, $declared:expr, |$typed:ident| $body:expr) => {
        match $declared {
            DataType::Int8 => {
                let $typed = $array.as_primitive::<Int8Type>();
                $body
            }
            DataType::Int16 => {
                let $typed = $array.as_primitive::<Int16Type>();
                $body
            }
            DataType::Int32 => {
                let $typed = $array.as_primitive::<Int32Type>();
                $body
            }
            DataType::Int64 => {
                let $typed = $array.as_primitive::<Int64Type>();
                $body
            }
            DataType::UInt8 => {
                let $typed = $array.as_primitive::<UInt8Type>();
                $body
            }
            DataType::UInt16 => {
                let $typed = $array.as_primitive::<UInt16Type>();
                $body
            }
            DataType::UInt32 => {
                let $typed = $array.as_primitive::<UInt32Type>();
                $body
            }
            DataType::UInt64 => {
                let $typed = $array.as_primitive::<UInt64Type>();
                $body
            }
            DataType::Date32 => {
                let $typed = $array.as_primitive::<Date32Type>();
                $body
            }
            DataType::Date64 => {
                let $typed = $array.as_primitive::<Date64Type>();
                $body
            }
            DataType::Timestamp(TimeUnit::Second, _) => {
                let $typed = $array.as_primitive::<TimestampSecondType>();
                $body
            }
            DataType::Timestamp(TimeUnit::Millisecond, _) => {
                let $typed = $array.as_primitive::<TimestampMillisecondType>();
                $body
            }
            DataType::Timestamp(TimeUnit::Microsecond, _) => {
                let $typed = $array.as_primitive::<TimestampMicrosecondType>();
                $body
            }
            DataType::Timestamp(TimeUnit::Nanosecond, _) => {
                let $typed = $array.as_primitive::<TimestampNanosecondType>();
                $body
            }
            DataType::Decimal128(_, _) => {
                let $typed = $array.as_primitive::<Decimal128Type>();
                $body
            }
            other => unreachable!("{other} has no summary, which the gate checked"),
        }
    };
}

/// An `Err` where `array` does not hold `declared`: a batch holds its plan schema's types.
fn check_type(array: &dyn Array, declared: &DataType) -> Result<(), String> {
    match array.data_type() == declared {
        true => Ok(()),
        false => Err(format!(
            "a {} column does not hold the values of its declared {declared}",
            array.data_type()
        )),
    }
}

pub(crate) fn value(
    array: &dyn Array,
    row: usize,
    declared: &DataType,
) -> Result<Option<i128>, String> {
    if !has_summary(declared) {
        return Err(format!("a {declared} key has no summary"));
    }
    check_type(array, declared)?;
    if array.is_null(row) {
        return Ok(None);
    }
    Ok(Some(with_primitive!(array, declared, |typed| typed
        .value(row)
        .into())))
}

pub(crate) fn reduce(array: &dyn Array, declared: &DataType) -> Result<Option<KeySummary>, String> {
    if !has_summary(declared) {
        return Ok(None);
    }
    check_type(array, declared)?;
    let (min, max, values) = with_primitive!(array, declared, |typed| (
        min(typed).map(Into::into),
        max(typed).map(Into::into),
        distinct(typed.iter().flatten().map(Into::into)),
    ));
    Ok(Some(KeySummary {
        data_type: declared.clone(),
        min,
        max,
        values,
        null: array.null_count() > 0,
    }))
}

/// The distinct values ascending, or `None` past [`KEY_VALUES_LIMIT`], where collecting stops.
/// The iterator yields only the valid slots, so no value under a NULL is read.
fn distinct(values: impl Iterator<Item = i128>) -> Option<Vec<i128>> {
    let mut seen = BTreeSet::new();
    for value in values {
        seen.insert(value);
        if seen.len() > KEY_VALUES_LIMIT {
            return None;
        }
    }
    Some(seen.into_iter().collect())
}

pub(crate) fn merge(declared: &DataType, parts: &[KeySummary]) -> KeySummary {
    let mut merged = KeySummary::empty(declared.clone());
    for part in parts {
        debug_assert_eq!(&part.data_type, declared, "a key's lanes share its type");
        merged.min = combined(merged.min, part.min, i128::min);
        merged.max = combined(merged.max, part.max, i128::max);
        merged.null |= part.null;
        merged.values = match (merged.values, &part.values) {
            (Some(listed), Some(more)) => distinct(listed.into_iter().chain(more.iter().copied())),
            _ => None,
        };
    }
    merged
}

/// `pick` of the two where both are known, else the one that is.
fn combined(a: Option<i128>, b: Option<i128>, pick: fn(i128, i128) -> i128) -> Option<i128> {
    match (a, b) {
        (Some(a), Some(b)) => Some(pick(a, b)),
        (a, b) => a.or(b),
    }
}

#[cfg(test)]
mod tests;
