//! The candidates: the checks in the spec's order, the admission with its null-key filter, and
//! the lift.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use datafusion::arrow::datatypes::{DataType, Schema as ArrowSchema};
use datafusion::common::JoinType;

use super::{Candidate, survival};
use crate::executor::{PlanIndex, key_type_has_summary};
use crate::plan::{
    BinaryOp, Expr, GpuFilter, GpuHashJoin, GpuLoadParquet, GpuNode, NodeRef, UnaryOp, as_node_ref,
    emitted_sides, null_key_droppable,
};
use crate::stats::{FooterCache, scalar_as_i128};

const BUILD: usize = 0;
const PROBE: usize = 1;

pub(crate) fn candidates(
    index: &PlanIndex<'_>,
    footers: &FooterCache,
) -> Result<Vec<Candidate>, String> {
    let mut found = Vec::new();
    for join in 0..index.len() {
        let NodeRef::Join(hash) = as_node_ref(index.nodes[join].node) else {
            continue;
        };
        if !prunes_probe(hash.join_type) || hash.null_equals_null || !is_admitted(index, join) {
            continue;
        }
        let (build, probe) = sides(index, join);
        for &(build_key, probe_key) in &hash.keys {
            let declared = fields(index, build).field(build_key as usize).data_type();
            let probed = fields(index, probe).field(probe_key as usize).data_type();
            if !key_type_has_summary(declared) || !same_key_type(declared, probed) {
                continue;
            }
            for (load, position) in lift(index, probe, probe_key as usize) {
                let NodeRef::LoadParquet(scan) = as_node_ref(index.nodes[load].node) else {
                    unreachable!("a lift ends at a load")
                };
                let groups = planned(scan);
                if groups.len() < 2 || index.nodes[load].readers.len() != 1 {
                    continue;
                }
                let column = scan_column(scan, position);
                let Some(bounds) = ordered_bounds(footers, scan, &column, &groups, declared)?
                else {
                    continue;
                };
                found.push(Candidate {
                    join,
                    build_key,
                    declared: declared.clone(),
                    load,
                    planned: groups,
                    bounds,
                });
            }
        }
    }
    Ok(found)
}

/// The join types whose output holds no unmatched probe row (`PRUNES_PROBE`).
fn prunes_probe(join_type: JoinType) -> bool {
    match join_type {
        JoinType::Inner
        | JoinType::Left
        | JoinType::LeftSemi
        | JoinType::LeftAnti
        | JoinType::LeftMark
        | JoinType::RightSemi => true,
        JoinType::Right | JoinType::Full | JoinType::RightAnti => false,
    }
}

/// Two decimals of one scale are one key type, whatever their precision.
fn same_key_type(build: &DataType, probe: &DataType) -> bool {
    match (build, probe) {
        (DataType::Decimal128(_, a), DataType::Decimal128(_, b)) => a == b,
        _ => build == probe,
    }
}

/// The load's planned row groups, ascending.
fn planned(scan: &GpuLoadParquet) -> Vec<u32> {
    let groups: BTreeSet<u32> = scan
        .partition_groups
        .iter()
        .flatten()
        .flatten()
        .copied()
        .collect();
    groups.into_iter().collect()
}

fn scan_column(scan: &GpuLoadParquet, position: usize) -> String {
    let schema = scan.kind().schema().expect("a load declares its schema");
    schema.fields.field(position).name().clone()
}

/// The bounds of `groups` as `i128`, where the column is ordered over them; `None` where it is
/// not, or a bound does not convert.
fn ordered_bounds(
    footers: &FooterCache,
    scan: &GpuLoadParquet,
    column: &str,
    groups: &[u32],
    declared: &DataType,
) -> Result<Option<BTreeMap<u32, (i128, i128)>>, String> {
    let ranges = footers.ranges(Path::new(&scan.file), column)?;
    let mut bounds = BTreeMap::new();
    for &group in groups {
        let range = ranges
            .get(group as usize)
            .ok_or_else(|| format!("{}: row group {group} is not in the footer", scan.file))?;
        let (Some(min), Some(max)) = (&range.min, &range.max) else {
            continue;
        };
        let (Some(min), Some(max)) = (scalar_as_i128(min, declared), scalar_as_i128(max, declared))
        else {
            return Ok(None);
        };
        bounds.insert(group, (min, max));
    }
    let spans: Vec<(i128, i128)> = bounds.values().copied().collect();
    Ok(survival::is_ordered(&spans).then_some(bounds))
}

pub(crate) fn is_admitted(index: &PlanIndex<'_>, join: usize) -> bool {
    let (build, _) = sides(index, join);
    let NodeRef::Join(hash) = as_node_ref(index.nodes[join].node) else {
        unreachable!("admission is asked of a hash join")
    };
    let wiring = null_key_filter(index, build, dropping_nulls(hash));
    subtree(index, build)
        .into_iter()
        .any(|at| match as_node_ref(index.nodes[at].node) {
            NodeRef::Filter(_) => Some(at) != wiring,
            NodeRef::Join(_) | NodeRef::NestedLoopJoin(_) | NodeRef::CrossJoin(_) => true,
            _ => false,
        })
}

