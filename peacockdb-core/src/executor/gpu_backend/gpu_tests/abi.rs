//! Driving the C ABI from Rust on a live GPU: a scan read one row-group subset at a
//! time, a row range on the export, slicing a resident handle, duplicating one, and the
//! summary of a key column.
//!
//! The C++ suite proves the same kernels against cuDF tables; what only this side can
//! prove is the boundary the driver will actually cross — the exported IPC decoded back
//! into rows, and `GpuBatch`'s release skipped exactly when an FFI call consumed the
//! handle.
use datafusion::arrow::array::{Array, Int64Array, RecordBatch};
use datafusion::arrow::ipc::reader::StreamReader;

use crate::executor::{Batch, GpuBatch, KEY_VALUES_LIMIT};
use crate::planner;
use crate::planner::{BatchSizing, PlanKnobs, SMALL_TABLE_BYTES};
use crate::wire::{AbiSymbol, Seq, attach_recipes, join_scratch_bytes};
use crate::{build_session_state, register_tables_for};
use peacockdb_ffi::raw::{
    PeacockExecutor, PeacockKeySummary, PeacockNodeStats, peacock_executor_begin_plan,
    peacock_executor_create, peacock_executor_destroy, peacock_executor_end_plan,
    peacock_executor_execute_scan_rowgroups, peacock_executor_slice_handle, peacock_key_summary,
    peacock_result_free, peacock_result_from_handle,
};

use crate::test_support::{GPU_BUDGET, testdata_minimal_dir};

/// customer projected to c_custkey: the one committed fixture with two row groups
/// (122880 + 27120), and a narrow column to read back.
const SQL: &str = "SELECT c_custkey FROM customer";
const TABLE_ROWS: usize = 150_000;

/// One lane and one batch, which is the shape these three symbols are exercised at: the
/// row groups, the range and the slice are all per-call values, so the plan around them
/// only has to hold a scan.
const KNOBS: PlanKnobs = PlanKnobs {
    target_partitions: 1,
    sizing: BatchSizing::OneBatchPerLane,
    budget: GPU_BUDGET as u64,
    small_table_bytes: SMALL_TABLE_BYTES,
};

/// An executor with the plan loaded, torn down in the order the header requires.
struct LoadedPlan {
    executor: *mut PeacockExecutor,
    /// The seq the loader's own recipe publishes, rather than a constant: which node the
    /// scan is in the recipe plan is the writer's business, and a wrong guess here would
    /// address some other node's kind and fail as if the ABI were broken.
    scan_seq: u64,
}

impl LoadedPlan {
    async fn new() -> Self {
        let ctx = register_tables_for(build_session_state(1), &testdata_minimal_dir())
            .await
            .unwrap();
        let plan = ctx
            .sql(SQL)
            .await
            .unwrap()
            .create_physical_plan()
            .await
            .unwrap();
        let (tree, _memory) = planner::plan(&plan, KNOBS).expect("this mode plans it");
        let recipes = attach_recipes(tree.as_ref(), join_scratch_bytes(&KNOBS))
            .expect("a planned tree has recipes");
        let scan_seq = recipes
            .get(0)
            .and_then(|recipe| {
                recipe
                    .calls
                    .iter()
                    .find(|call| call.symbol == AbiSymbol::ExecuteScanRowGroups)
                    .and_then(|call| call.target)
            })
            .map(|(seq, _)| seq as u64)
            .expect("the source's recipe loads a batch");
        let bytes = recipes.bytes();

        let mut executor: *mut PeacockExecutor = std::ptr::null_mut();
        assert_eq!(
            unsafe { peacock_executor_create(GPU_BUDGET as u64, &mut executor) },
            0
        );
        let mut nodes = 0u64;
        let rc = unsafe {
            peacock_executor_begin_plan(executor, bytes.as_ptr(), bytes.len() as u64, &mut nodes)
        };
        assert_eq!(rc, 0, "begin_plan failed");
        Self { executor, scan_seq }
    }

    /// One batch's worth of the scan: the row groups named, and nothing else.
    fn scan(&self, row_groups: &[u32]) -> (u64, PeacockNodeStats) {
        let mut handle = 0u64;
        let mut stats = PeacockNodeStats::default();
        let rc = unsafe {
            peacock_executor_execute_scan_rowgroups(
                self.executor,
                self.scan_seq,
                row_groups.as_ptr(),
                row_groups.len() as u64,
                &mut handle,
                &mut stats,
            )
        };
        assert_eq!(rc, 0, "execute_scan_rowgroups({row_groups:?}) failed");
        (handle, stats)
    }

