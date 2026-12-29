//! A filter's selectivity from NDV, bounds and NULLs: each rule on a column whose truth is known.

use datafusion::arrow::datatypes::DataType;
use datafusion::common::ScalarValue;

use super::{
    Toy, arithmetic, assert_near, binary, col, dates, filter, int, is_null, like, nullable_ints,
    project, strings, text,
};
use crate::optimizer::estimate::selectivity::DEFAULT;
use crate::plan::{BinaryOp, Expr, UnaryOp};

const ROWS: f64 = 1200.0;
/// 2000-01-01 in days since 1970-01-01.
const Y2K: i32 = 10_957;

/// `moy` is 1..12, a hundred rows each; `half` is NULL in half the rows, 1..10 in the rest; `one`
/// is always 7; `day` every day of 2000; `name` a to d.
fn toy(name: &str) -> Toy {
    let rows = 0..1200i64;
    let columns = vec![
        ("moy", nullable_ints(rows.clone().map(|i| Some(i % 12 + 1)))),
        (
            "half",
            nullable_ints(
                rows.clone()
                    .map(|i| (i % 2 == 1).then_some((i / 2) % 10 + 1)),
            ),
        ),
        ("one", nullable_ints(rows.clone().map(|_| Some(7)))),
        ("day", dates(rows.clone().map(|i| Y2K + (i % 366) as i32))),
        (
            "name",
            strings(rows.map(|i| ["a", "b", "c", "d"][i as usize % 4].to_string())),
        ),
    ];
    Toy::new(name, vec![("t", columns, 2000)], &[])
}

fn share(toy: &Toy, predicate: Expr) -> f64 {
    let scan = toy.scan("t", &["moy", "half", "one", "day", "name"]);
    toy.estimate(filter(scan, predicate, None).as_ref())
        .at(0)
        .rows
        / ROWS
}

fn compare(index: u32, name: &str, op: BinaryOp, value: Expr) -> Expr {
    binary(col(index, name), op, value)
}

fn moy(op: BinaryOp, value: i64) -> Expr {
    compare(0, "moy", op, int(value))
}

fn day(op: BinaryOp, value: i32) -> Expr {
    compare(
        3,
        "day",
        op,
        Expr::Literal(ScalarValue::Date32(Some(value))),
    )
}

#[test]
fn an_equality_is_one_value_of_ndv_and_nothing_outside_the_range() {
    let toy = toy("equality");
    assert_eq!(share(&toy, moy(BinaryOp::Eq, 4)), 1.0 / 12.0);
    assert_eq!(share(&toy, moy(BinaryOp::Eq, 13)), 0.0);
    assert_eq!(
        share(&toy, compare(4, "name", BinaryOp::Eq, text("e"))),
        0.0
    );
    assert_eq!(share(&toy, moy(BinaryOp::NotEq, 4)), 11.0 / 12.0);
}

#[test]
fn a_range_counts_the_evenly_spaced_values_it_covers() {
    let toy = toy("range");
    assert_near(share(&toy, moy(BinaryOp::LtEq, 4)), 4.0 / 12.0, 1e-12);
    assert_near(share(&toy, moy(BinaryOp::Lt, 4)), 3.0 / 12.0, 1e-12);
    let literal_first = binary(int(4), BinaryOp::GtEq, col(0, "moy"));
    assert_near(share(&toy, literal_first), 4.0 / 12.0, 1e-12);
    assert_eq!(share(&toy, moy(BinaryOp::Gt, 12)), 0.0);
    assert_eq!(share(&toy, moy(BinaryOp::GtEq, 1)), 1.0);
    let march = binary(
        day(BinaryOp::GtEq, Y2K + 60),
        BinaryOp::And,
        day(BinaryOp::Lt, Y2K + 91),
    );
    assert_near(share(&toy, march), 31.0 / 366.0, 1e-9);
}

