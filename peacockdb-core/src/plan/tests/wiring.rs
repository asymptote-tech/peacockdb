//! The wiring a join gets over sides already built, each case against the tree it must make,
//! written out: the tail of a hash join, the schema it derives, the swap of its sides, the
//! cross join, and what the tail refuses rather than wires.
//!
//! The swap is run as well as compared: a mirror that misses a type, a residual column left on
//! its old side or a projection renumbered wrong all build a valid tree that answers wrongly.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::prelude::SessionContext;

use crate::executor::{CpuBackend, run};
use crate::plan::wired_join_as;
use crate::plan::{BinaryOp, Expr, UnaryOp};
use crate::plan::{
    GpuCoalesceAllBatches, GpuCrossJoin, GpuEmitPartitions, GpuFilter, GpuHashJoin, GpuLoadParquet,
    GpuMergePartitions, GpuUnload,
};
use crate::plan::{GpuNode, NodeRef, PlanError, as_node_ref};
use crate::plan::{JoinFilterColumn, JoinSide, JoinWiring};
use crate::plan::{RowGroupMeta, ScanMetadata, Schema};
use crate::plan::{joined_schema, merged, shuffled, validate, wired_cross, wired_join};
use crate::test_support::batches_to_sorted_str;

fn schema(fields: Vec<Field>) -> Schema {
    Schema::new(Arc::new(ArrowSchema::new(fields)))
}

fn int64(names: &[&str]) -> Schema {
    schema(
        names
            .iter()
            .map(|name| Field::new(*name, DataType::Int64, true))
            .collect(),
    )
}

/// A scan of `columns`, one row group per lane, whose columns hold a NULL where `nullable`
/// says so — the statistic #137's filter reads.
fn load(table: &str, columns: &[&str], lanes: u32, nullable: bool) -> Box<dyn GpuNode> {
    let scan = ScanMetadata {
        file: format!("/{table}.parquet"),
        groups: (0..lanes)
            .map(|index| RowGroupMeta {
                index,
                rows: 100,
                bytes: 1000,
                compressed_bytes: 0,
            })
            .collect(),
        can_be_null: vec![nullable; columns.len()],
    };
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        (0..columns.len() as u32).collect(),
        (0..lanes).map(|lane| vec![vec![lane]]).collect(),
        &scan,
        int64(columns),
        crate::plan::Batching::Off,
    ))
}

fn build() -> Box<dyn GpuNode> {
    load("b", &["bk", "bv"], 1, false)
}

fn probe() -> Box<dyn GpuNode> {
    load("p", &["pk", "pv"], 1, false)
}

fn inner_on_the_key() -> JoinWiring {
    JoinWiring {
        join_type: JoinType::Inner,
        keys: vec![(0, 0)],
        residual: None,
        null_equals_null: false,
        projection: None,
    }
}

fn not_null(column: u32, name: &str) -> Expr {
    Expr::unary(UnaryOp::IsNotNull, Expr::column(column, name))
}

fn same_tree(actual: &dyn GpuNode, expected: &dyn GpuNode) {
    assert_eq!(format!("{actual:#?}"), format!("{expected:#?}"));
}

fn refused(result: Result<Box<dyn GpuNode>, PlanError>, mentions: &str) {
    match result {
        Err(PlanError::Invalid(what)) => assert!(what.contains(mentions), "{what}"),
        Err(other) => panic!("refused as {other:?}, not naming {mentions}"),
        Ok(tree) => panic!("wired, not refused naming {mentions}: {tree:#?}"),
    }
}

// ── the tail ────────────────────────────────────────────────────────────────