    fn slice(&self, handle: u64, offset: u64, length: u64) -> u64 {
        let mut out = 0u64;
        let rc = unsafe {
            peacock_executor_slice_handle(self.executor, handle, offset, length, &mut out)
        };
        assert_eq!(rc, 0, "slice_handle failed");
        out
    }

    fn export(&self, handle: u64, offset: u64, length: u64) -> Result<Vec<RecordBatch>, i32> {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut len = 0u64;
        let rc = unsafe {
            peacock_result_from_handle(
                self.executor,
                handle,
                offset,
                length,
                std::ptr::null(),
                0,
                &mut ptr,
                &mut len,
            )
        };
        if rc != 0 {
            return Err(rc);
        }
        if len == 0 {
            return Ok(Vec::new());
        }
        let ipc = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
        let batches = StreamReader::try_new(std::io::Cursor::new(ipc), None)
            .and_then(|r| r.collect::<Result<Vec<_>, _>>())
            .unwrap();
        unsafe { peacock_result_free(ptr) };
        Ok(batches)
    }

    fn keys(&self, handle: u64, offset: u64, length: u64) -> Vec<i64> {
        self.export(handle, offset, length)
            .expect("export failed")
            .iter()
            .flat_map(|b| {
                let col = b.column(0).as_any().downcast_ref::<Int64Array>().unwrap();
                (0..col.len()).map(|i| col.value(i)).collect::<Vec<_>>()
            })
            .collect()
    }
}

impl Drop for LoadedPlan {
    fn drop(&mut self) {
        unsafe {
            peacock_executor_end_plan(self.executor);
            peacock_executor_destroy(self.executor);
        }
    }
}

#[tokio::test]
async fn scanning_one_row_group_at_a_time_reads_the_whole_table_between_them() {
    let plan = LoadedPlan::new().await;
    let (first, first_stats) = plan.scan(&[0]);
    let (second, second_stats) = plan.scan(&[1]);

    // The same seq twice: the scan arm holds nothing between calls, which is what lets
    // one plan node be a batch loader.
    assert_eq!(
        first_stats.rows + second_stats.rows,
        TABLE_ROWS as u64,
        "the two row groups did not add up to the table"
    );
    let mut keys = plan.keys(first, 0, u64::MAX);
    keys.extend(plan.keys(second, 0, u64::MAX));
    keys.sort_unstable();
    assert_eq!(keys.len(), TABLE_ROWS);
    // Strictly increasing over a unique key: the two reads overlap nowhere, so the
    // count above is coverage rather than one group read twice.
    assert!(
        keys.windows(2).all(|w| w[0] < w[1]),
        "a key came back from both reads"
    );
}

#[tokio::test]
async fn exported_ranges_are_the_rows_they_name() {
    let plan = LoadedPlan::new().await;
    let (handle, stats) = plan.scan(&[1]);
    let rows = stats.rows;

    let whole = plan.keys(handle, 0, u64::MAX);
    assert_eq!(whole.len() as u64, rows);

    let mut in_pieces = plan.keys(handle, 0, 100);
    assert_eq!(in_pieces.len(), 100);
    in_pieces.extend(plan.keys(handle, 100, u64::MAX));
    assert_eq!(in_pieces, whole, "the pieces are not the whole");

    // A fetch overrunning the batch it straddles clamps; past the end there is nothing
    // to ship, which is the case the driver hits on a satisfied limit.
    assert_eq!(
        plan.keys(handle, rows - 10, 1000),
        whole[whole.len() - 10..].to_vec()
    );
    assert!(plan.keys(handle, rows, 10).is_empty());
}

#[tokio::test]
async fn slicing_keeps_the_rows_named_and_consumes_the_handle() {
    let plan = LoadedPlan::new().await;
    let (handle, _) = plan.scan(&[1]);
    let whole = plan.keys(handle, 0, u64::MAX);

    let head = plan.slice(handle, 0, 100);
    assert_eq!(plan.keys(head, 0, u64::MAX), whole[..100].to_vec());
    assert!(
        plan.export(handle, 0, u64::MAX).is_err(),
        "the sliced handle survived the call that consumed it"
    );
}

