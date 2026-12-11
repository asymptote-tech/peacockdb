//! The order hazard over two four-row tables: which selections a device join's emission order
//! can move, read off DataFusion's plan and, for a sorted cut, off the rows either side of it.

use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int32Array, RecordBatch, StringArray};
use datafusion::execution::context::{SessionConfig, SessionContext};

use datafusion::physical_plan::ExecutionPlan;
use datafusion::physical_plan::limit::GlobalLimitExec;
use datafusion::physical_plan::projection::ProjectionExec;

use super::{answer_order_of, hazard_in, line_order_is_right, plan_ends_in_sort};
use crate::test_support::{AnswerOrder, RowOrder};

/// `a(k, v)` and `b(k, w)`, joined one to one on `k`. `w` ties on its first two rows, so
/// `ORDER BY w` cuts between two rows whose `v` differ after one row, and not after two.
fn tables() -> SessionContext {
    tables_of(["p", "q", "r", "s"], [10, 10, 20, 30])
}

fn tables_of(v: [&str; 4], w: [i32; 4]) -> SessionContext {
    let ctx = SessionContext::new_with_config(SessionConfig::new().with_target_partitions(1));
    let int = |values: [i32; 4]| Arc::new(Int32Array::from(values.to_vec())) as ArrayRef;
    let a = RecordBatch::try_from_iter([
        ("k", int([1, 2, 3, 4])),
        ("v", Arc::new(StringArray::from(v.to_vec())) as ArrayRef),
    ])
    .expect("two columns of one length");
    let b = RecordBatch::try_from_iter([("k", int([1, 2, 3, 4])), ("w", int(w))])
        .expect("two columns of one length");
    ctx.register_batch("a", a).expect("register a");
    ctx.register_batch("b", b).expect("register b");
    ctx
}

async fn hazard(sql: &str) -> Option<String> {
    hazard_in(&tables(), sql).await
}

#[tokio::test]
async fn a_limit_with_no_sort_over_a_hash_join_is_a_hazard() {
    let why = hazard("SELECT a.v FROM a JOIN b ON a.k = b.k LIMIT 2").await;
    assert!(why.is_some_and(|why| why.contains("no sort")));
}

#[tokio::test]
async fn a_limit_over_an_aggregate_over_a_join_is_a_hazard() {
    let sql = "SELECT b.w, count(*) FROM a JOIN b ON a.k = b.k GROUP BY b.w LIMIT 1";
    assert!(hazard(sql).await.is_some());
}

/// A cross join keeps its inputs' order, so one fed by a hash join is as unordered as it is.
#[tokio::test]
async fn a_cross_join_carries_a_hash_joins_order_up_to_the_limit() {
    let sql = "SELECT x.v FROM (SELECT a.v FROM a JOIN b ON a.k = b.k) x CROSS JOIN b LIMIT 2";
    assert!(hazard(sql).await.is_some());
}

/// `tpch/nested-limits`' shape: both engines emit a cross join build-row-major, so the rows a
/// limit keeps are fixed.
#[tokio::test]
async fn a_limit_over_a_cross_join_of_scans_is_not_a_hazard() {
    assert_eq!(hazard("SELECT a.v FROM a CROSS JOIN b LIMIT 2").await, None);
}

#[tokio::test]
async fn a_limit_over_no_join_is_not_this_hazard() {
    assert_eq!(hazard("SELECT v FROM a LIMIT 2").await, None);
}

#[tokio::test]
async fn a_sorted_cut_between_tied_rows_that_differ_is_a_hazard() {
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 1";
    let why = hazard(sql).await;
    assert!(why.is_some_and(|why| why.contains("tie")));
}

#[tokio::test]
async fn a_sorted_cut_between_rows_that_do_not_tie_is_not_a_hazard() {
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 2";
    assert_eq!(hazard(sql).await, None);
}

/// Tied rows that are the same row: whichever the cut keeps, the answer is the same.
#[tokio::test]
async fn a_sorted_cut_between_identical_rows_is_not_a_hazard() {
    let sql = "SELECT b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 1";
    assert_eq!(hazard(sql).await, None);
}