#[test]
fn co_partitioned_sides_keep_their_lanes() {
    let joined = wired_join(
        shuffled(build(), vec![0], 4),
        shuffled(probe(), vec![0], 4),
        inner_on_the_key(),
    )
    .expect("wired");
    let expected = GpuHashJoin::new(
        Box::new(GpuCoalesceAllBatches::new(Box::new(
            GpuEmitPartitions::new(build(), vec![0], 4),
        ))),
        Box::new(GpuEmitPartitions::new(probe(), vec![0], 4)),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        int64(&["bk", "bv", "pk", "pv"]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn sides_hashed_apart_merge_to_one_lane() {
    // Four lanes each, the build hashed on its value and not its key: lane p of one holds
    // nothing in particular about lane p of the other.
    let joined = wired_join(
        shuffled(build(), vec![1], 4),
        shuffled(probe(), vec![0], 4),
        inner_on_the_key(),
    )
    .expect("wired");
    let expected = GpuHashJoin::new(
        Box::new(GpuCoalesceAllBatches::new(Box::new(
            GpuMergePartitions::new(Box::new(GpuEmitPartitions::new(build(), vec![1], 4))),
        ))),
        Box::new(GpuMergePartitions::new(Box::new(GpuEmitPartitions::new(
            probe(),
            vec![0],
            4,
        )))),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        int64(&["bk", "bv", "pk", "pv"]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn a_droppable_side_behind_a_scatter_gains_its_not_null_filter() {
    let nullable = |table: &str, columns: &[&str]| load(table, columns, 1, true);
    // A Left join preserves its build rows, NULL key or not, and drops only the probe's.
    let joined = wired_join(
        shuffled(nullable("b", &["bk", "bv"]), vec![0], 4),
        shuffled(nullable("p", &["pk", "pv"]), vec![0], 4),
        JoinWiring {
            join_type: JoinType::Left,
            ..inner_on_the_key()
        },
    )
    .expect("wired");
    let filtered_probe = GpuFilter::new(
        nullable("p", &["pk", "pv"]),
        not_null(0, "pk"),
        None,
        int64(&["pk", "pv"]),
    );
    let padded = |name: &str| Field::new(name, DataType::Int64, true);
    let expected = GpuHashJoin::new(
        Box::new(GpuCoalesceAllBatches::new(Box::new(
            GpuEmitPartitions::new(nullable("b", &["bk", "bv"]), vec![0], 4),
        ))),
        Box::new(GpuEmitPartitions::new(Box::new(filtered_probe), vec![0], 4)),
        JoinType::Left,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        schema(vec![padded("bk"), padded("bv"), padded("pk"), padded("pv")]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn a_set_semantics_join_drops_no_null_key() {
    // Under `null_equals_null` a NULL key matches a NULL key, so neither side loses one.
    let nullable = |table: &str, columns: &[&str]| load(table, columns, 1, true);
    let joined = wired_join(
        shuffled(nullable("b", &["bk", "bv"]), vec![0], 4),
        shuffled(nullable("p", &["pk", "pv"]), vec![0], 4),
        JoinWiring {
            null_equals_null: true,
            ..inner_on_the_key()
        },
    )
    .expect("wired");
    let expected = GpuHashJoin::new(
        Box::new(GpuCoalesceAllBatches::new(Box::new(
            GpuEmitPartitions::new(nullable("b", &["bk", "bv"]), vec![0], 4),
        ))),
        Box::new(GpuEmitPartitions::new(
            nullable("p", &["pk", "pv"]),
            vec![0],
            4,
        )),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        true,
        None,
        int64(&["bk", "bv", "pk", "pv"]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn a_single_batch_build_is_not_coalesced_again() {
    let once = || -> Box<dyn GpuNode> { Box::new(GpuCoalesceAllBatches::new(build())) };
    let joined = wired_join(once(), probe(), inner_on_the_key()).expect("wired");
    let expected = GpuHashJoin::new(
        once(),
        probe(),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        int64(&["bk", "bv", "pk", "pv"]),
    );
    same_tree(joined.as_ref(), &expected);
}

fn residual() -> (Expr, Vec<JoinFilterColumn>) {
    (
        Expr::binary(
            Expr::column(0, "bv"),
            BinaryOp::Lt,
            Expr::column(1, "pv"),
            DataType::Boolean,
        ),
        vec![
            JoinFilterColumn {
                side: JoinSide::Build,
                index: 1,
            },
            JoinFilterColumn {
                side: JoinSide::Probe,
                index: 1,
            },
        ],
    )
}

#[test]
fn a_residual_and_a_projection_pass_through() {
    let joined = wired_join(
        build(),
        probe(),
        JoinWiring {
            residual: Some(residual()),
            projection: Some(vec![3, 0]),
            ..inner_on_the_key()
        },
    )
    .expect("wired");
    let (filter, columns) = residual();
    let expected = GpuHashJoin::new(
        Box::new(GpuCoalesceAllBatches::new(build())),
        probe(),
        JoinType::Inner,
        vec![(0, 0)],
        Some(filter),
        columns,
        false,
        Some(vec![3, 0]),
        int64(&["pv", "bk"]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn a_key_past_its_sides_width_is_refused() {
    refused(
        wired_join(
            build(),
            probe(),
            JoinWiring {
                keys: vec![(5, 0)],
                ..inner_on_the_key()
            },
        ),
        "build key @5 is past the 2 columns",
    );
}

#[test]
fn a_residual_column_past_its_side_is_refused() {
    let (filter, mut columns) = residual();
    columns[1].index = 7;
    refused(
        wired_join(
            build(),
            probe(),
            JoinWiring {
                residual: Some((filter, columns)),
                ..inner_on_the_key()
            },
        ),
        "filter column pv@1 maps past its side's columns",
    );
}

#[test]
fn a_projection_past_the_joined_width_is_refused() {
    refused(
        wired_join(
            build(),
            probe(),
            JoinWiring {
                projection: Some(vec![0, 4]),
                ..inner_on_the_key()
            },
        ),
        "projected column @4 is past the 4 a Inner join emits",
    );
}

/// A given schema names the join's columns where its types are the derived ones, and is refused
/// where one type differs.
#[test]
fn a_given_schema_names_the_columns_and_a_type_that_differs_is_refused() {
    let named = int64(&["a", "b", "c", "d"]);
    let join = wired_join_as(build(), probe(), inner_on_the_key(), named.clone()).expect("wired");
    assert_eq!(join.kind().schema(), Some(&named));
    let mut fields: Vec<Field> = (named.fields.fields().iter())
        .map(|f| f.as_ref().clone())
        .collect();
    fields[3] = Field::new("d", DataType::Int32, true);
    refused(
        wired_join_as(build(), probe(), inner_on_the_key(), schema(fields)),
        "the schema it is given holds",
    );
}

#[test]
fn a_sink_as_a_side_is_refused() {
    let sink = || -> Box<dyn GpuNode> { Box::new(GpuUnload::new(probe(), None)) };
    refused(
        wired_join(build(), sink(), inner_on_the_key()),
        "the probe side is GpuUnload, a sink",
    );
    refused(
        wired_join(sink(), probe(), inner_on_the_key()),
        "the build side is GpuUnload, a sink",
    );
}

// ── the schema ──────────────────────────────────────────────────────────────

/// Every type the engine plans (`planner/tests/join_capability.rs`), without a projection and
/// with one, over sides whose fields say NOT NULL, so a padded side shows.
#[test]
fn the_joined_schema_is_datafusions_for_every_type() {
    let build = schema(vec![
        Field::new("bk", DataType::Int64, false),
        Field::new("bv", DataType::Utf8, true),
    ]);
    let probe = schema(vec![
        Field::new("pk", DataType::Int64, false),
        Field::new("pw", DataType::Float64, false),
    ]);
    let (bk, bv) = (("bk", DataType::Int64), ("bv", DataType::Utf8));
    let (pk, pw) = (("pk", DataType::Int64), ("pw", DataType::Float64));
    let mark = ("mark", DataType::Boolean);
    // (name, type) and whether it is nullable, in the order the join emits.
    type Expected = Vec<((&'static str, DataType), bool)>;
    let cases: Vec<(JoinType, Option<Vec<u32>>, Expected)> = vec![
        (
            JoinType::Inner,
            None,
            vec![
                (bk.clone(), false),
                (bv.clone(), true),
                (pk.clone(), false),
                (pw.clone(), false),
            ],
        ),
        (
            JoinType::Inner,
            Some(vec![3, 0]),
            vec![(pw.clone(), false), (bk.clone(), false)],
        ),
        (
            JoinType::Left,
            None,
            vec![
                (bk.clone(), false),
                (bv.clone(), true),
                (pk.clone(), true),
                (pw.clone(), true),
            ],
        ),
        (
            JoinType::Left,
            Some(vec![3, 0]),
            vec![(pw.clone(), true), (bk.clone(), false)],
        ),
        (
            JoinType::Right,
            None,
            vec![
                (bk.clone(), true),
                (bv.clone(), true),
                (pk.clone(), false),
                (pw.clone(), false),
            ],
        ),
        (
            JoinType::Right,
            Some(vec![3, 0]),
            vec![(pw.clone(), false), (bk.clone(), true)],
        ),
        (
            JoinType::Full,
            None,
            vec![
                (bk.clone(), true),
                (bv.clone(), true),
                (pk.clone(), true),
                (pw.clone(), true),
            ],
        ),
        (
            JoinType::Full,
            Some(vec![3, 0]),
            vec![(pw.clone(), true), (bk.clone(), true)],
        ),
        (
            JoinType::LeftSemi,
            None,
            vec![(bk.clone(), false), (bv.clone(), true)],
        ),
        (JoinType::LeftSemi, Some(vec![1]), vec![(bv.clone(), true)]),
        (
            JoinType::LeftAnti,
            None,
            vec![(bk.clone(), false), (bv.clone(), true)],
        ),
        (JoinType::LeftAnti, Some(vec![1]), vec![(bv.clone(), true)]),
        (
            JoinType::RightSemi,
            None,
            vec![(pk.clone(), false), (pw.clone(), false)],
        ),
        (
            JoinType::RightSemi,
            Some(vec![1]),
            vec![(pw.clone(), false)],
        ),
        (
            JoinType::RightAnti,
            None,
            vec![(pk.clone(), false), (pw.clone(), false)],
        ),
        (
            JoinType::RightAnti,
            Some(vec![1]),
            vec![(pw.clone(), false)],
        ),
        (
            JoinType::LeftMark,
            None,
            vec![
                (bk.clone(), false),
                (bv.clone(), true),
                (mark.clone(), false),
            ],
        ),
        (
            JoinType::LeftMark,
            Some(vec![2, 0]),
            vec![(mark.clone(), false), (bk.clone(), false)],
        ),
    ];
    for (join_type, projection, expected) in cases {
        let derived = joined_schema(&build, &probe, join_type, projection.as_deref())
            .unwrap_or_else(|e| panic!("{join_type:?} {projection:?}: {e:?}"));
        let expected = schema(
            expected
                .into_iter()
                .map(|((name, data_type), nullable)| Field::new(name, data_type, nullable))
                .collect(),
        );
        assert_eq!(derived, expected, "{join_type:?} {projection:?}");
    }
}

#[test]
fn a_projection_past_the_emitted_table_has_no_schema() {
    let (build, probe) = (int64(&["bk", "bv"]), int64(&["pk", "pv"]));
    match joined_schema(&build, &probe, JoinType::LeftSemi, Some(&[2])) {
        Err(PlanError::Invalid(what)) => assert!(what.contains("@2 is past the 2"), "{what}"),
        other => panic!("{other:?}"),
    }
}

// ── the swap ────────────────────────────────────────────────────────────────

/// Two relations of different widths with columns named apart; each holds a NULL key and a
/// key the other lacks (1 on the build, 4 on the probe), and the residual `b_v < p_v` decides
/// between rows the key pairs.
struct Relations {
    dir: PathBuf,
}

impl Relations {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("peacockdb-swap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a fixture directory");
        write(
            &dir,
            "b",
            &[
                ("b_k", vec![Some(1), Some(2), None, Some(3), Some(2)]),
                (
                    "b_v",
                    vec![Some(10), Some(20), Some(30), Some(40), Some(50)],
                ),
            ],
        );
        write(
            &dir,
            "p",
            &[
                (
                    "p_k",
                    vec![Some(2), Some(3), None, Some(4), Some(2), Some(3)],
                ),
                (
                    "p_v",
                    vec![Some(25), Some(5), Some(60), Some(70), Some(15), Some(45)],
                ),
                (
                    "p_w",
                    vec![Some(1), Some(2), Some(3), Some(4), Some(5), Some(6)],
                ),
            ],
        );
        Self { dir }
    }

    /// The relation scanned and scattered on its key over two lanes, as a shuffle leaves it.
    fn side(&self, table: &str) -> Box<dyn GpuNode> {
        let names: &[&str] = match table {
            "b" => &["b_k", "b_v"],
            _ => &["p_k", "p_v", "p_w"],
        };
        let rows = match table {
            "b" => 5,
            _ => 6,
        };
        let scan = ScanMetadata {
            file: self
                .dir
                .join(format!("{table}.parquet"))
                .display()
                .to_string(),
            groups: vec![RowGroupMeta {
                index: 0,
                rows,
                bytes: rows * 8 * names.len() as u64,
                compressed_bytes: 0,
            }],
            can_be_null: vec![true; names.len()],
        };
        let load = GpuLoadParquet::new(
            table.to_string(),
            (0..names.len() as u32).collect(),
            vec![vec![vec![0]]],
            &scan,
            int64(names),
            crate::plan::Batching::Off,
        );
        shuffled(Box::new(load), vec![0], 2)
    }
}

impl Drop for Relations {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn write(dir: &Path, table: &str, columns: &[(&str, Vec<Option<i64>>)]) {
    let schema = Arc::new(ArrowSchema::new(
        columns
            .iter()
            .map(|(name, _)| Field::new(*name, DataType::Int64, true))
            .collect::<Vec<_>>(),
    ));
    let arrays: Vec<ArrayRef> = columns
        .iter()
        .map(|(_, values)| Arc::new(values.iter().copied().collect::<Int64Array>()) as ArrayRef)
        .collect();
    let batch = RecordBatch::try_new(schema.clone(), arrays).expect("a batch");
    let file = std::fs::File::create(dir.join(format!("{table}.parquet"))).expect("a file");
    let mut writer = ArrowWriter::try_new(file, schema, None).expect("a writer");
    writer.write(&batch).expect("written");
    writer.close().expect("closed");
}

/// The residual `b_v < p_v`, its table's columns on the sides given.
fn crossing(b_on: JoinSide, p_on: JoinSide) -> (Expr, Vec<JoinFilterColumn>) {
    (
        Expr::binary(
            Expr::column(0, "b_v"),
            BinaryOp::Lt,
            Expr::column(1, "p_v"),
            DataType::Boolean,
        ),
        vec![
            JoinFilterColumn {
                side: b_on,
                index: 1,
            },
            JoinFilterColumn {
                side: p_on,
                index: 1,
            },
        ],
    )
}

/// Planned, validated and run on the CPU: the schema, the rows sorted, and how many.
fn answer(join: Box<dyn GpuNode>) -> (Schema, String, usize) {
    let schema = join.kind().schema().expect("a join's schema").clone();
    let root = GpuUnload::new(merged(join), None);
    validate(&root).expect("the wired tree validates");
    let ctx = SessionContext::new();
    let report = run::<CpuBackend>(&root, &ctx.task_ctx(), None).expect("it runs");
    let batches: Vec<RecordBatch> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    let rows = batches.iter().map(RecordBatch::num_rows).sum();
    (schema, batches_to_sorted_str(&batches), rows)
}

/// The tables whose scan carries an `IS NOT NULL` filter below it.
fn filtered_relations(node: &dyn GpuNode, into: &mut Vec<String>) {
    if let NodeRef::Filter(_) = as_node_ref(node) {
        let mut below = node.children()[0];
        while !below.children().is_empty() {
            below = below.children()[0];
        }
        if let NodeRef::LoadParquet(load) = as_node_ref(below) {
            into.push(load.table.clone());
        }
    }
    for child in node.children() {
        filtered_relations(child, into);
    }
}

/// Which relations lose their NULL keys, written from SQL rather than read back from the
/// planner: those whose unmatched rows the type never emits.
fn dropped_on(join_type: JoinType) -> Vec<String> {
    let names: &[&str] = match join_type {
        JoinType::Inner | JoinType::LeftSemi | JoinType::RightSemi => &["b", "p"],
        JoinType::Left | JoinType::LeftAnti => &["p"],
        JoinType::Right | JoinType::RightAnti => &["b"],
        JoinType::Full => &[],
        JoinType::LeftMark => unreachable!("LeftMark has no mirror"),
    };
    names.iter().map(|name| name.to_string()).collect()
}

#[test]
fn a_join_wired_both_ways_answers_the_same() {
    let relations = Relations::new();
    let types = [
        JoinType::Inner,
        JoinType::Left,
        JoinType::Right,
        JoinType::Full,
        JoinType::LeftSemi,
        JoinType::RightSemi,
        JoinType::LeftAnti,
        JoinType::RightAnti,
    ];
    for join_type in types {
        // Ordinals into the emitted table: both sides, the build's alone or the probe's alone.
        let projections: [Option<Vec<u32>>; 2] = match join_type {
            JoinType::LeftSemi | JoinType::LeftAnti => [None, Some(vec![1, 0])],
            JoinType::RightSemi | JoinType::RightAnti => [None, Some(vec![2, 0])],
            _ => [None, Some(vec![3, 0, 4, 1])],
        };
        for projection in projections {
            let what = format!("{join_type:?} {projection:?}");
            let wiring = JoinWiring {
                join_type,
                keys: vec![(0, 0)],
                residual: Some(crossing(JoinSide::Build, JoinSide::Probe)),
                null_equals_null: false,
                projection,
            };
            let swapped = wiring
                .swapped(2, 3)
                .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let ours = wired_join(relations.side("b"), relations.side("p"), wiring)
                .unwrap_or_else(|e| panic!("{what}: {e:?}"));
            let theirs = wired_join(relations.side("p"), relations.side("b"), swapped)
                .unwrap_or_else(|e| panic!("{what} swapped: {e:?}"));

            let (mut ours_filtered, mut theirs_filtered) = (Vec::new(), Vec::new());
            filtered_relations(ours.as_ref(), &mut ours_filtered);
            filtered_relations(theirs.as_ref(), &mut theirs_filtered);
            ours_filtered.sort();
            theirs_filtered.sort();
            assert_eq!(ours_filtered, dropped_on(join_type), "{what}");
            assert_eq!(theirs_filtered, dropped_on(join_type), "{what} swapped");

            let (ours_schema, ours_rows, count) = answer(ours);
            let (theirs_schema, theirs_rows, _) = answer(theirs);
            // Every type answers some row here, so an empty answer both ways is no agreement.
            assert!(count > 0, "{what}: no row");
            assert_eq!(ours_schema, theirs_schema, "{what}");
            assert_eq!(ours_rows, theirs_rows, "{what}");
        }
    }
}

#[test]
fn the_swap_mirrors_the_type_and_moves_every_side() {
    let wiring = JoinWiring {
        join_type: JoinType::LeftSemi,
        keys: vec![(0, 2), (1, 0)],
        residual: Some(crossing(JoinSide::Build, JoinSide::Probe)),
        null_equals_null: true,
        projection: Some(vec![1]),
    };
    assert_eq!(
        wiring.swapped(2, 3),
        Ok(JoinWiring {
            join_type: JoinType::RightSemi,
            keys: vec![(2, 0), (0, 1)],
            residual: Some(crossing(JoinSide::Probe, JoinSide::Build)),
            null_equals_null: true,
            projection: Some(vec![1]),
        })
    );
    // Both sides emitted, no projection: the one that keeps the old build's columns first.
    let both = JoinWiring {
        join_type: JoinType::Left,
        projection: None,
        ..wiring
    };
    assert_eq!(
        both.swapped(2, 3)
            .map(|swapped| (swapped.join_type, swapped.projection)),
        Ok((JoinType::Right, Some(vec![3, 4, 0, 1, 2])))
    );
}

#[test]
fn a_mark_join_has_no_mirror() {
    let wiring = JoinWiring {
        join_type: JoinType::LeftMark,
        ..inner_on_the_key()
    };
    match wiring.swapped(2, 2) {
        Err(PlanError::Unsupported(what)) => assert!(what.contains("LeftMark"), "{what}"),
        other => panic!("{other:?}"),
    }
}

// ── the cross join ──────────────────────────────────────────────────────────

#[test]
fn a_cross_join_puts_both_sides_on_one_lane_and_the_build_in_one_batch() {
    let (build, probe) = (
        || load("b", &["bk"], 4, false),
        || load("p", &["pk"], 3, false),
    );
    let joined =
        wired_cross(build(), probe(), Some(vec![1, 0]), int64(&["pk", "bk"])).expect("wired");
    let expected = GpuCrossJoin::new(
        Box::new(GpuCoalesceAllBatches::new(Box::new(
            GpuMergePartitions::new(build()),
        ))),
        Box::new(GpuMergePartitions::new(probe())),
        Some(vec![1, 0]),
        int64(&["pk", "bk"]),
    );
    same_tree(joined.as_ref(), &expected);
}

#[test]
fn a_cross_join_over_a_sink_is_refused() {
    refused(
        wired_cross(
            Box::new(GpuUnload::new(build(), None)),
            probe(),
            None,
            int64(&["bk", "bv", "pk", "pv"]),
        ),
        "the build side is GpuUnload, a sink",
    );
}
