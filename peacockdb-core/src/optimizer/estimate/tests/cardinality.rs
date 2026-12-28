//! Join cardinality: each rule on tables built so that its answer is known, and so that the rule
//! it replaced would have missed it.

use datafusion::common::JoinType;

use super::{
    Table, Toy, assert_near, binary, coalesced, col, cross_join, empty, fields_of, filter, grouped,
    hash_join, int, ints, is_null, unload,
};
use crate::plan::{BinaryOp, Expr, GpuNode};

/// A dimension of 1,000 keys over ten years and a fact whose 1,000 rows cover year 5 only; a fact
/// over every tenth key; ten customers with orders for the first five; line items keyed by
/// (item, order), a day in 0..9 each, and returns for every tenth line.
fn tables() -> Vec<Table> {
    let lines = 0..1000i64;
    let returned = (0..1000i64).step_by(10);
    vec![
        (
            "dates",
            vec![
                ("dk", ints(0..1000)),
                ("y", ints((0..1000).map(|k| k / 100))),
                ("m", ints((0..1000).map(|k| k % 7))),
            ],
            1 << 20,
        ),
        (
            "sales",
            vec![("sk", ints((0..1000).map(|i| 500 + i / 10)))],
            1 << 20,
        ),
        (
            "spread",
            vec![("pk", ints((0..1000).map(|i| (i / 10) * 10)))],
            1 << 20,
        ),
        ("cust", vec![("ck", ints(0..10))], 1 << 20),
        (
            "orders",
            vec![("ok", ints((0..40).map(|i| i % 5)))],
            1 << 20,
        ),
        (
            "lines",
            vec![
                ("li", ints(lines.clone().map(|i| i % 50))),
                ("lo", ints(lines.clone().map(|i| i / 50))),
                ("ld", ints(lines.map(|i| (i / 10) % 10))),
            ],
            1 << 20,
        ),
        (
            "returns",
            vec![
                ("ri", ints(returned.clone().map(|i| i % 50))),
                ("ro", ints(returned.map(|i| i / 50))),
            ],
            1 << 20,
        ),
    ]
}

fn toy(name: &str) -> Toy {
    Toy::new(name, tables(), &["lines(li, lo)", "returns(ri, ro)"])
}

fn rows(toy: &Toy, tree: Box<dyn GpuNode>) -> f64 {
    toy.estimate(unload(tree).as_ref()).at(0).rows
}

fn equal(index: u32, name: &str, value: i64) -> Expr {
    binary(col(index, name), BinaryOp::Eq, int(value))
}

/// The dimension's keys where `predicate` holds over its three columns.
fn dimension(toy: &Toy, predicate: Expr) -> Box<dyn GpuNode> {
    filter(
        toy.scan("dates", &["dk", "y", "m"]),
        predicate,
        Some(vec![0]),
    )
}

#[test]
fn a_scan_of_no_column_carries_its_row_marker_through_a_cross_join() {
    let toy = toy("marker");
    let crossed = cross_join(
        toy.scan("cust", &[]),
        toy.scan("orders", &["ok"]),
        Some(vec![1]),
    );
    assert_eq!(rows(&toy, crossed), 10.0 * 40.0);
}

#[test]
fn an_empty_relation_is_known_to_hold_no_row() {
    let toy = toy("empty");
    let fields = fields_of(toy.scan("cust", &["ck"]).as_ref());
    assert_eq!(rows(&toy, empty(fields)), 0.0);
}

#[test]
fn a_dimension_wider_than_the_fact_does_not_dilute_the_match() {
    let toy = toy("wider");
    let year = dimension(&toy, equal(1, "y", 5));
    let joined = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        year,
        toy.scan("sales", &["sk"]),
        None,
    );
    let found = rows(&toy, joined);
    assert!((found - 1000.0).abs() / 1000.0 < 0.02, "{found}");
}

#[test]
fn a_filter_unrelated_to_the_fact_spreads_over_the_whole_domain() {
    let toy = toy("unrelated");
    let weekday = dimension(&toy, equal(2, "m", 0));
    let joined = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        weekday,
        toy.scan("spread", &["pk"]),
        None,
    );
    let found = rows(&toy, joined);
    assert!(100.0 < found && found < 200.0, "{found}");
}

#[test]
fn a_semi_join_keeps_the_values_the_other_side_holds_and_an_anti_join_the_rest() {
    let toy = toy("semi");
    let typed = |join_type| {
        let (build, probe) = (toy.scan("cust", &["ck"]), toy.scan("orders", &["ok"]));
        rows(&toy, hash_join(join_type, vec![(0, 0)], build, probe, None))
    };
    assert_eq!(
        (typed(JoinType::LeftSemi), typed(JoinType::LeftAnti)),
        (5.0, 5.0)
    );
}

