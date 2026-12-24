//! Survival, one step at a time: which row group of a load a build's keys can meet.

use datafusion::arrow::datatypes::DataType;

use crate::executor::KeySummary;
use crate::optimizer::filters::survival::survives;

fn range(min: i128, max: i128, values: Option<Vec<i128>>) -> KeySummary {
    KeySummary {
        data_type: DataType::Int64,
        min: Some(min),
        max: Some(max),
        values,
        null: false,
    }
}

#[test]
fn no_key_leaves_no_group() {
    let none = KeySummary::empty(DataType::Int64);
    assert!(!survives(Some((0, 10)), &none));
    assert!(!survives(None, &none));
}

#[test]
fn a_group_with_no_bounds_stays() {
    assert!(survives(None, &range(0, 10, None)));
    assert!(survives(None, &range(0, 10, Some(vec![3]))));
}

#[test]
fn a_group_below_the_keys_goes() {
    let keys = range(10, 20, None);
    assert!(!survives(Some((0, 9)), &keys));
    assert!(survives(Some((0, 10)), &keys));
}

#[test]
fn a_group_above_the_keys_goes() {
    let keys = range(10, 20, None);
    assert!(!survives(Some((21, 30)), &keys));
    assert!(survives(Some((20, 30)), &keys));
}

#[test]
fn a_group_in_the_range_stays_only_with_one_of_few_values() {
    let keys = range(10, 20, Some(vec![10, 20]));
    assert!(!survives(Some((11, 19)), &keys));
    assert!(survives(Some((11, 20)), &keys));
    assert!(survives(Some((0, 10)), &keys));
}

#[test]
fn a_group_in_the_range_of_many_values_stays() {
    assert!(survives(Some((11, 19)), &range(10, 20, None)));
}
