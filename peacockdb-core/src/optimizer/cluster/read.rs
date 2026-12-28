//! How the finder reads a tree: what a cluster admits, what yields at most one row, and the
//! prototype's read-through of wiring, picking projects and null-key filters
//! (`scripts/exec_model/optimizer/multijoin.py`, `is_reorderable`, `at_most_one_row`,
//! `_read_through`).

use datafusion::common::JoinType;

use crate::optimizer::indexed::Indexed;
use crate::optimizer::{RelColumn, Residual};
use crate::plan::{BatchLayout, BinaryOp, Expr, GpuHashJoin, GpuNode, NodeRef, UnaryOp};
use crate::plan::{as_node_ref, null_key_droppable};

/// A hash join a cluster takes in: these eight types, and no other. The list is positive, so a
/// type a DataFusion upgrade adds is a wall with no change here.
pub(crate) fn is_admitted_type(join_type: JoinType) -> bool {
    matches!(
        join_type,
        JoinType::Inner
            | JoinType::Left
            | JoinType::Right
            | JoinType::Full
            | JoinType::LeftSemi
            | JoinType::RightSemi
            | JoinType::LeftAnti
            | JoinType::RightAnti
    )
}

/// A hash join of an admitted type, or a cross join with a side that yields at most one row.
pub(crate) fn is_admitted(ix: &Indexed, at: usize) -> bool {
    match ix.node(at) {
        NodeRef::Join(join) => is_admitted_type(join.join_type),
        NodeRef::CrossJoin(_) => (ix.children[at].iter()).any(|&child| at_most_one_row(ix, child)),
        _ => false,
    }
}

pub(crate) fn is_wiring(node: &NodeRef) -> bool {
    matches!(
        node,
        NodeRef::CoalesceAllBatches(_) | NodeRef::EmitPartitions(_) | NodeRef::MergePartitions(_)
    )
}

/// Whether the node yields at most one row: on one lane and one batch, a final aggregate with no
/// group key or a `fetch` of 0 or 1; a `GpuEmpty`; a filter, project, cross join or wiring node
/// whose children all do.
pub(crate) fn at_most_one_row(ix: &Indexed, at: usize) -> bool {
    let layout = ix.nodes[at].kind().layout();
    let single = layout.is_some_and(|l| l.n == 1 && l.batch_layout == BatchLayout::SingleBatch);
    let at_most_one = |fetch: Option<u64>| matches!(fetch, Some(0 | 1));
    let node = ix.node(at);
    match node {
        NodeRef::Aggregate(aggregate) => {
            single && aggregate.body.group_by.is_empty() && aggregate.body.finalize.is_some()
        }
        NodeRef::AggregateBatches(aggregate) => {
            single && aggregate.body.group_by.is_empty() && aggregate.body.finalize.is_some()
        }
        NodeRef::Sort(sort) if at_most_one(sort.fetch.map(|f| f as u64)) => single,
        NodeRef::AccumulateBatchesAndSort(sort) if at_most_one(sort.fetch.map(|f| f as u64)) => {
            single
        }
        NodeRef::MergeSortedPartitions(merge) if at_most_one(merge.fetch.map(|f| f as u64)) => {
            single
        }
        NodeRef::Limit(limit) if at_most_one(limit.interval.fetch) => single,
        NodeRef::Empty(_) => true,
        NodeRef::Filter(_) | NodeRef::Project(_) | NodeRef::CrossJoin(_) => {
            (ix.children[at].iter()).all(|&child| at_most_one_row(ix, child))
        }
        _ if is_wiring(&node) => (ix.children[at].iter()).all(|&child| at_most_one_row(ix, child)),
        _ => false,
    }
}

/// Per output column of a project that only picks columns, the input column it picks.
pub(crate) fn picked(node: &NodeRef) -> Option<Vec<u32>> {
    let NodeRef::Project(project) = node else {
        return None;
    };
    (project.exprs.iter())
        .map(|named| match &named.expr {
            Expr::Column(column) => Some(column.index),
            _ => None,
        })
        .collect()
}