/// The offset is a cut too: `OFFSET 1` skips one of two tied rows.
#[tokio::test]
async fn an_offset_between_tied_rows_that_differ_is_a_hazard() {
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 2 OFFSET 1";
    assert!(hazard(sql).await.is_some());
}

#[tokio::test]
async fn a_sorted_cut_over_no_join_is_not_this_hazard() {
    assert_eq!(hazard("SELECT k, w FROM b ORDER BY w LIMIT 1").await, None);
}

/// tpcds q16's shape: a keyless aggregate answers one row whatever order its input arrives
/// in, so the limit above it has nothing to choose between.
#[tokio::test]
async fn a_limit_over_a_global_aggregate_over_a_join_is_not_a_hazard() {
    let sql = "SELECT count(*) FROM a JOIN b ON a.k = b.k LIMIT 1";
    assert_eq!(hazard(sql).await, None);
}

/// Three rows tie at the cut and two are the same. DataFusion's top-k orders this input `p, q, q`,
/// so the rows either side of the cut are the two `(q, 10)`, and the `(p, 10)` a device may drop
/// is further up the tie.
#[tokio::test]
async fn a_sorted_cut_inside_a_tie_of_three_rows_is_a_hazard() {
    let ctx = tables_of(["q", "p", "q", "s"], [10, 10, 10, 30]);
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 2";
    let why = hazard_in(&ctx, sql).await;
    assert!(why.is_some_and(|why| why.contains("tie")));
}

/// Four rows tie, and the top three DataFusion keeps are the same: the row that differs is
/// found only by reading past the first row after the cut.
#[tokio::test]
async fn a_tie_that_runs_past_the_row_after_the_cut_is_read_to_its_end() {
    let ctx = tables_of(["q", "q", "q", "p"], [10, 10, 10, 10]);
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 2";
    assert!(hazard_in(&ctx, sql).await.is_some());
}

#[tokio::test]
async fn a_sorted_cut_inside_a_tie_of_identical_rows_is_not_a_hazard() {
    let ctx = tables_of(["q", "q", "q", "s"], [10, 10, 10, 30]);
    let sql = "SELECT a.v, b.w FROM a JOIN b ON a.k = b.k ORDER BY b.w LIMIT 2";
    assert_eq!(hazard_in(&ctx, sql).await, None);
}

/// An offset with no limit leaves the sort without a fetch, and a projection sits between the
/// sort and the `GlobalLimitExec` that skips: the cut is the offset's alone.
#[tokio::test]
async fn an_offset_through_a_projection_inside_a_tie_is_a_hazard() {
    let ctx = tables_of(["p", "q", "q", "s"], [10, 10, 10, 30]);
    let sql = "SELECT a.v FROM a JOIN b ON a.k = b.k ORDER BY b.w OFFSET 2";
    let why = hazard_in(&ctx, sql).await;
    assert!(why.is_some_and(|why| why.contains("tie")));
}

async fn physical(sql: &str) -> Arc<dyn ExecutionPlan> {
    tables()
        .sql(sql)
        .await
        .expect("plans")
        .create_physical_plan()
        .await
        .expect("a physical plan")
}

/// Whether the plan ends in a sort, read through a limit and a projection: an `ORDER BY`, the
/// same under a `LIMIT` (folded into the sort's fetch), a projection over a sorted, limited
/// subquery, and a `GROUP BY` with no sort at all.
#[tokio::test]
async fn plan_ends_in_sort_reads_through_limit_and_projection() {
    for sql in [
        "SELECT k, w FROM b ORDER BY w",
        "SELECT k, w FROM b ORDER BY w LIMIT 2",
        "SELECT k + 1 AS j FROM (SELECT k, w FROM b ORDER BY w LIMIT 2) s",
    ] {
        assert!(plan_ends_in_sort(&physical(sql).await), "{sql}");
    }
    assert!(!plan_ends_in_sort(
        &physical("SELECT w, count(*) FROM b GROUP BY w").await
    ));
}

