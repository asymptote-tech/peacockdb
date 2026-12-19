//! The whole-answer comparator over batches, and the table text's escape: no dataset, no run,
//! no file.
//!
//! What `assert_answer`'s tolerance arm reaches under `data_fusion(sort, approx)`, and what
//! the device's `live_cpu` compare reaches with no tolerance at all. Driven here as
//! [`results_match`] so a wrong answer can be shown failing without a DataFusion run behind
//! it — `assert_results_match` panics, and a panic is not a thing a case can assert on
//! cheaply.

use std::sync::Arc;

use datafusion::arrow::array::{Float64Array, Int64Array, RecordBatch, StringArray};
use datafusion::arrow::datatypes::{DataType, Field, Schema};

use super::{assert_results_match, batches_to_str, results_match, split_cells};
use crate::test_support::RowOrder;
use crate::test_support::corpus::CpuOracle;
use crate::test_support::fingerprint::{fingerprint_of, fingerprint_of_rendered};

/// `(k, v)` with `v` a float, so the tolerant arm keys on `k` and compares `v`.
fn answer(rows: &[(i64, f64)]) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("k", DataType::Int64, false),
        Field::new("v", DataType::Float64, false),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int64Array::from(
                    rows.iter().map(|(k, _)| *k).collect::<Vec<i64>>(),
                )),
                Arc::new(Float64Array::from(
                    rows.iter().map(|(_, v)| *v).collect::<Vec<f64>>(),
                )),
            ],
        )
        .expect("a batch"),
    ]
}

/// The tolerance `data_fusion(sort, approx)` declares, read off the oracle rather than
/// written again here: a line's oracle and what this comparator is held to are one number.
fn tolerant() -> Option<f64> {
    CpuOracle::SortApprox.rel_tol()
}

#[test]
fn the_tolerant_oracle_accepts_a_float_a_reassociated_sum_would_move() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let drifted = answer(&[(1, 1.0 + 1e-15), (2, 2.0)]);
    assert_eq!(results_match(&oracle, &drifted, tolerant()), Ok(()));
}

#[test]
fn the_tolerant_oracle_fails_past_its_tolerance() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let wrong = answer(&[(1, 1.000_001), (2, 2.0)]);
    let said = results_match(&oracle, &wrong, tolerant()).expect_err("1e-6 is past 1e-12");
    assert!(said.contains("rel diff"), "{said}");
}

/// A changed non-float cell moves the row's KEY, so the tolerance never gets to look at the
/// floats: the answer holds a row the oracle does not.
#[test]
fn the_tolerant_oracle_fails_on_a_row_the_oracle_does_not_have() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let wrong = answer(&[(1, 1.0), (3, 2.0)]);
    let said = results_match(&oracle, &wrong, tolerant()).expect_err("key 3 is not in the oracle");
    assert!(said.contains("absent"), "{said}");
}

#[test]
fn the_tolerant_oracle_fails_on_a_missing_row() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let short = answer(&[(1, 1.0)]);
    let said = results_match(&oracle, &short, tolerant()).expect_err("a row is gone");
    assert!(said.contains("row keys differ"), "{said}");
}

/// A row the answer returned twice where the oracle has it once: the keys agree and only the
/// multiplicity does not, which is the one thing a set compare would miss.
#[test]
fn the_tolerant_oracle_fails_on_a_duplicated_row() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let doubled = answer(&[(1, 1.0), (1, 1.0), (2, 2.0)]);
    let said = results_match(&oracle, &doubled, tolerant()).expect_err("one row came back twice");
    assert!(said.contains("multiplicity"), "{said}");
}

/// No tolerance is what the device's `live_cpu` compare passes, and there a digit is a
/// different answer — the drift the tolerant arm accepts fails here.
#[test]
fn the_exact_oracle_fails_on_the_drift_the_tolerant_one_accepts() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let drifted = answer(&[(1, 1.0 + 1e-15), (2, 2.0)]);
    assert_eq!(results_match(&oracle, &oracle, None), Ok(()));
    let said = results_match(&oracle, &drifted, None).expect_err("exact means the same bytes");
    assert!(said.contains("exact compare"), "{said}");
}

