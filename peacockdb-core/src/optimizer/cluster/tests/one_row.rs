//! What yields at most one row, and the edges a one-row relation gets (`test_multijoin.py`).

use super::{aggregate, coalesce, computing, counted, cross, emit, final_batches, inner, kept};
use super::{merge, one_row, only, scan, scan_on};
use crate::optimizer::tests::toy::{binary, col, empty, int};
use crate::plan::{BinaryOp, ColumnOrder, GpuLimit, GpuNode, GpuSort, RowInterval};

#[test]
fn a_final_aggregate_without_group_by_is_one_row() {
    assert!(one_row(counted("t").as_ref()));
    // tpcds q23 at tp1 runs the final aggregate itself, on one lane.
    assert!(one_row(
        aggregate(coalesce(scan("t", &["a"])), true).as_ref()
    ));
}

#[test]
fn a_partial_aggregate_is_not_one_row() {
    // A partial aggregate emits a row per input batch: tpch q22 at tp1, q23 at tp4 on four lanes.
    let four = || aggregate(coalesce(scan_on("t", &["a"], 4, false)), false);
    assert!(!one_row(four().as_ref()));
    assert!(!one_row(aggregate(scan("t", &["a"]), false).as_ref()));
    // Only the missing finalize rules this one out: one lane, one batch.
    assert!(!one_row(
        aggregate(coalesce(scan("t", &["a"])), false).as_ref()
    ));
    assert!(!one_row(merge(four()).as_ref()));
}

fn limited(fetch: u64) -> Box<dyn GpuNode> {
    let interval = RowInterval {
        skip: 0,
        fetch: Some(fetch),
    };
    Box::new(GpuLimit::new(coalesce(scan("t", &["a"])), interval))
}

#[test]
fn fetch_and_empty_are_at_most_one_row() {
    assert!(one_row(limited(1).as_ref()) && one_row(limited(0).as_ref()));
    assert!(!one_row(limited(2).as_ref()));
    let fields = crate::optimizer::tests::toy::fields_of(scan("t", &["a"]).as_ref());
    assert!(one_row(empty(fields).as_ref()));
}

fn sorted(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    let key = ColumnOrder {
        column: 0,
        ascending: true,
        nulls_first: true,
    };
    Box::new(GpuSort::new(input, vec![key], Some(1)))
}

#[test]
fn a_fetch_per_lane_or_per_batch_is_not_one_row() {
    assert!(!one_row(
        sorted(coalesce(scan_on("t", &["a"], 4, false))).as_ref()
    ));
    assert!(!one_row(sorted(scan("t", &["a"])).as_ref()));
    assert!(one_row(sorted(coalesce(scan("t", &["a"]))).as_ref()));
    assert!(!one_row(
        final_batches(scan_on("t", &["a"], 4, false), &[]).as_ref()
    ));
    assert!(!one_row(aggregate(scan("t", &["a"]), true).as_ref()));
}

#[test]
fn what_passes_one_row_on_is_one_row() {
    let over = |n: &str| binary(col(0, n), BinaryOp::Gt, int(1));
    assert!(one_row(kept(counted("t"), over("n")).as_ref()));
    let plus = |input| {
        computing(
            input,
            vec![(binary(col(0, "n"), BinaryOp::Plus, int(1)), "n")],
        )
    };
    assert!(one_row(plus(counted("t")).as_ref()));
    assert!(one_row(coalesce(counted("t")).as_ref()));
    assert!(one_row(merge(counted("t")).as_ref()));
    // tpch q15 at tp4 hashes the one row onto four lanes.
    assert!(one_row(emit(counted("t"), &[0]).as_ref()));
    assert!(!one_row(
        kept(coalesce(scan("t", &["a"])), over("a")).as_ref()
    ));
    let a_plus = |input| {
        computing(
            input,
            vec![(binary(col(0, "a"), BinaryOp::Plus, int(1)), "a")],
        )
    };
    assert!(!one_row(a_plus(coalesce(scan("t", &["a"]))).as_ref()));
    assert!(one_row(cross(counted("t"), counted("u"), None).as_ref()));
    assert!(!one_row(
        cross(counted("t"), scan("t2", &["a"]), None).as_ref()
    ));
}

#[test]
fn scans_joins_and_grouped_aggregates_are_not_one_row() {
    assert!(!one_row(scan("t", &["a"]).as_ref()));
    let joined = inner((0, 0), coalesce(scan("t1", &["a"])), scan("t2", &["b"]));
    assert!(!one_row(joined.as_ref()));
    assert!(!one_row(final_batches(scan("t", &["a"]), &[0]).as_ref()));
}

/// The prototype's `Edge.one_row`: an edge with no key and no residual is a one-row relation's,
/// and every other edge has one or the other.
#[test]
fn an_edge_without_keys_or_residual_is_one_row() {
    let tree = inner(
        (0, 1),
        scan("t1", &["a"]),
        cross(counted("t"), scan("t2", &["b"]), None),
    );
    let cluster = only(tree.as_ref());
    for edge in &cluster.edges {
        let bare = edge.keys.is_empty() && edge.residual.is_none();
        let crossed = (edge.left | edge.right) & cluster.one_row_relations != 0;
        assert_eq!(bare, crossed, "{edge:?}");
    }
    assert_eq!(
        cluster.edges.iter().filter(|e| e.keys.is_empty()).count(),
        2
    );
}
