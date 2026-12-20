//! Each query of the tier run with the filter in flight, held to its own run without an observer.

use std::sync::Arc;

use datafusion::arrow::array::RecordBatch;
use datafusion::execution::TaskContext;

use super::{columns_of, sorted_rows};
use crate::executor::{CpuBackend, CpuBatch, RunReport};
use crate::plan::GpuNode;
use crate::test_support::{batches_to_sorted_str, mode_named, plan_at};
use crate::tests::filters::observed;

fn answer(batches: &[CpuBatch]) -> Vec<RecordBatch> {
    batches.iter().map(|b| b.record_batch().clone()).collect()
}

/// `tree` run with the filter in flight answers `unobserved`'s rows under its columns, row order
/// aside.
pub(crate) fn answer_as_unobserved(
    tree: &dyn GpuNode,
    task: &Arc<TaskContext>,
    unobserved: &RunReport,
    what: &str,
) {
    let what = format!("{what} with filters");
    let observed = observed::<CpuBackend>(tree, task, &what);
    let (got, want) = (answer(&observed.batches), answer(&unobserved.batches));
    assert_eq!(columns_of(&got), columns_of(&want), "{what}: the columns");
    let rows = |batches: &[RecordBatch], run: &str| {
        sorted_rows(batches).unwrap_or_else(|| panic!("{what}: {run} gives no rows to compare"))
    };
    if rows(&got, "this run") != rows(&want, "the run with no observer") {
        panic!(
            "{what}: the answer is not the run's with no observer\nwith:\n{}\nwithout:\n{}",
            batches_to_sorted_str(&got),
            batches_to_sorted_str(&want)
        );
    }
}

/// The tier holds a query that prunes, so its equal answers are not all of runs that read every
/// row group.
#[tokio::test]
async fn q33_prunes_in_flight() {
    let (ctx, tree) = plan_at("tpcds", "1", "q33", mode_named("tp1_single")).await;
    let report = observed::<CpuBackend>(tree.as_ref(), &ctx.task_ctx(), "q33 with filters");
    assert!(report.observed.prunes > 0, "{:?}", report.observed);
}
