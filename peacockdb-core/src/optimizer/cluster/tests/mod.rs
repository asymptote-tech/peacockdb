//! The finder's cases, ported with their values from the prototype's tests of its finder
//! (`test_multijoin.py`, `test_names.py`, `test_conflicts.py`), the cases the engine adds, rule
//! R's cases over toy datasets, and one case per shape of design section 8. Trees are built here,
//! their scans without a file where no statistic is read.

mod asked;
mod conflicts;
mod engine;
mod finder;
mod names;
mod one_row;
mod rule_r;
mod shapes;

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;

use super::assembly::between;
use super::read::at_most_one_row;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::tests::toy::{col, fields_of, fields_schema};
use crate::optimizer::{Cluster, Edge, RelColumn, clusters};
use crate::plan::joined_schema;
use crate::plan::{AggregateBody, Expr, GpuAggregate, GpuAggregateBatches, GpuCoalesceAllBatches};
use crate::plan::{GpuCrossJoin, GpuEmitPartitions, GpuFilter, GpuHashJoin, GpuLoadParquet};
use crate::plan::{GpuMergePartitions, GpuNode, GpuProject, JoinFilterColumn, JoinSide, NamedExpr};
use crate::plan::{NodeRef, RowGroupMeta, ScanMetadata, Schema, UnaryOp, as_node_ref};

pub(crate) fn int64(names: &[&str]) -> Schema {
    let fields = names
        .iter()
        .map(|name| Field::new(*name, DataType::Int64, true));
    Schema::new(Arc::new(ArrowSchema::new(fields.collect::<Vec<_>>())))
}

/// A one-lane scan of `columns` of `table`, with no file and no NULL.
pub(crate) fn scan(table: &str, columns: &[&str]) -> Box<dyn GpuNode> {
    scan_on(table, columns, 1, false)
}

/// A scan of `columns` over `lanes` lanes of one row group each, whose columns hold a NULL where
/// `nullable` says so.
pub(crate) fn scan_on(
    table: &str,
    columns: &[&str],
    lanes: u32,
    nullable: bool,
) -> Box<dyn GpuNode> {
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

/// A hash join as plan text has it: no wiring added, and its schema derived.
pub(crate) struct Join {
    join_type: JoinType,
    keys: Vec<(u32, u32)>,
    residual: Option<(Expr, Vec<JoinFilterColumn>)>,
    null_equals_null: bool,
    projection: Option<Vec<u32>>,
}

impl Join {
    pub(crate) fn on(join_type: JoinType, keys: &[(u32, u32)]) -> Join {
        Join {
            join_type,
            keys: keys.to_vec(),
            residual: None,
            null_equals_null: false,
            projection: None,
        }
    }

    pub(crate) fn projected(self, columns: &[u32]) -> Join {
        Join {
            projection: Some(columns.to_vec()),
            ..self
        }
    }

    /// A residual `filter` over `columns`, each a side and a column of it.
    pub(crate) fn residual(self, filter: Expr, columns: &[(JoinSide, u32)]) -> Join {
        let columns = (columns.iter())
            .map(|&(side, index)| JoinFilterColumn { side, index })
            .collect();
        Join {
            residual: Some((filter, columns)),
            ..self
        }
    }

    pub(crate) fn null_equal(self) -> Join {
        Join {
            null_equals_null: true,
            ..self
        }
    }

    pub(crate) fn over(self, build: Box<dyn GpuNode>, probe: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
        let schema = joined_schema(
            build.kind().schema().expect("a schema"),
            probe.kind().schema().expect("a schema"),
            self.join_type,
            self.projection.as_deref(),
        )
        .expect("the joined schema");
        let (filter, filter_columns) = self.residual.unzip();
        Box::new(GpuHashJoin::new(
            build,
            probe,
            self.join_type,
            self.keys,
            filter,
            filter_columns.unwrap_or_default(),
            self.null_equals_null,
            self.projection,
            schema,
        ))
    }
}

/// An inner join on one key pair.
pub(crate) fn inner(
    key: (u32, u32),
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    Join::on(JoinType::Inner, &[key]).over(build, probe)
}

pub(crate) fn cross(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = [fields_of(build.as_ref()), fields_of(probe.as_ref())].concat();
    let schema = match &projection {
        Some(kept) => fields_schema(
            kept.iter()
                .map(|&i| Arc::clone(&fields[i as usize]))
                .collect(),
        ),
        None => fields_schema(fields),
    };
    Box::new(GpuCrossJoin::new(build, probe, projection, schema))
}

pub(crate) fn coalesce(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuCoalesceAllBatches::new(input))
}

pub(crate) fn merge(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    Box::new(GpuMergePartitions::new(input))
}

/// `input` scattered on `keys` over four lanes.
pub(crate) fn emit(input: Box<dyn GpuNode>, keys: &[u32]) -> Box<dyn GpuNode> {
    Box::new(GpuEmitPartitions::new(input, keys.to_vec(), 4))
}

/// `input` where its column `column` is not NULL, as the null-key filter tests it.
pub(crate) fn not_null(input: Box<dyn GpuNode>, column: u32) -> Box<dyn GpuNode> {
    let schema = input.kind().schema().cloned().expect("a schema");
    let name = schema.fields.field(column as usize).name().clone();
    let predicate = Expr::unary(UnaryOp::IsNotNull, col(column, &name));
    Box::new(GpuFilter::new(input, predicate, None, schema))
}