/// The build keys whose NULLs match nothing: none for a join that emits its unmatched build
/// rows, and none at all for NULL-equal keys.
fn dropping_nulls(hash: &GpuHashJoin) -> BTreeSet<u32> {
    let (build_drops, _) = null_key_droppable(hash.join_type);
    match build_drops && !hash.null_equals_null {
        true => hash.keys.iter().map(|(build, _)| *build).collect(),
        false => BTreeSet::new(),
    }
}

/// The planner's null-key filter on the way down from `node`, through routing and projects that
/// pick columns, to the first shuffle over it.
fn null_key_filter(
    index: &PlanIndex<'_>,
    mut node: usize,
    mut keys: BTreeSet<u32>,
) -> Option<usize> {
    loop {
        let child = *index.nodes[node].children.first()?;
        match as_node_ref(index.nodes[node].node) {
            NodeRef::EmitPartitions(emit) => {
                if let NodeRef::Filter(filter) = as_node_ref(index.nodes[child].node) {
                    let hashed: BTreeSet<u32> = emit.hash_keys.iter().copied().collect();
                    if tests_not_null_of(filter).is_some_and(|tested| {
                        tested
                            .iter()
                            .all(|c| hashed.contains(c) && keys.contains(c))
                    }) {
                        return Some(child);
                    }
                }
            }
            NodeRef::MergePartitions(_) | NodeRef::CoalesceAllBatches(_) => {}
            NodeRef::Project(project) => {
                let picked: Option<BTreeSet<u32>> = keys
                    .iter()
                    .map(|k| match &project.exprs.get(*k as usize)?.expr {
                        Expr::Column(column) => Some(column.index),
                        _ => None,
                    })
                    .collect();
                let picks = project
                    .exprs
                    .iter()
                    .all(|e| matches!(e.expr, Expr::Column(_)));
                keys = picked.filter(|_| picks)?;
            }
            _ => return None,
        }
        node = child;
    }
}

/// The columns a filter with no projection tests, where its predicate is `IS NOT NULL` terms
/// joined by `AND` and nothing else.
fn tests_not_null_of(filter: &GpuFilter) -> Option<Vec<u32>> {
    fn walk(expr: &Expr, found: &mut Vec<u32>) -> bool {
        match expr {
            Expr::Binary {
                left,
                op: BinaryOp::And,
                right,
                ..
            } => walk(left, found) && walk(right, found),
            Expr::Unary {
                op: UnaryOp::IsNotNull,
                arg,
            } => match arg.as_ref() {
                Expr::Column(column) => {
                    found.push(column.index);
                    true
                }
                _ => false,
            },
            _ => false,
        }
    }
    if filter.projection.is_some() {
        return None;
    }
    let mut found = Vec::new();
    walk(&filter.predicate, &mut found).then_some(found)
}

pub(crate) fn lift(
    index: &PlanIndex<'_>,
    mut node: usize,
    mut position: usize,
) -> Vec<(usize, usize)> {
    loop {
        let children = &index.nodes[node].children;
        match as_node_ref(index.nodes[node].node) {
            NodeRef::LoadParquet(scan) if !scan.rows_only() => return vec![(node, position)],
            NodeRef::Union(_) | NodeRef::Interleave(_) => {
                return children
                    .iter()
                    .flat_map(|branch| lift(index, *branch, position))
                    .collect();
            }
            NodeRef::EmitPartitions(_)
            | NodeRef::MergePartitions(_)
            | NodeRef::CoalesceAllBatches(_) => node = children[0],
            NodeRef::Filter(filter) => {
                if let Some(projection) = &filter.projection {
                    position = projection[position] as usize;
                }
                node = children[0];
            }
            NodeRef::Project(project) => match &project.exprs[position].expr {
                Expr::Column(column) => (node, position) = (children[0], column.index as usize),
                _ => return Vec::new(),
            },
            NodeRef::Join(hash) => {
                if let Some(projection) = &hash.projection {
                    position = projection[position] as usize;
                }
                let width = fields(index, children[BUILD]).fields().len();
                let (with_build, with_probe) = emitted_sides(hash.join_type);
                (node, position) = match (with_build, with_probe) {
                    (true, _) if position < width => (children[BUILD], position),
                    (true, true) => (children[PROBE], position - width),
                    (true, false) => return Vec::new(),
                    (false, _) => (children[PROBE], position),
                };
            }
            _ => return Vec::new(),
        }
    }
}

fn sides(index: &PlanIndex<'_>, join: usize) -> (usize, usize) {
    let children = &index.nodes[join].children;
    (children[BUILD], children[PROBE])
}

fn fields<'a>(index: &PlanIndex<'a>, node: usize) -> &'a ArrowSchema {
    let schema = index.nodes[node].node.kind().schema();
    &schema.expect("a join's side declares its schema").fields
}

/// `node` and every node below it, in the plan's order.
pub(crate) fn subtree(index: &PlanIndex<'_>, node: usize) -> Vec<usize> {
    let mut found = vec![node];
    let mut at = 0;
    while at < found.len() {
        found.extend(index.nodes[found[at]].children.iter().copied());
        at += 1;
    }
    found.sort_unstable();
    found.dedup();
    found
}
