//! `unwire` over sides built here: each layer the wiring makes comes off, and a node no wiring
//! function would make again from what lies below stays on its side.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;

use crate::plan::{Expr, UnaryOp};
use crate::plan::{GpuCoalesceAllBatches, GpuFilter, GpuHashJoin, GpuLoadParquet};
use crate::plan::{GpuMergePartitions, GpuNode, JoinWiring, RowGroupMeta, ScanMetadata, Schema};
use crate::plan::{Shuffle, Unwired, joined_schema, shuffled, unwire, wired_join};

fn int64(names: &[&str]) -> Schema {
    let fields = names
        .iter()
        .map(|name| Field::new(*name, DataType::Int64, true));
    Schema::new(Arc::new(ArrowSchema::new(fields.collect::<Vec<_>>())))
}

/// A scan of `columns` over `lanes` lanes of one row group each, whose columns hold a NULL where
/// `nullable` says so.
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
    let mapping = (0..lanes).map(|lane| vec![vec![lane]]).collect();
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        (0..columns.len() as u32).collect(),
        mapping,
        &scan,
        int64(columns),
        crate::plan::Batching::Off,
    ))
}

fn build(lanes: u32, nullable: bool) -> Box<dyn GpuNode> {
    load("b", &["bk", "bv"], lanes, nullable)
}

fn probe(lanes: u32, nullable: bool) -> Box<dyn GpuNode> {
    load("p", &["pk", "pv"], lanes, nullable)
}

fn on_the_key(join_type: JoinType, null_equals_null: bool) -> JoinWiring {
    JoinWiring {
        join_type,
        keys: vec![(0, 0)],
        residual: None,
        null_equals_null,
        projection: None,
    }
}

fn not_null(input: Box<dyn GpuNode>, column: u32, name: &str) -> Box<dyn GpuNode> {
    let schema = input.kind().schema().cloned().expect("a schema");
    let predicate = Expr::unary(UnaryOp::IsNotNull, Expr::column(column, name));
    Box::new(GpuFilter::new(input, predicate, None, schema))
}

fn wired(build: Box<dyn GpuNode>, probe: Box<dyn GpuNode>, wiring: JoinWiring) -> Box<dyn GpuNode> {
    wired_join(build, probe, wiring).expect("wired")
}

/// A join made by hand, its sides as given and its schema derived.
fn joined(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    null_equals_null: bool,
) -> Box<dyn GpuNode> {
    let schema = joined_schema(
        build.kind().schema().expect("a schema"),
        probe.kind().schema().expect("a schema"),
        JoinType::Inner,
        None,
    )
    .expect("a schema");
    Box::new(GpuHashJoin::new(
        build,
        probe,
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        null_equals_null,
        None,
        schema,
    ))
}

fn unwired(join: &dyn GpuNode) -> Unwired<'_> {
    unwire(
        join.as_any()
            .downcast_ref::<GpuHashJoin>()
            .expect("a hash join"),
    )
}

fn same(actual: &dyn GpuNode, expected: &dyn GpuNode) {
    assert_eq!(format!("{actual:#?}"), format!("{expected:#?}"));
}

fn shuffle(lanes: usize, coalesced: bool, merged: bool) -> Option<Shuffle> {
    Some(Shuffle {
        keys: vec![0],
        lanes,
        coalesced,
        merged,
    })
}

#[test]
fn every_layer_of_a_co_partitioned_join_over_two_shuffles_comes_off() {
    let join = wired(
        shuffled(build(4, true), vec![0], 4),
        shuffled(probe(4, true), vec![0], 4),
        on_the_key(JoinType::Inner, false),
    );
    let found = unwired(join.as_ref());
    same(found.sides[0], build(4, true).as_ref());
    same(found.sides[1], probe(4, true).as_ref());
    assert_eq!(found.taken, [4, 3]);
    assert!(found.coalesced);
    assert_eq!(found.merged, [false, false]);
    assert_eq!(found.null_keys, [vec![0], vec![0]]);
    assert_eq!(
        found.shuffles,
        [shuffle(4, false, true), shuffle(4, false, true)]
    );
    assert_eq!(found.fields, on_the_key(JoinType::Inner, false));
}