#[tokio::test]
async fn a_dropped_batch_releases_its_handle_and_a_consumed_one_does_not() {
    let plan = LoadedPlan::new().await;

    let (dropped, stats) = plan.scan(&[1]);
    drop(GpuBatch::new(
        plan.executor,
        dropped,
        plan.scan_seq as Seq,
        stats.rows as usize,
        0,
    ));
    assert!(
        plan.export(dropped, 0, u64::MAX).is_err(),
        "the handle outlived the batch that owned it"
    );

    let (kept, stats) = plan.scan(&[1]);
    let (executor, handle) =
        GpuBatch::new(plan.executor, kept, plan.scan_seq as Seq, stats.rows as usize, 0).consume();
    assert_eq!(handle, kept);
    assert_eq!(executor, plan.executor);
    assert!(
        plan.export(kept, 0, u64::MAX).is_ok(),
        "consume released a handle it was handing to an FFI call"
    );
}

#[tokio::test]
async fn a_duplicate_reads_the_same_rows_after_the_original_is_released() {
    let plan = LoadedPlan::new().await;
    let (handle, stats) = plan.scan(&[1]);
    let whole = plan.keys(handle, 0, u64::MAX);
    let original = GpuBatch::new(
        plan.executor,
        handle,
        plan.scan_seq as Seq,
        stats.rows as usize,
        8 * stats.rows as usize,
    );

    let share = original.share().expect("a resident handle duplicates");
    assert_ne!(share.handle(), handle);
    // A share is the same node's output: an export of it is charged where the original's is.
    assert_eq!(share.producer(), original.producer());
    assert_eq!(share.num_rows(), original.num_rows());
    assert_eq!(share.byte_size(), original.byte_size());

    drop(original);
    assert!(
        plan.export(handle, 0, u64::MAX).is_err(),
        "dropping the original left its handle resident"
    );
    assert_eq!(plan.keys(share.handle(), 0, u64::MAX), whole);
}

/// What `peacock_key_summary` answers for column `column` of `handle`, and the values it
/// wrote, read as `Int64`s in the order written.
fn key_summary(
    plan: &LoadedPlan,
    handle: u64,
    column: u64,
) -> Result<(PeacockKeySummary, Vec<i64>), i32> {
    let mut answer = PeacockKeySummary::default();
    let mut words = vec![0u64; 2 * KEY_VALUES_LIMIT];
    let rc = unsafe {
        peacock_key_summary(
            plan.executor,
            handle,
            column,
            KEY_VALUES_LIMIT as u64,
            words.as_mut_ptr(),
            &mut answer,
        )
    };
    if rc != 0 {
        return Err(rc);
    }
    let values = words[..answer.values_written as usize]
        .iter()
        .map(|word| *word as i64)
        .collect();
    Ok((answer, values))
}

#[tokio::test]
async fn a_key_summary_reads_the_range_or_the_values_and_leaves_the_handle_resident() {
    let plan = LoadedPlan::new().await;
    let (handle, stats) = plan.scan(&[1]);
    let whole = plan.keys(handle, 0, u64::MAX);

    let (answer, values) = key_summary(&plan, handle, 0).expect("c_custkey is an Int64");
    assert_eq!(answer.rows, stats.rows);
    assert_eq!(answer.null_count, 0);
    assert_eq!(answer.distinct_count, stats.rows, "c_custkey is unique");
    assert_eq!((answer.has_range, answer.value_bytes), (1, 8));
    let (least, greatest) = (whole.iter().min(), whole.iter().max());
    assert_eq!(Some(&(answer.min[0] as i64)), least);
    assert_eq!(Some(&(answer.max[0] as i64)), greatest);
    assert!(values.is_empty(), "past the cap the range alone");
    assert_eq!(
        plan.keys(handle, 0, u64::MAX),
        whole,
        "the call keeps the handle"
    );

    let head = plan.slice(handle, 0, 10);
    let (answer, mut values) = key_summary(&plan, head, 0).expect("a slice reads");
    values.sort_unstable();
    let mut expected = whole[..10].to_vec();
    expected.sort_unstable();
    assert_eq!(answer.values_written, 10);
    assert_eq!(values, expected);
    assert_eq!(answer.min[0] as i64, expected[0]);
    assert_eq!(answer.max[0] as i64, expected[9]);

    assert!(
        key_summary(&plan, head, 1).is_err(),
        "the plan projects one column"
    );
    assert!(
        key_summary(&plan, head, 0).is_ok(),
        "a refused call leaves the session standing"
    );
}