/// `input` through a filter of `predicate`, every column kept.
pub(crate) fn kept(input: Box<dyn GpuNode>, predicate: Expr) -> Box<dyn GpuNode> {
    let schema = input.kind().schema().cloned().expect("a schema");
    Box::new(GpuFilter::new(input, predicate, None, schema))
}

/// `input`'s columns `columns`, picked.
pub(crate) fn picking(input: Box<dyn GpuNode>, columns: &[u32]) -> Box<dyn GpuNode> {
    let fields = fields_of(input.as_ref());
    let exprs = (columns.iter())
        .map(|&c| NamedExpr::new(col(c, fields[c as usize].name()), fields[c as usize].name()))
        .collect();
    let kept = (columns.iter())
        .map(|&c| Arc::clone(&fields[c as usize]))
        .collect();
    Box::new(GpuProject::new(input, exprs, fields_schema(kept)))
}

/// `input` through a project computing each of `exprs`, named and of type Int64.
pub(crate) fn computing(input: Box<dyn GpuNode>, exprs: Vec<(Expr, &str)>) -> Box<dyn GpuNode> {
    let names: Vec<&str> = exprs.iter().map(|(_, name)| *name).collect();
    let named = (exprs.into_iter())
        .map(|(expr, name)| NamedExpr::new(expr, name))
        .collect();
    Box::new(GpuProject::new(input, named, int64(&names)))
}

fn body(group_by: &[u32], input: &dyn GpuNode, finalized: bool) -> AggregateBody {
    let fields = fields_of(input);
    AggregateBody {
        group_by: (group_by.iter())
            .map(|&k| col(k, fields[k as usize].name()))
            .collect(),
        grouping_sets: Vec::new(),
        null_exprs: Vec::new(),
        aggs: Vec::new(),
        finalize: finalized.then(Vec::new),
    }
}

/// A final `GpuAggregateBatches` over `input`, grouped on `group_by`, its output `n`.
pub(crate) fn final_batches(input: Box<dyn GpuNode>, group_by: &[u32]) -> Box<dyn GpuNode> {
    let body = body(group_by, input.as_ref(), true);
    let schema = int64(&["n"]);
    Box::new(GpuAggregateBatches::new(
        input,
        body,
        schema.clone(),
        schema,
    ))
}

/// A `GpuAggregate` over `input` with no group key, its output `n`: final where `finalized`.
pub(crate) fn aggregate(input: Box<dyn GpuNode>, finalized: bool) -> Box<dyn GpuNode> {
    let body = body(&[], input.as_ref(), finalized);
    let schema = int64(&["n"]);
    Box::new(GpuAggregate::new(input, body, schema.clone(), schema))
}

/// A `GpuAggregateBatches` that groups on `group_by` and emits the keys alone.
pub(crate) fn distinct(input: Box<dyn GpuNode>, group_by: &[u32]) -> Box<dyn GpuNode> {
    let fields = fields_of(input.as_ref());
    let body = body(group_by, input.as_ref(), false);
    let kept = (group_by.iter())
        .map(|&k| Arc::clone(&fields[k as usize]))
        .collect();
    let schema = fields_schema(kept);
    Box::new(GpuAggregateBatches::new(
        input,
        body,
        schema.clone(),
        schema,
    ))
}

/// The one-row count of `table`'s column `a`: a final aggregate with no group key.
pub(crate) fn counted(table: &str) -> Box<dyn GpuNode> {
    final_batches(scan(table, &["a"]), &[])
}

pub(crate) fn one_row(tree: &dyn GpuNode) -> bool {
    at_most_one_row(&Indexed::of(tree), 0)
}

pub(crate) fn found(tree: &dyn GpuNode) -> Vec<Cluster> {
    clusters(tree).expect("the clusters").clusters
}

/// The one cluster of `tree`.
pub(crate) fn only(tree: &dyn GpuNode) -> Cluster {
    let mut all = found(tree);
    assert_eq!(all.len(), 1, "{all:#?}");
    all.remove(0)
}

/// Each relation root's node name.
pub(crate) fn kinds(cluster: &Cluster, tree: &dyn GpuNode) -> Vec<String> {
    let nodes = Indexed::of(tree).nodes;
    (cluster.relations.iter())
        .map(|relation| nodes[relation.root].name().to_string())
        .collect()
}

/// Each relation root's table, `-` where it is no load.
pub(crate) fn tables(cluster: &Cluster, tree: &dyn GpuNode) -> Vec<String> {
    let nodes = Indexed::of(tree).nodes;
    (cluster.relations.iter())
        .map(|relation| match as_node_ref(nodes[relation.root]) {
            NodeRef::LoadParquet(load) => load.table.clone(),
            _ => "-".to_string(),
        })
        .collect()
}

pub(crate) fn rc(relation: usize, ordinal: u32) -> RelColumn {
    RelColumn { relation, ordinal }
}

/// An inner edge with `keys`, the left column of each pair first.
pub(crate) fn edge(left: u64, right: u64, keys: &[(RelColumn, RelColumn)]) -> Edge {
    Edge {
        keys: keys.to_vec(),
        ..between(left, right)
    }
}