#[test]
fn bounds_on_one_column_merge_before_anything_multiplies() {
    let toy = toy("merge");
    let between = binary(
        moy(BinaryOp::GtEq, 3),
        BinaryOp::And,
        moy(BinaryOp::LtEq, 5),
    );
    assert_near(share(&toy, between), 3.0 / 12.0, 1e-12);
    let empty = binary(moy(BinaryOp::Gt, 5), BinaryOp::And, moy(BinaryOp::Lt, 3));
    assert_eq!(share(&toy, empty), 0.0);
}

#[test]
fn an_or_of_equalities_on_one_column_is_its_distinct_values() {
    let toy = toy("value_set");
    let ones = binary(moy(BinaryOp::Eq, 1), BinaryOp::Or, moy(BinaryOp::Eq, 2));
    let three = binary(ones, BinaryOp::Or, moy(BinaryOp::Eq, 2));
    assert_eq!(share(&toy, three), 2.0 / 12.0);
    let name = compare(4, "name", BinaryOp::Eq, text("a"));
    let mixed = binary(moy(BinaryOp::Eq, 1), BinaryOp::Or, name);
    assert_near(
        share(&toy, mixed),
        1.0 / 12.0 + 1.0 / 4.0 - 1.0 / 48.0,
        1e-12,
    );
}

#[test]
fn null_matches_no_comparison() {
    let toy = toy("nulls");
    assert_eq!(
        share(&toy, compare(1, "half", BinaryOp::Eq, int(3))),
        0.5 / 10.0
    );
    assert_eq!(share(&toy, is_null(col(1, "half"))), 0.5);
    let present = Expr::unary(UnaryOp::IsNotNull, col(1, "half"));
    assert_eq!(share(&toy, present), 0.5);
}

#[test]
fn a_column_of_one_value_keeps_everything_or_nothing() {
    let toy = toy("one_value");
    assert_eq!(share(&toy, compare(2, "one", BinaryOp::GtEq, int(7))), 1.0);
    assert_eq!(share(&toy, compare(2, "one", BinaryOp::Gt, int(7))), 0.0);
    assert_eq!(share(&toy, compare(2, "one", BinaryOp::Eq, int(7))), 1.0);
}

#[test]
fn what_statistics_cannot_speak_to_is_the_default() {
    let toy = toy("default");
    assert_eq!(share(&toy, like(col(4, "name"), "a%", false)), DEFAULT);
    assert_eq!(share(&toy, like(col(4, "name"), "a%", true)), 1.0 - DEFAULT);
    let columns = binary(col(0, "moy"), BinaryOp::Gt, col(1, "half"));
    assert_eq!(share(&toy, columns), DEFAULT);
    assert_eq!(
        share(&toy, compare(4, "name", BinaryOp::Lt, text("b"))),
        DEFAULT
    );
    let negated = Expr::unary(UnaryOp::Not, moy(BinaryOp::Eq, 4));
    assert_eq!(share(&toy, negated), 11.0 / 12.0);
}

#[test]
fn a_column_of_no_base_is_the_default() {
    let toy = toy("computed");
    let scan = toy.scan("t", &["moy"]);
    let plus = arithmetic(col(0, "moy"), BinaryOp::Plus, int(1));
    let computed = project(scan, vec![(plus, "computed", DataType::Int64)]);
    let filtered = filter(computed, compare(0, "computed", BinaryOp::Eq, int(1)), None);
    assert_eq!(toy.estimate(filtered.as_ref()).at(0).rows / ROWS, DEFAULT);
}

#[test]
fn an_or_of_unknowns_is_one_unknown_not_their_union() {
    let toy = toy("unknowns");
    let unknown = |i: i64| {
        let shifted = arithmetic(col(0, "moy"), BinaryOp::Plus, int(i));
        binary(shifted, BinaryOp::Eq, int(i))
    };
    let unknowns = (1..400).fold(unknown(0), |all, i| binary(all, BinaryOp::Or, unknown(i)));
    assert_eq!(share(&toy, unknowns.clone()), DEFAULT);
    let anded = binary(unknowns, BinaryOp::And, moy(BinaryOp::Eq, 4));
    assert_near(share(&toy, anded), DEFAULT / 12.0, 1e-12);
}