#[test]
fn a_left_join_keeps_its_unmatched_rows_and_they_are_null_on_the_other_side() {
    let toy = toy("left");
    let left = || {
        let (build, probe) = (toy.scan("cust", &["ck"]), toy.scan("orders", &["ok"]));
        hash_join(JoinType::Left, vec![(0, 0)], build, probe, None)
    };
    assert_eq!(rows(&toy, left()), 40.0 + 5.0);
    let unmatched = filter(left(), is_null(col(1, "ok")), None);
    assert_near(rows(&toy, unmatched), 5.0, 1e-9);
}

#[test]
fn a_filtered_key_table_meets_its_references_over_the_whole_table_s_keys() {
    let toy = toy("key_table");
    let lines = toy.scan("lines", &["li", "lo", "ld"]);
    let day = filter(lines, equal(2, "ld", 3), Some(vec![0, 1]));
    let returns = toy.scan("returns", &["ri", "ro"]);
    let joined = hash_join(JoinType::Inner, vec![(0, 0), (1, 1)], day, returns, None);
    assert_near(rows(&toy, joined), 10.0, 1.0);
}

#[test]
fn a_filtered_column_holds_only_the_values_the_filter_left() {
    let toy = toy("filtered_ndv");
    let year = filter(toy.scan("dates", &["y"]), equal(0, "y", 5), None);
    assert_eq!(rows(&toy, grouped(year, &[0])), 1.0);
}

#[test]
fn a_counted_key_set_is_the_set_s_ndv_on_the_side_that_carries_it() {
    let toy = toy("counted_set");
    let lines = toy.scan("lines", &["li", "lo", "ld"]);
    let day = filter(lines, equal(2, "ld", 0), Some(vec![0, 1]));
    let returns = toy.scan("returns", &["ri", "ro"]);
    let joined = hash_join(
        JoinType::RightSemi,
        vec![(0, 0), (1, 1)],
        day,
        returns,
        None,
    );
    assert_eq!(rows(&toy, joined), 100.0 * 100.0 / 1000.0);
}

/// A thousand keys: 100 on the preserved side, and 143 multiples of 7 on the other, 14 of them
/// among the 100 — a domain wider than either side's key count.
fn wide_domain(name: &str) -> Toy {
    let tables = vec![
        (
            "pre",
            vec![
                ("pk", ints(0..1000)),
                ("pv", ints((0..1000).map(|k| k % 10))),
            ],
            1 << 20,
        ),
        ("nul", vec![("nk", ints((0..143).map(|i| 7 * i)))], 1 << 20),
    ];
    Toy::new(name, tables, &[])
}

/// `join_type` of the 100 keys `pv = 3` keeps against the 143 multiples of 7, the 100 on the build
/// side, or on the probe for a Right type: the join's rows and the 100's.
fn wide_domain_join(join_type: JoinType) -> (f64, f64) {
    let toy = wide_domain(&format!("wide_{join_type}"));
    let kept = filter(
        toy.scan("pre", &["pk", "pv"]),
        equal(1, "pv", 3),
        Some(vec![0]),
    );
    let preserved = coalesced(kept);
    let other = toy.scan("nul", &["nk"]);
    let right = matches!(
        join_type,
        JoinType::Right | JoinType::RightSemi | JoinType::RightAnti
    );
    let (tree, preserved_at) = match right {
        true => (
            hash_join(join_type, vec![(0, 0)], other, preserved, None),
            3,
        ),
        false => (
            hash_join(join_type, vec![(0, 0)], preserved, other, None),
            2,
        ),
    };
    let found = toy.estimate(unload(tree).as_ref());
    (found.at(1).rows, found.at(preserved_at).rows)
}

#[test]
fn a_left_join_keeps_its_preserved_side_where_the_domain_is_wider_than_both_keys() {
    let (left, preserved) = wide_domain_join(JoinType::Left);
    assert!(left >= preserved, "{left} < {preserved}");
    assert_near(left, 100.0, 1.0);
}

#[test]
fn an_anti_join_keeps_the_unmatched_share_where_the_domain_is_wider_than_both_keys() {
    assert_near(wide_domain_join(JoinType::LeftAnti).0, 86.0, 2.0);
}

#[test]
fn a_right_anti_join_keeps_the_probe_s_unmatched_share_where_the_domain_is_wider() {
    assert_near(wide_domain_join(JoinType::RightAnti).0, 86.0, 2.0);
}

/// A join on no key pair, as a set the order joins by a one-row edge alone: no table's set and
/// no table's key, so its rows are the product of the sides' and nothing is asked.
#[test]
fn a_join_on_no_key_is_the_product_of_its_sides_and_asks_nothing() {
    let toy = toy("no_key");
    let dates = toy.scan("dates", &["dk"]);
    let tree = unload(cross_join(dates, toy.scan("sales", &["sk"]), None));
    let found = toy.estimate(tree.as_ref());
    let (build, probe) = (found.at(2).clone(), found.at(3).clone());
    found.record_asks();
    let joined = found.equi_join(&build, &probe, &[], 1.0);
    assert_eq!(joined.rows, build.rows * probe.rows);
    assert!(found.asks().is_empty());
}
