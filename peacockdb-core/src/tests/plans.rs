//! Plans built from the real node types, since the driver reads what a node declares —
//! lane counts, categories, intervals. Only the executors are mock.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;

use crate::plan::ColumnOrder;
use crate::plan::RowGroupMeta;
use crate::plan::ScanMetadata;
use crate::plan::Schema;
use crate::plan::{AggCall, AggregateBody, GpuAggregate, PlanAgg};
use crate::plan::{Expr, NamedExpr};
use crate::plan::{
    GpuCoalesceAllBatches, GpuEmitPartitions, GpuFilter, GpuHashJoin, GpuInterleave, GpuLimit,
    GpuLoadParquet, GpuMergePartitions, GpuMergeSortedPartitions, GpuProject, GpuSort, GpuUnion,
    GpuUnload,
};
use crate::plan::{GpuNode, RowInterval, SharedSource};

pub(crate) fn schema() -> Schema {
    Schema::new(Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int64,
        true,
    )])))
}

/// A load's planned mapping of `lane`, as the driver hands it to `executors_for`; empty for
/// every other node, and for a lane the mapping does not have.
pub(crate) fn planned_groups(node: &dyn GpuNode, lane: usize) -> &[Vec<u32>] {
    match crate::plan::as_node_ref(node) {
        crate::plan::NodeRef::LoadParquet(load) => load
            .partition_groups
            .get(lane)
            .map_or(&[][..], Vec::as_slice),
        _ => &[],
    }
}

/// A loader with `lanes` lanes. The mapping is what the driver reads the lane count off;
/// how many batches each lane emits is the mock's script.
pub(crate) fn source(table: &str, lanes: usize) -> Box<dyn GpuNode> {
    let groups: Vec<RowGroupMeta> = (0..lanes as u32)
        .map(|index| RowGroupMeta {
            index,
            rows: 100,
            bytes: 800,
            compressed_bytes: 0,
        })
        .collect();
    let scan = ScanMetadata {
        file: format!("/{table}.parquet"),
        groups: groups.clone(),
        can_be_null: vec![false],
    };
    let partition_groups = (0..lanes as u32).map(|lane| vec![vec![lane]]).collect();
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        vec![0],
        partition_groups,
        &scan,
        schema(),
        crate::plan::Batching::Off,
    ))
}

/// A loader reading `mapping`, cut by `batching`: every group it names survives, each of 100
/// rows and 800 bytes.
pub(crate) fn mapped(
    table: &str,
    mapping: Vec<Vec<Vec<u32>>>,
    batching: crate::plan::Batching,
) -> Box<dyn GpuNode> {
    let groups = mapping
        .iter()
        .flatten()
        .flatten()
        .map(|index| RowGroupMeta {
            index: *index,
            rows: 100,
            bytes: 800,
            compressed_bytes: 0,
        })
        .collect();
    let scan = ScanMetadata {
        file: format!("/{table}.parquet"),
        groups,
        can_be_null: vec![false],
    };
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        vec![0],
        mapping,
        &scan,
        schema(),
        batching,
    ))
}

/// [`source`] as the one node several parents may hold: each clone is one more reader.
pub(crate) fn shared(table: &str, lanes: usize) -> SharedSource {
    let load = source(table, lanes)
        .into_any_box()
        .downcast::<GpuLoadParquet>()
        .expect("source builds a loader");
    SharedSource::new(*load)
}

pub(crate) fn filter(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuFilter::new(input, Expr::column(0, "k"), None, schema()))
}

pub(crate) fn project(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuProject::new(
        input,
        vec![NamedExpr::new(Expr::column(0, "k"), "k")],
        schema(),
    ))
}

pub(crate) fn sort(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuSort::new(input, vec![key()], None))
}

pub(crate) fn coalesce_all(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuCoalesceAllBatches::new(input))
}

pub(crate) fn limit(input: Box<dyn GpuNode>, skip: u64, fetch: Option<u64>) -> Box<dyn GpuNode> {
    Box::new(GpuLimit::new(input, RowInterval { skip, fetch }))
}

pub(crate) fn emit(input: Box<dyn GpuNode>, lanes: usize) -> Box<dyn GpuNode> {
    Box::new(GpuEmitPartitions::new(input, vec![0], lanes))
}

pub(crate) fn merge(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuMergePartitions::new(input))
}

pub(crate) fn merge_sorted(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuMergeSortedPartitions::new(input, vec![key()], None))
}

pub(crate) fn union(branches: Vec<Box<dyn GpuNode>>) -> Box<dyn GpuNode> {
    Box::new(GpuUnion::new(branches, schema()))
}

pub(crate) fn interleave(branches: Vec<Box<dyn GpuNode>>) -> Box<dyn GpuNode> {
    Box::new(GpuInterleave::new(branches, schema()))
}

/// The build side is always the left child, which is the orientation the schedule turns
/// into "the build subtree drains first".
pub(crate) fn join(build: Box<dyn GpuNode>, probe: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    join_of(JoinType::Inner, build, probe)
}

/// `join` with its type chosen: what a lane owes when its build side is empty is the
/// type's answer, so a test about that needs one that owes something.
pub(crate) fn join_of(
    join_type: JoinType,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    Box::new(GpuHashJoin::new(
        build,
        probe,
        join_type,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        schema(),
    ))
}

/// `join` projected to the build side's column, so it emits the one column it declares: a
/// join the whole of validation accepts, where `join` meets only the canonical form a driver
/// checks. Its build side must still be one batch per lane.
pub(crate) fn projected_join(build: Box<dyn GpuNode>, probe: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuHashJoin::new(
        build,
        probe,
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        Some(vec![0]),
        schema(),
    ))
}

pub(crate) fn unload(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuUnload::new(input, None))
}

pub(crate) fn unload_limited(
    input: Box<dyn GpuNode>,
    skip: u64,
    fetch: Option<u64>,
) -> Box<dyn GpuNode> {
    Box::new(GpuUnload::new(input, Some(RowInterval { skip, fetch })))
}

fn key() -> ColumnOrder {
    ColumnOrder {
        column: 0,
        ascending: true,
        nulls_first: false,
    }
}

/// An aggregate's init: `count(k)`, grouped on `k` unless `keyless`. The driver reads its
/// category; what it emits is the mock's rule.
pub(crate) fn init(input: Box<dyn GpuNode>, keyless: bool) -> Box<dyn GpuNode> {
    let group_by = if keyless {
        Vec::new()
    } else {
        vec![Expr::column(0, "k")]
    };
    let mut fields: Vec<Field> = group_by
        .iter()
        .map(|_| Field::new("k", DataType::Int64, true))
        .collect();
    fields.push(Field::new("n", DataType::Int64, true));
    let mut state = Schema::new(Arc::new(ArrowSchema::new(fields)));
    state.group_keys = (0..group_by.len() as u32).collect();
    let body = AggregateBody {
        group_by,
        grouping_sets: Vec::new(),
        null_exprs: Vec::new(),
        aggs: vec![AggCall {
            func: PlanAgg::Count,
            args: vec![Expr::column(0, "k")],
            outputs: vec![Field::new("n", DataType::Int64, true)],
        }],
        finalize: None,
    };
    Box::new(GpuAggregate::new(input, body, state.clone(), state))
}
