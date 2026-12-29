//! [`crate::optimizer::Estimator`]'s body, the prototype's estimator node kind by node kind: the
//! scans' figures read once (`lookups`), the predicates lowered (`predicate`) and their share
//! (`selectivity`), every node's estimate (`nodes`), the equi-join and rule 3 (`joins`), and the
//! width and C_out (`width`). `llm-wiki/architecture.md`, *The cardinality estimate*.

mod joins;
mod lookups;
mod nodes;
mod predicate;
mod selectivity;
mod width;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use datafusion::arrow::datatypes::FieldRef;
use datafusion::common::JoinType;

use super::{Ask, Bound, Column, EquiJoin, Estimate, Estimator, Inputs, Lineage, Resolution};
use crate::plan::{GpuNode, PlanError};
use crate::planner::PlanStatistics;

/// The statistics an estimate reads, gathered from the tree's scans before either pass: each
/// scan's estimate, and the whole table's figures of every base column a scan reads, which the
/// join domain and rule 3 read.
pub(crate) struct Lookups<'a> {
    statistics: PlanStatistics<'a>,
    /// By the scan's preorder index.
    scans: HashMap<usize, Estimate>,
    /// By table and column.
    whole: HashMap<(String, String), Whole>,
    /// A table's rows over every row group, and its flat columns in schema order.
    tables: HashMap<String, (u64, Vec<String>)>,
}

/// A base column over its whole table: the sidecar's NDV and the footer's figures.
pub(crate) struct Whole {
    ndv: u64,
    nulls: Option<u64>,
    least: Option<Bound>,
    greatest: Option<Bound>,
}

/// Union-find over the base columns an equi-join makes equal; empty in the first pass, where a
/// column is its own class.
#[derive(Default)]
pub(crate) struct Classes {
    parent: HashMap<Arc<Lineage>, Arc<Lineage>>,
}

pub(crate) fn estimator<'a>(
    tree: &dyn GpuNode,
    inputs: Inputs<'a>,
) -> Result<Estimator<'a>, PlanError> {
    nodes::estimator(tree, inputs)
}

pub(crate) fn equi_join(
    estimator: &Estimator,
    build: &Estimate,
    probe: &Estimate,
    pairs: &[(usize, usize)],
    residual: f64,
) -> EquiJoin {
    joins::Reader::of(estimator).equi_join(build, probe, pairs, residual)
}

pub(crate) fn typed(
    join_type: JoinType,
    build: &Estimate,
    probe: &Estimate,
    inner: f64,
    build_matched: f64,
    probe_matched: f64,
) -> (f64, Vec<Column>) {
    joins::typed(join_type, build, probe, inner, build_matched, probe_matched)
}

pub(crate) fn shaped(rows: f64, columns: Vec<Option<Column>>) -> Estimate {
    nodes::shaped(rows, columns)
}

pub(crate) fn row_width(fields: &[FieldRef], columns: &[Column]) -> Result<f64, PlanError> {
    width::row_width(fields, columns)
}

pub(crate) fn join_bytes(estimator: &Estimator) -> Result<u64, PlanError> {
    width::join_bytes(estimator)
}

pub(crate) fn key_ndv(estimator: &Estimator, side: &Estimate, keys: &[usize]) -> f64 {
    joins::Reader::of(estimator).key_ndv(side, keys)
}

pub(crate) fn resolution(estimator: &Estimator, table: &str, columns: &[&str]) -> Resolution {
    joins::resolution(&estimator.lookups, table, columns)
}

/// What rule 3 records into, while recording.
type Asks = RefCell<Option<Vec<Ask>>>;