/// An offset keeps a `GlobalLimitExec` above the sort, which a bare `LIMIT` folds into the
/// sort's fetch: the limit arm is read only here. The root is asserted, so a planner that
/// folds the offset too cannot leave this case passing through the sort arm alone.
#[tokio::test]
async fn plan_ends_in_sort_reads_through_a_limit_that_keeps_an_offset() {
    let limited = physical("SELECT k, w FROM b ORDER BY w LIMIT 1 OFFSET 1").await;
    assert!(
        limited.as_any().is::<GlobalLimitExec>(),
        "{}",
        limited.name()
    );
    assert!(plan_ends_in_sort(&limited));

    let sql = "SELECT k + 1 AS j FROM (SELECT k, w FROM b ORDER BY w LIMIT 2 OFFSET 1) s";
    let projected = physical(sql).await;
    assert!(
        projected.as_any().is::<ProjectionExec>(),
        "{}",
        projected.name()
    );
    let below = projected.children()[0];
    assert!(below.as_any().is::<GlobalLimitExec>(), "{}", below.name());
    assert!(plan_ends_in_sort(&projected));
}

/// The guard's decision in both failing directions: `sort` over a plan that ends in a sort,
/// and `no_sort` over one that does not.
#[test]
fn a_line_declaring_sort_over_a_sorted_plan_fails() {
    let said = line_order_is_right(RowOrder::Sort, true).expect_err("sort over a sorted plan");
    assert!(said.contains("say no_sort"), "{said}");
    assert!(line_order_is_right(RowOrder::NoSort, false).is_err());
    assert_eq!(line_order_is_right(RowOrder::NoSort, true), Ok(()));
    assert_eq!(line_order_is_right(RowOrder::Sort, false), Ok(()));
}

/// The answer order of `sql` over the two tables, as the answer rule reads it.
async fn answer_order(sql: &str) -> AnswerOrder {
    let plan = tables()
        .sql(sql)
        .await
        .expect("the query plans")
        .create_physical_plan()
        .await
        .expect("a physical plan");
    answer_order_of(&plan)
}

fn keyed(keys: &[usize], skip: usize, fetch: Option<usize>) -> AnswerOrder {
    AnswerOrder::Keyed {
        keys: keys.to_vec(),
        skip,
        fetch,
    }
}

/// The sort's keys found as output columns by position, through the projection above it.
#[tokio::test]
async fn a_sorts_keys_are_the_output_columns_they_project_to() {
    let join = "FROM a JOIN b ON a.k = b.k";
    for (sql, expected) in [
        (
            format!("SELECT v, w {join} ORDER BY w"),
            keyed(&[1], 0, None),
        ),
        (
            format!("SELECT w, v {join} ORDER BY w DESC, v"),
            keyed(&[0, 1], 0, None),
        ),
        (
            format!("SELECT v, w {join} ORDER BY w LIMIT 2"),
            keyed(&[1], 0, Some(2)),
        ),
        (
            format!("SELECT v, w {join} ORDER BY w LIMIT 2 OFFSET 1"),
            keyed(&[1], 1, Some(2)),
        ),
    ] {
        assert_eq!(answer_order(&sql).await, expected, "{sql}");
    }
}

/// `ORDER BY w` with `w` left out of the output cannot tell a tie from an order: row for row.
#[tokio::test]
async fn a_sort_key_outside_the_output_is_a_sequence() {
    let sql = "SELECT v FROM a JOIN b ON a.k = b.k ORDER BY w";
    assert_eq!(answer_order(sql).await, AnswerOrder::Sequence);
}

/// No sort: a multiset, or a count where a limit cuts it, whatever is below the limit.
#[tokio::test]
async fn a_limit_with_no_sort_below_is_held_by_its_count() {
    for (sql, expected) in [
        ("SELECT v FROM a", AnswerOrder::Unordered),
        (
            "SELECT v FROM a LIMIT 2",
            AnswerOrder::UnorderedLimit { skip: 0, fetch: 2 },
        ),
        (
            "SELECT count(*) FROM a JOIN b ON a.k = b.k LIMIT 100",
            AnswerOrder::UnorderedLimit {
                skip: 0,
                fetch: 100,
            },
        ),
        (
            "SELECT v FROM a LIMIT 2 OFFSET 1",
            AnswerOrder::UnorderedLimit { skip: 1, fetch: 2 },
        ),
    ] {
        assert_eq!(answer_order(sql).await, expected, "{sql}");
    }
}
