//! Which columns of a DataFusion `LogicalPlan` can be NULL, and the `IN` shape refused
//! because of it.
//!
//! The rewrites that run before a GpuNode tree exists ask `logical_can_be_null`; the same
//! question of a planned tree is `plan`'s `can_be_null`. Both read the data, not the declared
//! types — every column in both benchmarks is declared nullable, keys included. An `IN` whose
//! NULL answer a filter reads is refused where either side can hold one (#250): a mark join
//! answers no NULL. Where the analysis cannot decide, a column is possibly-NULL: a false
//! positive costs a refusal or a rewrite a reader can see, a false negative is a wrong answer.

use datafusion::common::tree_node::{TreeNode, TreeNodeRecursion};
use datafusion::common::{Column, JoinType, plan_err};
use datafusion::datasource::listing::ListingTable;
use datafusion::datasource::source_as_provider;
use datafusion::logical_expr::expr::InSubquery;
use datafusion::logical_expr::{Expr as LogicalExpr, Join, LogicalPlan, Subquery, TableScan};

use super::parquet_nulls::column_may_hold_null;
use crate::plan::PlanError;

/// Whether `column` of `plan`'s output can hold a NULL, read off the data where the column
/// traces to a parquet scan. Anything the trace cannot follow is possibly-NULL.
pub(crate) fn logical_can_be_null(plan: &LogicalPlan, column: &Column) -> bool {
    match plan {
        LogicalPlan::TableScan(scan) => {
            scan_column_may_hold_null(scan, &column.name).unwrap_or(true)
        }
        LogicalPlan::Projection(project) => {
            match project
                .schema
                .index_of_column(column)
                .ok()
                .map(|i| &project.expr[i])
            {
                Some(LogicalExpr::Column(inner)) => logical_can_be_null(&project.input, inner),
                Some(LogicalExpr::Alias(alias)) => match alias.expr.as_ref() {
                    LogicalExpr::Column(inner) => logical_can_be_null(&project.input, inner),
                    _ => true,
                },
                _ => true,
            }
        }
        LogicalPlan::Filter(filter) => logical_can_be_null(&filter.input, column),
        LogicalPlan::Sort(sort) => logical_can_be_null(&sort.input, column),
        LogicalPlan::Limit(limit) => logical_can_be_null(&limit.input, column),
        // An alias renames the relation, not the column: the input answers for the bare name.
        LogicalPlan::SubqueryAlias(aliased) => {
            logical_can_be_null(&aliased.input, &Column::from_name(column.name.clone()))
        }
        LogicalPlan::Join(join) => join_can_be_null(join, column),
        _ => true,
    }
}

/// The side that answers for `column`, where the join preserves it. A side the join pads is
/// nullable whatever it holds, and a name on both sides decides nothing.
fn join_can_be_null(join: &Join, column: &Column) -> bool {
    let (left, right) = (join.left.schema(), join.right.schema());
    let on_left = match (left.has_column(column), right.has_column(column)) {
        (true, false) => true,
        (false, true) => false,
        _ => return true,
    };
    let preserved = match join.join_type {
        JoinType::Inner => true,
        JoinType::Left | JoinType::LeftSemi | JoinType::LeftAnti | JoinType::LeftMark => on_left,
        JoinType::Right | JoinType::RightSemi | JoinType::RightAnti => !on_left,
        JoinType::Full => false,
    };
    if !preserved {
        return true;
    }
    let side = if on_left { &join.left } else { &join.right };
    logical_can_be_null(side, column)
}

fn scan_column_may_hold_null(scan: &TableScan, name: &str) -> Result<bool, PlanError> {
    let source = source_as_provider(&scan.source).map_err(|e| PlanError::Invalid(e.to_string()))?;
    let listing = source
        .as_any()
        .downcast_ref::<ListingTable>()
        .ok_or_else(|| PlanError::Unsupported("not a listing table".into()))?;
    let mut any = false;
    for table_url in listing.table_paths() {
        // `prefix()` is an object-store `Path` with no leading '/', not a filesystem path;
        // the URL (`file:///…`) is, through `Url::to_file_path`.
        let path = url::Url::parse(table_url.as_str())
            .ok()
            .and_then(|url| url.to_file_path().ok())
            .ok_or_else(|| {
                PlanError::Unsupported(format!("not a local file: {}", table_url.as_str()))
            })?;
        any |= column_may_hold_null(&path.to_string_lossy(), name)?;
    }
    Ok(any)
}

/// Whether `x [NOT] IN (S)` can meet a NULL: `x` on the outer side, or `S`'s one output
/// column. An operand that is not a bare column cannot be traced, so it counts as nullable.
pub(crate) fn in_subquery_may_meet_null(
    x: &LogicalExpr,
    sub: &Subquery,
    outer: &LogicalPlan,
) -> bool {
    let x_may_be_null = match x {
        LogicalExpr::Column(column) => logical_can_be_null(outer, column),
        _ => true,
    };
    let y = &sub.subquery.schema().columns()[0];
    x_may_be_null || logical_can_be_null(&sub.subquery, y)
}

/// An `IN` or `NOT IN` below a `NOT`, an `IS [NOT] NULL`, a comparison or a function reads
/// three-valued truth, and the joins DataFusion decorrelates it into answer two-valued — a
/// mark is never NULL. Where it can meet a NULL it is refused rather than answered wrong.
pub(crate) fn refuse_nullable_in_off_the_spine(
    expr: &LogicalExpr,
    outer: &LogicalPlan,
) -> datafusion::common::Result<()> {
    let mut refused = None;
    expr.apply(|node| {
        if let LogicalExpr::InSubquery(InSubquery { expr, subquery, .. }) = node {
            if in_subquery_may_meet_null(expr, subquery, outer) {
                refused = Some(node.to_string());
                return Ok(TreeNodeRecursion::Stop);
            }
        }
        Ok(TreeNodeRecursion::Continue)
    })?;
    match refused {
        Some(what) => plan_err!(
            "an IN or NOT IN that can meet a NULL, read outside a WHERE's AND/OR spine, is \
             refused (#250): {what}"
        ),
        None => Ok(()),
    }
}
