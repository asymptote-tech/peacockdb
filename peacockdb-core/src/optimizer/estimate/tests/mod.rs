//! The estimator's cases, ported with their values from the prototype's tests of its estimator
//! (`test_estimator.py`, `test_cardinality.py`, `test_cost.py`, `test_default_mark.py` and rule 3's
//! cases of `test_rule_r.py`), and the cases the port adds. Toy datasets are written, counted by
//! `analyze` and estimated over trees built here.

mod cardinality;
mod cost;
mod figures;
mod inputs;
mod lookup;
mod marks;
mod selectivity;

use crate::optimizer::tests::toy::{
    Table, Toy, arithmetic, assert_near, binary, coalesced, col, cross_join, dates, empty,
    fields_of, filter, grouped, hash_join, int, ints, is_null, like, loop_join, nullable_ints,
    project, scratch, strings, text, unload, write_parquet_with,
};

#[test]
fn two_scratch_directories_of_one_name_are_apart() {
    let (first, second) = (scratch("apart"), scratch("apart"));
    assert_ne!(first, second);
    assert!(first.is_dir() && second.is_dir());
}
