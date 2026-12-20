//! Pruned equals unpruned: a matrix of joins over files ordered by their key. Each query is
//! planned at `tp1-single` and `tp4-single` and run on the CPU with the filter in flight and
//! without it. The two answers are equal, and each case prunes or not as it expects.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::prelude::{ParquetReadOptions, SessionContext};

use crate::executor::{CpuBackend, KeyReader, PlanIndex, RunObserver, RunReport, run_observed};
use crate::optimizer::{InFlight, LoaderOrdinals};
use crate::plan::{GpuNode, NodeRef, as_node_ref};
use crate::planner;
use crate::stats::FooterCache;
use crate::test_support::{Mode, batches_to_sorted_str, mode_named};
use crate::tests::parquet::scratch;

/// Rows per row group of every file but `dim`'s and `dim_nulls`'.
const GROUP_ROWS: usize = 50;

/// `k` and `v` in row groups of `group_rows`, in the order of `k`; a `None` is a NULL key.
fn write(dir: &Path, table: &str, keys: &[Option<i64>], values: Vec<i64>, group_rows: usize) {
    let schema = Arc::new(ArrowSchema::new(vec![
        Field::new("k", DataType::Int64, true),
        Field::new("v", DataType::Int64, true),
    ]));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(Int64Array::from(keys.to_vec())),
        Arc::new(Int64Array::from(values)),
    ];
    let batch = RecordBatch::try_new(schema.clone(), columns).expect("a batch");
    let file = std::fs::File::create(dir.join(format!("{table}.parquet"))).expect("a file");
    let properties = WriterProperties::builder()
        .set_max_row_group_size(group_rows)
        .build();
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).expect("a writer");
    writer.write(&batch).expect("the rows");
    writer.close().expect("the footer");
}

/// The tables every case reads:
/// - `fact`, keys 0 to 399 in 8 row groups, every 25th key NULL, its `v` the keys in another order;
/// - `mid`, keys 0 to 199 in 4 row groups;
/// - `big`, the even keys 0 to 1598 in 16 row groups, larger than `fact`, its `v` 0 to 799;
/// - `dim`, keys 100 to 139 in 8 row groups, its `v` 0 to 39;
/// - `dim_nulls`, `dim` with every fourth key NULL.
///
/// A lower join on `fact.v` gives the candidate key, `fact.k`, from one side alone. So a lift
/// into the wrong side prunes on another column and changes the answer.
async fn session(dir: &Path, mode: &Mode) -> SessionContext {
    let fact: Vec<Option<i64>> = (0..400).map(|k| (k % 25 != 24).then_some(k)).collect();
    let scrambled = (0..400).map(|row| row * 7 % 400).collect();
    write(dir, "fact", &fact, scrambled, GROUP_ROWS);
    let mid: Vec<Option<i64>> = (0..200).map(Some).collect();
    write(dir, "mid", &mid, (0..200).collect(), GROUP_ROWS);
    let big: Vec<Option<i64>> = (0..800).map(|row| Some(2 * row)).collect();
    write(dir, "big", &big, (0..800).collect(), GROUP_ROWS);
    let dim: Vec<Option<i64>> = (100..140).map(Some).collect();
    write(dir, "dim", &dim, (0..40).collect(), 5);
    let nulls: Vec<Option<i64>> = (100..140).map(|k| (k % 4 != 3).then_some(k)).collect();
    write(dir, "dim_nulls", &nulls, (0..40).collect(), 5);
    let state = crate::build_session_state(mode.target_partitions).state();
    let ctx = SessionContext::new_with_state(state);
    for table in ["fact", "mid", "big", "dim", "dim_nulls"] {
        let path = dir.join(format!("{table}.parquet"));
        ctx.register_parquet(
            table,
            path.to_str().expect("a UTF-8 path"),
            ParquetReadOptions::default(),
        )
        .await
        .expect("the table");
    }
    ctx
}

/// `tree` run on `B` with the filter in flight watching it, over a `FooterCache` of its own. The
/// observer's facts must agree with the run's counts, and the run must end holding no batch.
pub(crate) fn observed<B: KeyReader>(
    tree: &dyn GpuNode,
    ctx: &B::Context,
    what: &str,
) -> RunReport {
    let index = PlanIndex::build(tree).unwrap_or_else(|e| panic!("{what}: {e}"));
    let mut observer = InFlight::new(tree, &FooterCache::new(), LoaderOrdinals::written(&index))
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let watching = Some(&mut observer as &mut dyn RunObserver<B>);
    let report = run_observed::<B>(tree, ctx, None, None, watching)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    observer
        .agrees(&report.observed)
        .unwrap_or_else(|said| panic!("{what}: {said}"));
    assert_eq!(report.in_flight_bytes, 0, "{what} ended holding batches");
    assert_eq!(report.holds, report.releases, "{what}: holds and releases");
    report
}

