//! A missing NULL count is unknown (#323): over a file whose chunks carry statistics and no
//! NULL count, the `NOT IN` rewrite, the row-group pruning and the file statistics read a NULL
//! as possible.
//!
//! parquet 54.2.1 reads such a count as zero, which made a `NOT IN` an anti join, pruned
//! exactly the row groups `c IS NULL` wants, and folded `count(c)` into the row count. The
//! engine runs at one and four lanes, with the small-table rule off so the file's four row
//! groups spread over four lanes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{Array, Int64Array, RecordBatch};
use datafusion::common::stats::Precision;
use datafusion::datasource::file_format::FileFormat;
use datafusion::datasource::file_format::parquet::ParquetFormat;
use datafusion::execution::context::SessionContext;
use datafusion::execution::object_store::ObjectStoreUrl;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::arrow::arrow_reader::statistics::StatisticsConverter;
use datafusion::parquet::file::reader::{FileReader, SerializedFileReader};

use crate::executor::{CpuBackend, run};
use crate::planner;
use crate::test_support::{
    MISSING_NULL_COUNT_TABLE, footer_chunk_statistics, mode_named, write_missing_null_count_file,
};

fn crafted(case: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "peacockdb-missing-null-count-{case}-{}",
        std::process::id()
    ));
    write_missing_null_count_file(&dir)
}

/// The batches the engine answers for `sql` over `dir`'s tables, at the mode named `ident`.
async fn engine_batches(dir: &Path, sql: &str, ident: &str) -> Vec<RecordBatch> {
    let mode = mode_named(ident);
    let ctx = crate::register_tables_for(crate::build_session_state(mode.target_partitions), dir)
        .await
        .expect("register the file");
    let physical = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .create_physical_plan()
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let (tree, _memory) = planner::plan(&physical, mode.knobs_for("pbench"))
        .unwrap_or_else(|e| panic!("{sql} at {ident}: {e}"));
    let report = run::<CpuBackend>(tree.as_ref(), &ctx.task_ctx(), None)
        .unwrap_or_else(|e| panic!("{sql} at {ident}: {e}"));
    report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect()
}

async fn engine_rows(dir: &Path, sql: &str, ident: &str) -> usize {
    let batches = engine_batches(dir, sql, ident).await;
    batches.iter().map(RecordBatch::num_rows).sum()
}

/// The one `Int64` a single-row answer holds.
fn single_count(batches: &[RecordBatch]) -> i64 {
    let rows: Vec<i64> = batches
        .iter()
        .flat_map(|batch| {
            let column = batch.column(0).as_any().downcast_ref::<Int64Array>();
            column.expect("an Int64 count").values().to_vec()
        })
        .collect();
    assert_eq!(rows.len(), 1, "one row");
    rows[0]
}

/// `k`'s NULLs, counted off the data with every row group read.
fn nulls_in_k(path: &Path) -> usize {
    let file = std::fs::File::open(path).expect("the file");
    ParquetRecordBatchReaderBuilder::try_new(file)
        .expect("a reader")
        .build()
        .expect("a reader")
        .map(|batch| {
            let batch: RecordBatch = batch.expect("a batch");
            batch.column_by_name("k").expect("k").null_count()
        })
        .sum()
}

const ONE_AND_FOUR_LANES: [&str; 2] = ["tp1_single", "tp4_single"];

#[test]
fn the_crafted_footer_has_statistics_and_no_null_count() {
    let path = crafted("footer");
    let groups = footer_chunk_statistics(&path);
    assert_eq!(groups.len(), 4, "four row groups");
    for (at, chunks) in groups.iter().enumerate() {
        assert_eq!(chunks, &vec![(true, false); 3], "row group {at}");
    }
    assert!(nulls_in_k(&path) > 0, "k holds NULLs");
}

/// Upstream check: red means parquet's own statistics no longer report the zero, and
/// `nulls_possible` may trust them. The other two readers stay until their own checks go red:
/// `datafusion_45_file_statistics_read_a_missing_null_count_as_zero` for `NullCountParquet`,
/// `parquet_54_statistics_converter_reads_a_missing_null_count_as_zero` for the pruning's counts.
#[test]
fn parquet_54_reads_a_missing_null_count_as_zero() {
    let path = crafted("upstream");
    let reader =
        SerializedFileReader::new(std::fs::File::open(&path).expect("the file")).expect("a reader");
    let k = reader.metadata().row_group(1).column(2);
    assert_eq!(k.column_descr().name(), "k");
    assert_eq!(k.statistics().and_then(|s| s.null_count_opt()), Some(0));
}

/// Every `g` holds a NULL `k`, so each row's `NOT IN` is false or NULL: SQL answers none.
#[tokio::test]
async fn a_not_in_over_a_null_its_count_does_not_record_answers_no_rows() {
    let path = crafted("not-in");
    let dir = path.parent().expect("the file's directory");
    let sql = format!(
        "SELECT id FROM {MISSING_NULL_COUNT_TABLE} a WHERE id NOT IN \
         (SELECT k FROM {MISSING_NULL_COUNT_TABLE} b WHERE b.g = a.g)"
    );
    for ident in ONE_AND_FOUR_LANES {
        assert_eq!(engine_rows(dir, &sql, ident).await, 0, "at {ident}");
    }
}

