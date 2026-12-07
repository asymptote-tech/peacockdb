//! A sort stays above a join (#322).
//!
//! `EnforceSorting` pushes a sort requirement, and the sort's `fetch`, through a
//! `HashJoinExec` or `NestedLoopJoinExec` whose output keeps its probe's order, and stops at a
//! `ProjectionExec`. An identity projection directly above each such join is that stop, and
//! `ProjectionPushdown`, which runs after, drops it or merges it into the projection above.

use std::sync::Arc;

use datafusion::common::tree_node::{Transformed, TreeNode};
use datafusion::common::{JoinType, Result};
use datafusion::config::ConfigOptions;
use datafusion::physical_expr::PhysicalExpr;
use datafusion::physical_expr::expressions::Column;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::ExecutionPlan;
use datafusion::physical_plan::joins::{HashJoinExec, NestedLoopJoinExec};
use datafusion::physical_plan::projection::ProjectionExec;

use super::JoinSortBarrier;

impl PhysicalOptimizerRule for JoinSortBarrier {
    fn optimize(
        &self,
        plan: Arc<dyn ExecutionPlan>,
        _config: &ConfigOptions,
    ) -> Result<Arc<dyn ExecutionPlan>> {
        plan.transform_up(|node| {
            if !keeps_probe_order(node.as_ref()) {
                return Ok(Transformed::no(node));
            }
            let identity = node
                .schema()
                .fields()
                .iter()
                .enumerate()
                .map(|(index, field)| {
                    let column: Arc<dyn PhysicalExpr> = Arc::new(Column::new(field.name(), index));
                    (column, field.name().clone())
                })
                .collect();
            let barrier: Arc<dyn ExecutionPlan> =
                Arc::new(ProjectionExec::try_new(identity, node)?);
            Ok(Transformed::yes(barrier))
        })
        .map(|transformed| transformed.data)
    }

    fn name(&self) -> &str {
        "join_sort_barrier"
    }

    fn schema_check(&self) -> bool {
        true
    }
}

/// The joins `EnforceSorting` pushes a sort through: those whose output keeps the probe's
/// order. Every type is listed, so a join type an upgrade adds is a compile error here.
fn keeps_probe_order(plan: &dyn ExecutionPlan) -> bool {
    let join_type = if let Some(join) = plan.as_any().downcast_ref::<HashJoinExec>() {
        join.join_type()
    } else if let Some(join) = plan.as_any().downcast_ref::<NestedLoopJoinExec>() {
        join.join_type()
    } else {
        return false;
    };
    match join_type {
        JoinType::Inner | JoinType::Right | JoinType::RightSemi | JoinType::RightAnti => true,
        JoinType::Left
        | JoinType::Full
        | JoinType::LeftSemi
        | JoinType::LeftAnti
        | JoinType::LeftMark => false,
    }
}