#[test]
fn sides_hashed_apart_lose_both_merges_and_keep_no_filter() {
    let join = wired(
        shuffled(build(4, true), vec![1], 4),
        shuffled(probe(4, true), vec![0], 4),
        on_the_key(JoinType::Inner, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.merged, [true, true]);
    assert_eq!(found.null_keys, [Vec::<u32>::new(), Vec::new()]);
    same(found.sides[0], build(4, true).as_ref());
    same(found.sides[1], probe(4, true).as_ref());
    assert_eq!(found.taken, [4, 3]);
}

#[test]
fn a_merge_on_one_side_only_comes_off_and_the_other_side_stays_whole() {
    let join = wired(
        shuffled(build(4, false), vec![0], 4),
        probe(1, false),
        on_the_key(JoinType::Inner, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.merged, [true, false]);
    assert_eq!((found.taken[1], found.shuffles[1].clone()), (0, None));
    same(found.sides[1], probe(1, false).as_ref());
    same(found.sides[0], build(4, false).as_ref());
}

#[test]
fn a_merge_or_coalesce_no_function_would_make_again_stays() {
    // A coalesce over one batch per lane: `one_batch_per_lane` adds none there.
    let once = Box::new(GpuCoalesceAllBatches::new(build(1, false)));
    let join = joined(
        Box::new(GpuCoalesceAllBatches::new(once)),
        probe(1, false),
        false,
    );
    let found = unwired(join.as_ref());
    assert!(!found.coalesced);
    assert_eq!(found.taken, [0, 0]);
    // Merges over co-partitioned sides: the join keeps their lanes, so it merges neither.
    let merge =
        |side: Box<dyn GpuNode>| Box::new(GpuMergePartitions::new(side)) as Box<dyn GpuNode>;
    let build_side = Box::new(GpuCoalesceAllBatches::new(merge(shuffled(
        build(4, false),
        vec![0],
        4,
    ))));
    let join = joined(
        build_side,
        merge(shuffled(probe(4, false), vec![0], 4)),
        false,
    );
    let found = unwired(join.as_ref());
    assert!(found.coalesced);
    assert_eq!(found.merged, [false, false]);
    assert_eq!(found.taken, [1, 0]);
    assert_eq!(found.sides[0].name(), "GpuMergePartitions");
}

#[test]
fn a_querys_own_is_not_null_filter_stays_below_an_emit() {
    // A Left join keeps its build's unmatched rows, so its build's filter is the query's.
    let join = wired(
        shuffled(not_null(build(1, true), 0, "bk"), vec![0], 4),
        shuffled(probe(1, true), vec![0], 4),
        on_the_key(JoinType::Left, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.null_keys, [vec![], vec![0]]);
    assert_eq!(found.sides[0].name(), "GpuFilter");
    assert!(found.shuffles[0].is_some());
    // A filter on a column the join does not key on is no null-key filter. The key may hold a
    // NULL, so it has a null-key predicate of its own.
    let other = shuffled(not_null(build(1, true), 1, "bv"), vec![0], 4);
    let join = joined(
        Box::new(GpuCoalesceAllBatches::new(other)),
        shuffled(probe(1, true), vec![0], 4),
        false,
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.null_keys[0], Vec::<u32>::new());
    assert_eq!(found.sides[0].name(), "GpuFilter");
}

#[test]
fn a_null_key_shaped_filter_below_an_emit_stays_where_the_join_merged_that_side() {
    let join = wired(
        shuffled(not_null(build(1, true), 0, "bk"), vec![1], 4),
        shuffled(probe(1, false), vec![0], 4),
        on_the_key(JoinType::Inner, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.merged, [true, true]);
    assert_eq!(found.null_keys[0], Vec::<u32>::new());
    assert_eq!(found.sides[0].name(), "GpuFilter");
}

#[test]
fn a_null_equal_join_has_no_filter_to_take_off() {
    let join = wired(
        shuffled(not_null(build(1, true), 0, "bk"), vec![0], 4),
        shuffled(probe(1, true), vec![0], 4),
        on_the_key(JoinType::Inner, true),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.null_keys, [Vec::<u32>::new(), Vec::new()]);
    assert_eq!(found.sides[0].name(), "GpuFilter");
    same(found.sides[1], probe(1, true).as_ref());
}

#[test]
fn a_shuffles_coalesce_and_merge_come_off_together_over_one_batch_per_lane() {
    // A scan is never one batch per lane; a coalesce over it is.
    let one_batch = || Box::new(GpuCoalesceAllBatches::new(build(4, false))) as Box<dyn GpuNode>;
    let join = wired(
        shuffled(one_batch(), vec![0], 4),
        shuffled(probe(4, false), vec![0], 4),
        on_the_key(JoinType::Inner, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(
        found.shuffles,
        [shuffle(4, true, true), shuffle(4, false, true)]
    );
    assert_eq!(found.taken, [4, 2]);
    same(found.sides[0], one_batch().as_ref());
    same(found.sides[1], probe(4, false).as_ref());
}

#[test]
fn a_left_mark_join_unwires() {
    let join = wired(
        shuffled(build(4, true), vec![0], 4),
        shuffled(probe(4, true), vec![0], 4),
        on_the_key(JoinType::LeftMark, false),
    );
    let found = unwired(join.as_ref());
    assert_eq!(found.fields, on_the_key(JoinType::LeftMark, false));
    assert_eq!(found.null_keys, [vec![], vec![0]]);
    same(found.sides[0], build(4, true).as_ref());
    same(found.sides[1], probe(4, true).as_ref());
}