#[tokio::test]
async fn is_null_answers_every_null_row_its_count_does_not_record() {
    let path = crafted("is-null");
    let dir = path.parent().expect("the file's directory");
    let sql = format!("SELECT id FROM {MISSING_NULL_COUNT_TABLE} WHERE k IS NULL");
    let nulls = nulls_in_k(&path);
    for ident in ONE_AND_FOUR_LANES {
        assert_eq!(engine_rows(dir, &sql, ident).await, nulls, "at {ident}");
    }
}

/// `count(k)` must not fold into `num_rows - null_count` with an unrecorded count read as zero.
/// The fold is DataFusion's, so its own answer is checked at both lane counts; the engine's
/// only at one, since an unfolded global aggregate over a split scan is refused at four (#267).
#[tokio::test]
async fn count_of_a_column_whose_null_count_is_not_recorded_skips_its_nulls() {
    let path = crafted("count");
    let dir = path.parent().expect("the file's directory");
    let sql = format!("SELECT count(k) FROM {MISSING_NULL_COUNT_TABLE}");
    let expected = 400 - nulls_in_k(&path) as i64;
    assert_eq!(expected, 371);
    for ident in ONE_AND_FOUR_LANES {
        let ctx = crate::register_tables_for(
            crate::build_session_state(mode_named(ident).target_partitions),
            dir,
        )
        .await
        .expect("register the file");
        let oracle = ctx
            .sql(&sql)
            .await
            .expect("plan")
            .collect()
            .await
            .expect("run");
        assert_eq!(single_count(&oracle), expected, "DataFusion at {ident}");
    }
    let engine = engine_batches(dir, &sql, "tp1_single").await;
    assert_eq!(single_count(&engine), expected, "engine at tp1_single");
}

// #267 — the unfolded `count(k)` is a Single aggregate over the file's one partition, and the tp4
// knobs split the scan into four lanes: it finalizes on each with no merge below it, and
// validation refuses the plan. Fixed, the engine's tp4 answer joins the test above.
#[tokio::test]
async fn bug_an_unfolded_count_over_a_scan_split_into_lanes_is_refused_at_tp4() {
    let path = crafted("count-tp4");
    let dir = path.parent().expect("the file's directory");
    let sql = format!("SELECT count(k) FROM {MISSING_NULL_COUNT_TABLE}");
    let mode = mode_named("tp4_single");
    let ctx = crate::register_tables_for(crate::build_session_state(mode.target_partitions), dir)
        .await
        .expect("register the file");
    let physical = ctx
        .sql(&sql)
        .await
        .expect("the query plans")
        .create_physical_plan()
        .await
        .expect("physical plan");
    let why = match planner::plan(&physical, mode.knobs_for("pbench")) {
        Ok(_) => {
            panic!("tp4_single planned: #267 may be fixed, so check the engine's answer there")
        }
        Err(why) => why.to_string(),
    };
    assert!(
        why.contains("a finalizing merge over several lanes needs its input hashed"),
        "tp4_single: {why}"
    );
}

/// Upstream check: red means DataFusion's file statistics no longer report the exact zero.
/// `NullCountParquet` goes only once they report such a count as absent, since DataFusion 45
/// sums the converter's counts skipping nulls and would read an all-null answer as every row
/// NULL; `count_of_a_column_whose_null_count_is_not_recorded_skips_its_nulls` decides.
#[tokio::test]
async fn datafusion_45_file_statistics_read_a_missing_null_count_as_zero() {
    let path = crafted("file-statistics");
    let state = SessionContext::new().state();
    let store = state
        .runtime_env()
        .object_store(ObjectStoreUrl::local_filesystem())
        .expect("the local store");
    let location = object_store::path::Path::from_filesystem_path(&path).expect("a store path");
    let object = store.head(&location).await.expect("the file's metadata");
    let format = ParquetFormat::default();
    let schema = format
        .infer_schema(&state, &store, std::slice::from_ref(&object))
        .await
        .expect("the schema");
    let statistics = format
        .infer_stats(&state, &store, Arc::clone(&schema), &object)
        .await
        .expect("the statistics");
    let k = schema.index_of("k").expect("k");
    assert_eq!(
        statistics.column_statistics[k].null_count,
        Precision::Exact(0)
    );
}

/// Upstream check: red means the `StatisticsConverter` DataFusion's row-group pruning builds no
/// longer reads a missing NULL count as zero, and the pruning's own counts (`rowgroup_prune.rs`)
/// can go.
#[test]
fn parquet_54_statistics_converter_reads_a_missing_null_count_as_zero() {
    let path = crafted("converter");
    let file = std::fs::File::open(&path).expect("the file");
    let builder = ParquetRecordBatchReaderBuilder::try_new(file).expect("a reader");
    let converter = StatisticsConverter::try_new("k", builder.schema(), builder.parquet_schema())
        .expect("a converter for k");
    let counts = converter
        .row_group_null_counts(builder.metadata().row_groups().iter())
        .expect("the counts");
    assert!(
        counts.is_valid(1) && counts.value(1) == 0,
        "group 1, which holds NULLs: {counts:?}"
    );
}