/// What a case's observed run must count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prunes {
    Some,
    None,
}

/// One query of the matrix: its name, its SQL, the hash joins its plan holds in pre-order, and
/// what it prunes.
struct Case {
    name: &'static str,
    sql: &'static str,
    joins: &'static [JoinType],
    prunes: Prunes,
}

const CASES: &[Case] = &[
    Case {
        name: "inner",
        sql: "SELECT f.k, f.v FROM fact f JOIN dim d ON f.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "left",
        sql: "SELECT d.k, f.v FROM (SELECT * FROM dim WHERE v < 10) d LEFT JOIN fact f ON f.k = d.k",
        joins: &[JoinType::Left],
        prunes: Prunes::Some,
    },
    Case {
        name: "right",
        sql: "SELECT f.k, d.v FROM (SELECT * FROM dim WHERE v < 10) d RIGHT JOIN fact f ON f.k = d.k",
        joins: &[JoinType::Right],
        prunes: Prunes::None,
    },
    Case {
        name: "full",
        sql: "SELECT f.k, d.v FROM (SELECT * FROM dim WHERE v < 10) d FULL JOIN fact f ON f.k = d.k",
        joins: &[JoinType::Full],
        prunes: Prunes::None,
    },
    Case {
        name: "fact_in_dim",
        sql: "SELECT f.k FROM fact f WHERE f.k IN (SELECT k FROM dim WHERE v < 10)",
        joins: &[JoinType::RightSemi],
        prunes: Prunes::Some,
    },
    Case {
        name: "fact_not_exists",
        sql: "SELECT f.k FROM fact f WHERE NOT EXISTS (SELECT 1 FROM dim d WHERE d.k = f.k AND d.v < 10)",
        joins: &[JoinType::RightAnti],
        prunes: Prunes::None,
    },
    Case {
        name: "dim_exists",
        sql: "SELECT d.k FROM dim d WHERE d.v < 10 AND EXISTS (SELECT 1 FROM fact f WHERE f.k = d.k)",
        joins: &[JoinType::LeftSemi],
        prunes: Prunes::Some,
    },
    Case {
        name: "dim_not_exists",
        sql: "SELECT d.k FROM dim d WHERE d.v < 10 AND NOT EXISTS (SELECT 1 FROM fact f WHERE f.k = d.k)",
        joins: &[JoinType::LeftAnti],
        prunes: Prunes::Some,
    },
    Case {
        name: "mark",
        sql: "SELECT d.k FROM dim d WHERE d.v < 10 AND (EXISTS (SELECT 1 FROM fact f WHERE f.k = d.k) OR d.v = 3)",
        joins: &[JoinType::LeftMark],
        prunes: Prunes::Some,
    },
    Case {
        name: "null_equal",
        sql: "SELECT f.k FROM fact f JOIN (SELECT * FROM dim WHERE v < 10) d ON f.k IS NOT DISTINCT FROM d.k",
        joins: &[JoinType::Inner],
        prunes: Prunes::None,
    },
    // No `dim` row has `v` below 0: every row group goes.
    Case {
        name: "empty_build",
        sql: "SELECT f.k, f.v FROM fact f JOIN dim d ON f.k = d.k WHERE d.v < 0",
        joins: &[JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "build_nulls",
        sql: "SELECT f.k, f.v FROM fact f JOIN dim_nulls d ON f.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_inner",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f JOIN mid m ON f.k = m.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_fact",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f LEFT JOIN mid m ON f.k = m.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Right],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_mid",
        sql: "SELECT x.k FROM (SELECT f.k FROM mid m LEFT JOIN fact f ON f.k = m.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Left],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_right",
        sql: "SELECT x.k FROM (SELECT f.k FROM mid m RIGHT JOIN fact f ON f.k = m.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Right],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_full",
        sql: "SELECT x.k FROM (SELECT f.k FROM mid m FULL JOIN fact f ON f.k = m.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Full],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_semi",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f WHERE f.k IN (SELECT k FROM mid)) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::RightSemi],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_anti",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f WHERE NOT EXISTS (SELECT 1 FROM mid m WHERE m.k = f.k AND m.v < 105)) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::RightAnti],
        prunes: Prunes::Some,
    },
    // The lower join is the build, and its keys stop below 105: of the two `dim` groups that
    // `v < 10` leaves, the one of keys 105 to 109 goes.
    Case {
        name: "lower_null_equal_build",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f JOIN mid m ON f.k IS NOT DISTINCT FROM m.k WHERE m.v < 105) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Inner],
        prunes: Prunes::Some,
    },
    // With `dim` first, the planner keeps `dim` the build, so the lower join is on the probe side.
    Case {
        name: "lower_null_equal_probe",
        sql: "SELECT x.k FROM (SELECT * FROM dim WHERE v < 10) d JOIN (SELECT f.k FROM fact f JOIN big b ON f.v IS NOT DISTINCT FROM b.v) x ON x.k = d.k",
        joins: &[JoinType::Inner, JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_inner_fact_build",
        sql: "SELECT x.k FROM (SELECT f.k FROM big b JOIN fact f ON f.v = b.v) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Inner],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_fact_build",
        sql: "SELECT x.k, x.w FROM (SELECT f.k, b.v AS w FROM fact f LEFT JOIN big b ON f.v = b.k) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Left],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_right_fact_build",
        sql: "SELECT x.k, x.w FROM (SELECT f.k, b.k AS w FROM fact f RIGHT JOIN big b ON f.v = b.v) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Right],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_full_fact_build",
        sql: "SELECT x.k, x.w FROM (SELECT f.k, b.k AS w FROM fact f FULL JOIN big b ON f.v = b.v) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::Full],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_semi",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f WHERE f.v IN (SELECT k FROM big)) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::LeftSemi],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_anti",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f WHERE NOT EXISTS (SELECT 1 FROM big b WHERE b.k = f.v)) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::LeftAnti],
        prunes: Prunes::Some,
    },
    Case {
        name: "lower_left_mark",
        sql: "SELECT x.k FROM (SELECT f.k FROM fact f WHERE f.v IN (SELECT k FROM big) OR f.k > 390) x JOIN dim d ON x.k = d.k WHERE d.v < 10",
        joins: &[JoinType::Inner, JoinType::LeftMark],
        prunes: Prunes::Some,
    },
];

