//! Hand-built plans over parquet files for the filter in flight: loads with their planned
//! mappings, hash joins of each type, filters, projects and routing nodes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array};
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;

use crate::plan::{
    Batching, Expr, GpuCoalesceAllBatches, GpuEmitPartitions, GpuFilter, GpuHashJoin, GpuNode,
    GpuProject, NamedExpr, RowGroupMeta, ScanMetadata, Schema, UnaryOp, emitted_sides,
};
use crate::plan::{GpuLoadParquet, GpuMergePartitions};
use crate::tests::parquet::write_table;

pub(crate) fn int64(values: &[i64]) -> ArrayRef {
    Arc::new(Int64Array::from(values.to_vec()))
}

/// A file of one Int64 column `k`, ordered: row group g holds `10g` and `10g + 9`.
pub(crate) fn ordered_file(dir: &Path, table: &str, groups: usize) -> PathBuf {
    let values: Vec<i64> = (0..groups as i64)
        .flat_map(|g| [10 * g, 10 * g + 9])
        .collect();
    write_table(dir, table, vec![("k", int64(&values))], 2)
}

pub(crate) fn schema(columns: &[(&str, DataType)]) -> Schema {
    let fields: Vec<Field> = columns
        .iter()
        .map(|(name, data_type)| Field::new(*name, data_type.clone(), true))
        .collect();
    Schema::new(Arc::new(ArrowSchema::new(fields)))
}

pub(crate) fn schema_of(node: &dyn GpuNode) -> Schema {
    node.kind().schema().expect("a node with a schema").clone()
}

/// A load of `columns` from `file`, one lane per entry of `lanes`, each lane one batch of
/// its groups.
pub(crate) fn load(
    file: &Path,
    columns: &[(&str, DataType)],
    lanes: &[&[u32]],
) -> Box<dyn GpuNode> {
    let mapping: Vec<Vec<Vec<u32>>> = lanes.iter().map(|groups| vec![groups.to_vec()]).collect();
    let groups = mapping
        .iter()
        .flatten()
        .flatten()
        .map(|index| RowGroupMeta {
            index: *index,
            rows: 2,
            bytes: 16,
            compressed_bytes: 16,
        })
        .collect();
    let scan = ScanMetadata {
        file: file.to_str().expect("a UTF-8 path").to_string(),
        groups,
        can_be_null: vec![true; columns.len()],
    };
    Box::new(GpuLoadParquet::new(
        "t".to_string(),
        (0..columns.len() as u32).collect(),
        mapping,
        &scan,
        schema(columns),
        Batching::Off,
    ))
}

/// A load of `k: Int64` with `groups` row groups on one lane.
pub(crate) fn keys(file: &Path, groups: u32) -> Box<dyn GpuNode> {
    let all: Vec<u32> = (0..groups).collect();
    load(file, &[("k", DataType::Int64)], &[&all])
}

/// What a join of `join_type` emits before its projection, as its children declare it.
fn joined(join_type: JoinType, build: &dyn GpuNode, probe: &dyn GpuNode) -> Vec<Field> {
    let (with_build, with_probe) = emitted_sides(join_type);
    let mut fields = Vec::new();
    for (emitted, side) in [(with_build, build), (with_probe, probe)] {
        if emitted {
            let side = schema_of(side);
            fields.extend(side.fields.fields().iter().map(|f| f.as_ref().clone()));
        }
    }
    if join_type == JoinType::LeftMark {
        fields.push(Field::new("mark", DataType::Boolean, false));
    }
    fields
}

pub(crate) fn hash_join(
    join_type: JoinType,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    keys: Vec<(u32, u32)>,
    null_equals_null: bool,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = joined(join_type, build.as_ref(), probe.as_ref());
    let fields = match &projection {
        Some(picked) => picked
            .iter()
            .map(|at| fields[*at as usize].clone())
            .collect(),
        None => fields,
    };
    let schema = Schema::new(Arc::new(ArrowSchema::new(fields)));
    Box::new(GpuHashJoin::new(
        build,
        probe,
        join_type,
        keys,
        None,
        Vec::new(),
        null_equals_null,
        projection,
        schema,
    ))
}

/// An inner join on build column 0 and probe column 0.
pub(crate) fn inner(build: Box<dyn GpuNode>, probe: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    hash_join(JoinType::Inner, build, probe, vec![(0, 0)], false, None)
}

pub(crate) fn filter(input: Box<dyn GpuNode>, predicate: Expr) -> Box<dyn GpuNode> {
    let schema = schema_of(input.as_ref());
    Box::new(GpuFilter::new(input, predicate, None, schema))
}

/// A filter that keeps the rows where column 0 is above 0: what a user's predicate is.
pub(crate) fn filtered(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    let predicate = Expr::binary(
        Expr::column(0, "k"),
        crate::plan::BinaryOp::Gt,
        Expr::Literal(datafusion::scalar::ScalarValue::Int64(Some(0))),
        DataType::Boolean,
    );
    filter(input, predicate)
}

pub(crate) fn is_not_null(column: u32) -> Expr {
    Expr::unary(UnaryOp::IsNotNull, Expr::column(column, "k"))
}

pub(crate) fn projected_filter(
    input: Box<dyn GpuNode>,
    predicate: Expr,
    projection: Vec<u32>,
) -> Box<dyn GpuNode> {
    let fields = schema_of(input.as_ref()).fields;
    let picked: Vec<Field> = projection
        .iter()
        .map(|at| fields.field(*at as usize).clone())
        .collect();
    let schema = Schema::new(Arc::new(ArrowSchema::new(picked)));
    Box::new(GpuFilter::new(input, predicate, Some(projection), schema))
}

/// A project of `exprs`, each output typed as `types` says.
pub(crate) fn project(
    input: Box<dyn GpuNode>,
    exprs: Vec<Expr>,
    types: &[DataType],
) -> Box<dyn GpuNode> {
    let named: Vec<NamedExpr> = exprs
        .into_iter()
        .enumerate()
        .map(|(at, expr)| NamedExpr::new(expr, &format!("c{at}")))
        .collect();
    let columns: Vec<(String, DataType)> = types
        .iter()
        .enumerate()
        .map(|(at, t)| (format!("c{at}"), t.clone()))
        .collect();
    let columns: Vec<(&str, DataType)> = columns
        .iter()
        .map(|(n, t)| (n.as_str(), t.clone()))
        .collect();
    Box::new(GpuProject::new(input, named, schema(&columns)))
}

pub(crate) fn emit(input: Box<dyn GpuNode>, hash_keys: Vec<u32>) -> Box<dyn GpuNode> {
    Box::new(GpuEmitPartitions::new(input, hash_keys, 1))
}

pub(crate) fn merge(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuMergePartitions::new(input))
}

pub(crate) fn coalesce(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuCoalesceAllBatches::new(input))
}
