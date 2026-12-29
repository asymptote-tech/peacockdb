//! Rule 3 on a set of one table's columns, the sets it is asked for, and the floor a filter's
//! lookup puts under a column's NDV.

use super::{
    Table, Toy, arithmetic, assert_near, binary, col, filter, int, ints, nullable_ints, unload,
};
use crate::optimizer::{Ask, Resolution};
use crate::plan::BinaryOp;

const N: i64 = 1000;
const COLUMNS: [&str; 7] = ["a", "b", "g", "h", "c", "f", "d"];

/// `g` holds 990 values over 1,000 rows, a key within the slack; `h` is a key of the rows it does
/// not leave NULL; `c` and `d`'s 97 × 89 combinations outnumber the rows; `c` and `f` together
/// are a key.
fn sets(name: &str, composites: &[&str]) -> Toy {
    let rows = 0..N;
    let tables: Vec<Table> = vec![(
        "sets",
        vec![
            ("a", ints(rows.clone().map(|i| i % 10))),
            ("b", ints(rows.clone().map(|i| i % 20))),
            ("g", ints(rows.clone().map(|i| if i < 990 { i } else { 0 }))),
            (
                "h",
                nullable_ints(rows.clone().map(|i| (i >= 100).then_some(i))),
            ),
            ("c", ints(rows.clone().map(|i| i % 97))),
            ("f", ints(rows.clone().map(|i| i / 97))),
            ("d", ints(rows.map(|i| i % 89))),
        ],
        1 << 20,
    )];
    Toy::new(name, tables, composites)
}

fn resolved(toy: &Toy, columns: &[&str]) -> Resolution {
    let tree = unload(toy.scan("sets", &COLUMNS));
    toy.estimate(tree.as_ref()).resolution("sets", columns)
}

#[test]
fn a_counted_set_is_its_count() {
    let toy = sets("counted", &["sets(c, d)"]);
    assert_eq!(resolved(&toy, &["d", "c"]), Resolution::Counted(1000));
}

#[test]
fn a_set_holding_a_key_within_the_slack_is_a_key_of_the_rows() {
    let toy = sets("slack", &[]);
    assert_eq!(resolved(&toy, &["g", "c"]), Resolution::Key(1000.0));
}

#[test]
fn a_set_holding_a_counted_key_set_is_a_key() {
    let toy = sets("holding", &["sets(c, f)"]);
    assert_eq!(resolved(&toy, &["c", "f", "d"]), Resolution::Key(1000.0));
}

#[test]
fn a_key_set_s_rows_are_those_less_the_most_nulls() {
    let toy = sets("nulls", &[]);
    assert_eq!(resolved(&toy, &["h", "a"]), Resolution::Key(900.0));
}

#[test]
fn a_product_within_the_rows_is_bounded() {
    let toy = sets("bounded", &[]);
    assert_eq!(resolved(&toy, &["a", "b"]), Resolution::Bounded);
}

#[test]
fn a_product_over_the_rows_with_no_key_is_unknown() {
    let toy = sets("unknown", &[]);
    assert_eq!(resolved(&toy, &["c", "d"]), Resolution::Unknown);
}

#[test]
fn a_key_just_under_the_slack_is_no_key() {
    // 979 values of 1,000 rows: under 98% of them, and 979 × 97 over the rows.
    let rows = 0..N;
    let tables: Vec<Table> = vec![(
        "edge",
        vec![
            ("u", ints(rows.clone().map(|i| if i < 979 { i } else { 0 }))),
            ("c", ints(rows.map(|i| i % 97))),
        ],
        1 << 20,
    )];
    let toy = Toy::new("slack_edge", tables, &[]);
    let tree = unload(toy.scan("edge", &["u", "c"]));
    assert_eq!(
        toy.estimate(tree.as_ref()).resolution("edge", &["u", "c"]),
        Resolution::Unknown
    );
}

fn asks_of(toy: &Toy, keys: &[&[usize]]) -> Vec<Ask> {
    let tree = unload(toy.scan("sets", &COLUMNS));
    let found = toy.estimate(tree.as_ref());
    let side = found.at(1).clone();
    found.record_asks();
    for keys in keys {
        found.key_ndv(&side, keys);
    }
    found.asks()
}

fn named(asks: &[Ask]) -> Vec<(String, Vec<String>, Resolution)> {
    let named = asks
        .iter()
        .map(|a| (a.table.clone(), a.columns.clone(), a.resolution.clone()));
    named.collect()
}

fn set(columns: &[&str], resolution: Resolution) -> (String, Vec<String>, Resolution) {
    let columns = columns.iter().map(|c| c.to_string()).collect();
    ("sets".to_string(), columns, resolution)
}

#[test]
fn an_asked_set_names_its_columns_in_schema_order() {
    let toy = sets("schema_order", &[]);
    let asks = asks_of(&toy, &[&[6, 5]]);
    assert_eq!(named(&asks), vec![set(&["f", "d"], Resolution::Bounded)]);
}

#[test]
fn each_set_is_asked_once_in_the_order_first_asked() {
    let toy = sets("first_asked", &[]);
    let asks = asks_of(&toy, &[&[1, 0], &[6, 4], &[0, 1], &[4, 6]]);
    let expected = vec![
        set(&["a", "b"], Resolution::Bounded),
        set(&["c", "d"], Resolution::Unknown),
    ];
    assert_eq!(named(&asks), expected);
}

#[test]
fn nothing_is_asked_unless_recorded_and_the_record_stops_at_its_reading() {
    let toy = sets("unrecorded", &[]);
    let tree = unload(toy.scan("sets", &COLUMNS));
    let found = toy.estimate(tree.as_ref());
    let side = found.at(1).clone();
    found.key_ndv(&side, &[0, 1]);
    assert!(found.asks().is_empty());
    found.record_asks();
    found.key_ndv(&side, &[0, 1]);
    assert_eq!(found.asks().len(), 1);
    found.key_ndv(&side, &[4, 6]);
    assert!(found.asks().is_empty());
}

#[test]
fn a_lookup_floors_a_column_s_ndv_at_one() {
    // A default keeps 0.8 of the 4 rows and thins `a` to 0.8 values: an equality on it keeps every
    // row, 1/1, where the bare NDV would keep 1.25 of them.
    let tables: Vec<Table> = vec![("t", vec![("a", ints(0..4))], 1 << 20)];
    let toy = Toy::new("floor", tables, &[]);
    let shifted = arithmetic(col(0, "a"), BinaryOp::Plus, int(1));
    let fifth = filter(
        toy.scan("t", &["a"]),
        binary(shifted, BinaryOp::Eq, int(0)),
        None,
    );
    let pinned = filter(fifth, binary(col(0, "a"), BinaryOp::Eq, int(2)), None);
    let found = toy.estimate(pinned.as_ref());
    assert_near(found.at(1).rows, 0.8, 1e-12);
    assert_near(found.at(0).rows, 0.8, 1e-12);
}