fn hash_joins(tree: &dyn GpuNode) -> Vec<JoinType> {
    let index = PlanIndex::build(tree).expect("an index");
    index
        .nodes
        .iter()
        .filter_map(|node| match as_node_ref(node.node) {
            NodeRef::Join(join) => Some(join.join_type),
            _ => None,
        })
        .collect()
}

fn answer(report: &RunReport) -> String {
    let batches: Vec<RecordBatch> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    batches_to_sorted_str(&batches)
}

async fn holds(case: &Case, mode: &Mode) {
    let what = format!("{} at {}", case.name, mode.name);
    let dir = scratch(&format!("filters_matrix_{}_{}", case.name, mode.ident()));
    let ctx = session(&dir, mode).await;
    let frame = ctx
        .sql(case.sql)
        .await
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let plan = frame
        .create_physical_plan()
        .await
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let (tree, _) = planner::plan(&plan, mode.knobs()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let tree = tree.as_ref();
    assert_eq!(
        hash_joins(tree),
        case.joins,
        "{what}: the plan's hash joins"
    );
    let task = ctx.task_ctx();
    let unobserved = run_observed::<CpuBackend>(tree, &task, None, None, None)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let observed = observed::<CpuBackend>(tree, &task, &what);
    assert_eq!(
        answer(&observed),
        answer(&unobserved),
        "{what}: the answers"
    );
    let pruned = match observed.observed.prunes {
        0 => Prunes::None,
        _ => Prunes::Some,
    };
    assert_eq!(pruned, case.prunes, "{what}: {:?}", observed.observed);
}

async fn every_case_holds_at(mode: &str) {
    for case in CASES {
        holds(case, mode_named(mode)).await;
    }
}

#[tokio::test]
async fn pruned_equals_unpruned_at_tp1_single() {
    every_case_holds_at("tp1_single").await;
}

#[tokio::test]
async fn pruned_equals_unpruned_at_tp4_single() {
    every_case_holds_at("tp4_single").await;
}