/// The panicking wrapper still names the query it was comparing. Its callers hand it a
/// `dataset/query at mode` string and read it out of the failure, so the split must not have
/// dropped it.
#[test]
fn the_panicking_wrapper_names_the_query() {
    let oracle = answer(&[(1, 1.0)]);
    let wrong = answer(&[(1, 2.0)]);
    let fell = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert_results_match(&oracle, &wrong, None, "tpch/q1 at tp1-single")
    }))
    .expect_err("a wrong answer panics");
    let said = fell
        .downcast_ref::<String>()
        .expect("the panic carries a message");
    assert!(said.starts_with("tpch/q1 at tp1-single: "), "{said}");
}

/// A NaN against a number is a difference. `NaN > tol` is false, so the magnitude test alone
/// accepts it, and two NaNs are the same absent value and must still agree.
#[test]
fn the_tolerant_oracle_fails_on_a_nan_against_a_number() {
    let oracle = answer(&[(1, 1.0), (2, 2.0)]);
    let nan = answer(&[(1, f64::NAN), (2, 2.0)]);
    let said = results_match(&oracle, &nan, tolerant()).expect_err("NaN is not 1.0");
    assert!(said.contains("rel diff") || said.contains("NaN"), "{said}");
    assert!(results_match(&nan, &oracle, tolerant()).is_err());
    assert_eq!(results_match(&nan, &nan, tolerant()), Ok(()));
}

/// `NoSort` renders the rows in the order the batches hold them; `Sort` sorts them.
#[test]
fn no_sort_rendering_keeps_the_batches_order() {
    let rows = answer(&[(2, 0.5), (1, 1.5)]);
    let data = |text: String| -> Vec<String> {
        text.lines()
            .skip(3)
            .filter(|l| l.starts_with('|'))
            .map(str::to_string)
            .collect()
    };
    let kept = data(batches_to_str(&rows, RowOrder::NoSort));
    assert!(
        kept[0].starts_with("| 2 ") && kept[1].starts_with("| 1 "),
        "{kept:?}"
    );
    let sorted = data(batches_to_str(&rows, RowOrder::Sort));
    assert!(
        sorted[0].starts_with("| 1 ") && sorted[1].starts_with("| 2 "),
        "{sorted:?}"
    );
}

/// One string column holding `values`.
fn strings(values: &[&str]) -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![Field::new("s", DataType::Utf8, false)]));
    vec![
        RecordBatch::try_new(schema, vec![Arc::new(StringArray::from(values.to_vec()))])
            .expect("a batch"),
    ]
}

/// `value`'s data line as the writer renders it, and that line read back by `split_cells`.
fn round_trip(value: &str) -> (String, Vec<String>) {
    let text = batches_to_str(&strings(&[value]), RowOrder::NoSort);
    let line = text.lines().nth(3).expect("a data line").to_string();
    let cells = split_cells(&line);
    (line, cells)
}

// The lines below are the ones `testdata/test_duckdb_result.py`'s `Escape` holds DuckDB's
// writer to, so a section either side wrote reads back the same.

#[test]
fn a_pipe_in_a_cell_round_trips() {
    assert_eq!(
        round_trip("a|b"),
        ("| a\\|b |".to_string(), vec!["a|b".to_string()])
    );
}

#[test]
fn a_backslash_in_a_cell_round_trips() {
    assert_eq!(
        round_trip("x\\y"),
        ("| x\\\\y |".to_string(), vec!["x\\y".to_string()])
    );
}

#[test]
fn a_line_break_in_a_cell_round_trips() {
    let text = batches_to_str(&strings(&["l\nm"]), RowOrder::NoSort);
    assert_eq!(
        text.lines().collect::<Vec<_>>(),
        ["+------+", "| s    |", "+------+", "| l\\nm |", "+------+"]
    );
    assert_eq!(split_cells("| l\\nm |"), ["l\nm"]);
}

/// `test_duckdb_result.py`'s `ESCAPED_HASH`: both writers hash the values, not their escapes,
/// and so does the fingerprint of the escaped table.
#[test]
fn a_fingerprint_of_escaped_cells_is_the_other_writers() {
    let rows = strings(&["a|b", "x\\y", "l\nm"]);
    let want = "fingerprint: rows=3\ncol 0: nonnull=3\n\
                hash: 812233241c542e0e059c3b7bf0b50df161f2d3eaf168022a7c382c2b7042a77d\n";
    assert_eq!(fingerprint_of(&rows), want);
    assert_eq!(
        fingerprint_of_rendered(&batches_to_str(&rows, RowOrder::Sort), &[false]),
        want
    );
}
