//! The answer rule over rows written by hand: ties in two orders, NULL keys, a key outside the
//! output, a cut inside a tie, an unordered limit, and a float key under a tolerance.

use super::{CellClass, rows_meet};
use crate::test_support::AnswerOrder;

fn rows(cells: &[&[&str]]) -> Vec<Vec<String>> {
    cells
        .iter()
        .map(|row| row.iter().map(|cell| cell.to_string()).collect())
        .collect()
}

fn keyed(keys: &[usize], skip: usize, fetch: Option<usize>) -> AnswerOrder {
    AnswerOrder::Keyed {
        keys: keys.to_vec(),
        skip,
        fetch,
    }
}

fn meets(order: &AnswerOrder, want: &[&[&str]], got: &[&[&str]]) -> Result<(), String> {
    rows_meet(
        order,
        &rows(want),
        &rows(got),
        ["the written", "the opt"],
        CellClass::Exact,
    )
}

/// tpcds q73's shape: `ORDER BY cnt DESC, c_last_name`, two rows tied on both. Either order is
/// the answer; rows out of their keys' order are not.
#[test]
fn tied_rows_meet_in_either_order() {
    let order = keyed(&[0, 1], 0, None);
    let written: &[&[&str]] = &[
        &["5", "Hamilton", "Nicholas"],
        &["5", "Hamilton", "Harry"],
        &["4", "Jones", "Cynthia"],
    ];
    let swapped: &[&[&str]] = &[
        &["5", "Hamilton", "Harry"],
        &["5", "Hamilton", "Nicholas"],
        &["4", "Jones", "Cynthia"],
    ];
    assert_eq!(meets(&order, written, swapped), Ok(()));
    let out_of_order: &[&[&str]] = &[
        &["4", "Jones", "Cynthia"],
        &["5", "Hamilton", "Harry"],
        &["5", "Hamilton", "Nicholas"],
    ];
    let said = meets(&order, written, out_of_order).expect_err("keys out of order");
    assert!(said.contains("row 0"), "{said}");
    let other_row: &[&[&str]] = &[
        &["5", "Hamilton", "Harry"],
        &["5", "Hamilton", "Nicola"],
        &["4", "Jones", "Cynthia"],
    ];
    assert!(meets(&order, written, other_row).is_err());
}

/// A NULL key renders empty, and two NULL keys tie: tpcds q18's rollup rows.
#[test]
fn null_keys_tie_with_each_other() {
    let order = keyed(&[0, 1], 0, None);
    let written: &[&[&str]] = &[&["a", "", "1"], &["a", "", "2"], &["b", "x", "3"]];
    let swapped: &[&[&str]] = &[&["a", "", "2"], &["a", "", "1"], &["b", "x", "3"]];
    assert_eq!(meets(&order, written, swapped), Ok(()));
}

/// A sort key that is no output column cannot tell a tie from an order, so the rows are held
/// row for row.
#[test]
fn a_key_outside_the_output_is_held_row_for_row() {
    let written: &[&[&str]] = &[&["1", "x"], &["1", "y"]];
    let swapped: &[&[&str]] = &[&["1", "y"], &["1", "x"]];
    assert!(meets(&AnswerOrder::Sequence, written, swapped).is_err());
    assert_eq!(meets(&AnswerOrder::Sequence, written, written), Ok(()));
}

/// A cut inside a run of ties may keep other tied rows: the run at the cut is held by its keys
/// and its count. Where the answer is shorter than the fetch there is no cut, and the run is a
/// multiset again.
#[test]
fn the_run_at_a_cut_is_held_by_its_keys_and_count() {
    let written: &[&[&str]] = &[&["1", "a"], &["2", "b"], &["2", "c"]];
    let other_ties: &[&[&str]] = &[&["1", "a"], &["2", "d"], &["2", "b"]];
    assert_eq!(meets(&keyed(&[0], 0, Some(3)), written, other_ties), Ok(()));
    assert!(meets(&keyed(&[0], 0, Some(4)), written, other_ties).is_err());
    assert!(meets(&keyed(&[0], 0, None), written, other_ties).is_err());
    let other_key: &[&[&str]] = &[&["1", "a"], &["2", "b"], &["3", "c"]];
    assert!(meets(&keyed(&[0], 0, Some(3)), written, other_key).is_err());
    // An offset cuts the first run too.
    let first_cut: &[&[&str]] = &[&["1", "z"], &["2", "b"], &["2", "c"]];
    assert_eq!(meets(&keyed(&[0], 1, None), written, first_cut), Ok(()));
    assert!(meets(&keyed(&[0], 0, None), written, first_cut).is_err());
}

/// A limit with no sort fixes how many rows and nothing else, whatever the line declares.
#[test]
fn an_unordered_limit_is_held_by_its_count() {
    let order = AnswerOrder::UnorderedLimit { skip: 0, fetch: 2 };
    let written: &[&[&str]] = &[&["1"], &["2"]];
    assert_eq!(meets(&order, written, &[&["7"], &["8"]]), Ok(()));
    let said = meets(&order, written, &[&["7"]]).expect_err("one row short");
    assert!(said.contains("2 rows"), "{said}");
}

/// tpcds q38: one row under `fetch=100`. The cut took nothing, so the answer is a multiset.
#[test]
fn a_one_row_answer_under_a_fetch_is_a_multiset() {
    let order = AnswerOrder::UnorderedLimit {
        skip: 0,
        fetch: 100,
    };
    assert_eq!(meets(&order, &[&["107"]], &[&["107"]]), Ok(()));
    assert!(meets(&order, &[&["107"]], &[&["108"]]).is_err());
    let skipped = AnswerOrder::UnorderedLimit {
        skip: 1,
        fetch: 100,
    };
    assert_eq!(meets(&skipped, &[&["107"]], &[&["108"]]), Ok(()));
}

/// No sort at all: a multiset.
#[test]
fn an_unordered_answer_is_a_multiset() {
    let written: &[&[&str]] = &[&["1", "x"], &["2", "y"], &["2", "y"]];
    let shuffled: &[&[&str]] = &[&["2", "y"], &["1", "x"], &["2", "y"]];
    assert_eq!(meets(&AnswerOrder::Unordered, written, shuffled), Ok(()));
    let once: &[&[&str]] = &[&["2", "y"], &["1", "x"], &["1", "x"]];
    assert!(meets(&AnswerOrder::Unordered, written, once).is_err());
}

/// A stddev line at `tp1-single` meets a section another mode wrote, a few ULP apart, and its
/// float sort key is compared under the line's class too: within it under `approx_std`, and
/// exactly under `exact`.
#[test]
fn a_float_key_is_compared_under_the_lines_class() {
    let order = keyed(&[1], 0, None);
    let written = rows(&[&["a", "0.31622776601683794"], &["b", "0.1"]]);
    let drifted = rows(&[&["a", "0.316227766016838"], &["b", "0.1"]]);
    let names = ["the written", "the opt"];
    assert_eq!(
        rows_meet(&order, &written, &drifted, names, CellClass::Within(1e-11)),
        Ok(())
    );
    assert!(rows_meet(&order, &written, &drifted, names, CellClass::Exact).is_err());
}