/// Where the node is a filter with no projection of `IS NOT NULL` conjuncts on columns alone, the
/// columns it tests.
pub(crate) fn null_key_columns(node: &dyn GpuNode) -> Option<Vec<u32>> {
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
    let NodeRef::Filter(filter) = as_node_ref(node) else {
        return None;
    };
    let mut found = Vec::new();
    (filter.projection.is_none() && walk(&filter.predicate, &mut found)).then_some(found)
}

/// The prototype's looser null-key test, on the filter below an emit hashing on `hash`: it tests
/// columns the emit hashes and the join drops NULLs of (`_is_null_key_shuffle`).
pub(crate) fn is_null_key_filter(ix: &Indexed, at: usize, hash: &[u32], dropped: &[u32]) -> bool {
    null_key_columns(ix.nodes[at]).is_some_and(|tested| {
        (tested.iter()).all(|column| hash.contains(column) && dropped.contains(column))
    })
}

/// `at` read down through wiring and picking projects by a join whose NULL keys match nothing at
/// `dropped`, remapped through each project: the null-key filter met below an emit, and `true`,
/// or the first node that is neither, and `false`.
pub(crate) fn read_through(ix: &Indexed, mut at: usize, mut dropped: Vec<u32>) -> (usize, bool) {
    loop {
        let node = ix.node(at);
        if let NodeRef::EmitPartitions(emit) = &node {
            let below = ix.child(at, 0);
            if is_null_key_filter(ix, below, &emit.hash_keys, &dropped) {
                return (below, true);
            }
        }
        if is_wiring(&node) {
            at = ix.child(at, 0);
        } else if let Some(picks) = picked(&node) {
            dropped = dropped.iter().map(|&k| picks[k as usize]).collect();
            at = ix.child(at, 0);
        } else {
            return (at, false);
        }
    }
}

/// Per side, build first, the key ordinals whose NULLs match nothing there: none on a side whose
/// unmatched rows the join emits, none at all where it holds NULL equal.
pub(crate) fn keys_dropping_nulls(join: &GpuHashJoin) -> [Vec<u32>; 2] {
    let (build, probe) = match join.null_equals_null {
        true => (false, false),
        false => null_key_droppable(join.join_type),
    };
    let side = |drops: bool, pick: fn(&(u32, u32)) -> u32| match drops {
        true => join.keys.iter().map(pick).collect(),
        false => Vec::new(),
    };
    [side(build, |k| k.0), side(probe, |k| k.1)]
}

/// The columns an expression names, ascending and once each.
pub(crate) fn named_columns(expr: &Expr) -> Vec<u32> {
    let mut found = columns_read(expr);
    found.sort_unstable();
    found.dedup();
    found
}

/// The relation columns `residual`'s filter reads, in the order it reads them, each time it
/// reads one.
pub(crate) fn read_order(residual: &Residual) -> Vec<RelColumn> {
    let columns = columns_read(&residual.filter).into_iter();
    columns.map(|at| residual.columns[at as usize].0).collect()
}

/// The columns an expression names, in the order it reads them, each time it reads one.
fn columns_read(expr: &Expr) -> Vec<u32> {
    fn walk(expr: &Expr, found: &mut Vec<u32>) {
        match expr {
            Expr::Column(column) => found.push(column.index),
            Expr::Literal(_) => {}
            Expr::Binary { left, right, .. } => {
                walk(left, found);
                walk(right, found);
            }
            Expr::Unary { arg, .. } => walk(arg, found),
            Expr::Cast { expr, .. } => walk(expr, found),
            Expr::Like { expr, pattern, .. } => {
                walk(expr, found);
                walk(pattern, found);
            }
            Expr::Case {
                comparand,
                when_then,
                else_expr,
            } => {
                (comparand.iter()).for_each(|e| walk(e, found));
                for (when, then) in when_then {
                    walk(when, found);
                    walk(then, found);
                }
                (else_expr.iter()).for_each(|e| walk(e, found));
            }
            Expr::ScalarFunction { args, .. } => args.iter().for_each(|e| walk(e, found)),
        }
    }
    let mut found = Vec::new();
    walk(expr, &mut found);
    found
}
