//! A sort stays above a join (#322): the six pbench lines, and a `Right` join no line has, on
//! DataFusion's optimized plan, with the session's barrier and without it, at one and four
//! partitions.
//!
//! Without the barrier each line shows the fault `df-guards.md` measured: a `fetch` carried
//! below the join cuts the probe before it is matched, or a sort lands below a join whose
//! device form keeps no order. With it no `SortExec` lies below a join and the barrier's
//! identity projection is gone again.

use std::sync::Arc;

use datafusion::common::JoinType;
use datafusion::execution::SessionStateBuilder;
use datafusion::execution::context::SessionContext;
use datafusion::physical_optimizer::PhysicalOptimizerRule;
use datafusion::physical_plan::joins::{HashJoinExec, NestedLoopJoinExec};
use datafusion::physical_plan::projection::ProjectionExec;
use datafusion::physical_plan::sorts::sort::SortExec;
use datafusion::physical_plan::{ExecutionPlan, collect};

use crate::planner::JoinSortBarrier;
use crate::test_support::{data_dir_for, queries_dir_for};

async fn session(partitions: usize, barrier: bool) -> SessionContext {
    let ctx = crate::build_session_state(partitions);
    let ctx = if barrier {
        ctx
    } else {
        let state = ctx.state();
        let rules = state
            .physical_optimizers()
            .iter()
            .filter(|rule| rule.name() != JoinSortBarrier.name())
            .cloned()
            .collect();
        let state = SessionStateBuilder::new_from_existing(state)
            .with_physical_optimizer_rules(rules)
            .build();
        SessionContext::new_with_state(state)
    };
    crate::register_tables_for(ctx, &data_dir_for("pbench", "1"))
        .await
        .expect("register pbench")
}

fn line(query: &str) -> String {
    std::fs::read_to_string(queries_dir_for("pbench").join(format!("{query}.sql")))
        .unwrap_or_else(|e| panic!("{query}.sql: {e}"))
}

async fn plan_of(ctx: &SessionContext, sql: &str) -> Arc<dyn ExecutionPlan> {
    ctx.sql(sql)
        .await
        .expect("the query plans")
        .create_physical_plan()
        .await
        .expect("a physical plan")
}

async fn rows(ctx: &SessionContext, plan: Arc<dyn ExecutionPlan>) -> usize {
    collect(plan, ctx.task_ctx())
        .await
        .expect("the plan runs")
        .iter()
        .map(|batch| batch.num_rows())
        .sum()
}

fn is_join(plan: &dyn ExecutionPlan) -> bool {
    plan.as_any().is::<HashJoinExec>() || plan.as_any().is::<NestedLoopJoinExec>()
}

/// Every `SortExec` with a `HashJoinExec` or `NestedLoopJoinExec` above it, as its `fetch`.
fn sorts_below_joins(plan: &Arc<dyn ExecutionPlan>, under_join: bool) -> Vec<Option<usize>> {
    let mut found = Vec::new();
    if under_join {
        if let Some(sort) = plan.as_any().downcast_ref::<SortExec>() {
            found.push(sort.fetch());
        }
    }
    let under_join = under_join || is_join(plan.as_ref());
    for child in plan.children() {
        found.extend(sorts_below_joins(child, under_join));
    }
    found
}

/// A projection that hands its input through unchanged: what `ProjectionPushdown` removes.
fn identity_projections(plan: &Arc<dyn ExecutionPlan>) -> usize {
    let own = plan
        .as_any()
        .downcast_ref::<ProjectionExec>()
        .is_some_and(|projection| {
            projection.expr().len() == projection.input().schema().fields().len()
                && projection
                    .expr()
                    .iter()
                    .enumerate()
                    .all(|(at, (expr, alias))| {
                        expr.as_any()
                            .downcast_ref::<datafusion::physical_expr::expressions::Column>()
                            .is_some_and(|column| column.index() == at && column.name() == alias)
                    })
        });
    usize::from(own)
        + plan
            .children()
            .into_iter()
            .map(identity_projections)
            .sum::<usize>()
}

fn hash_join_types(plan: &Arc<dyn ExecutionPlan>) -> Vec<JoinType> {
    let own = plan
        .as_any()
        .downcast_ref::<HashJoinExec>()
        .map(|join| *join.join_type());
    own.into_iter()
        .chain(plan.children().into_iter().flat_map(hash_join_types))
        .collect()
}

/// What a line answers on DataFusion 45 without the barrier, at one and four partitions.
struct Fault {
    query: &'static str,
    rows: [usize; 2],
    sort_below_join: [bool; 2],
    rows_with_barrier: usize,
}

const FAULTS: &[Fault] = &[
    Fault {
        query: "topk-below-join",
        rows: [1, 5],
        sort_below_join: [true, true],
        rows_with_barrier: 10,
    },
    Fault {
        query: "topk-below-semi-join",
        rows: [1, 5],
        sort_below_join: [true, true],
        rows_with_barrier: 10,
    },
    Fault {
        query: "topk-below-anti-join",
        rows: [1, 6],
        sort_below_join: [true, true],
        rows_with_barrier: 10,
    },
    Fault {
        query: "topk-below-nl-join",
        rows: [0, 10],
        sort_below_join: [true, true],
        rows_with_barrier: 10,
    },
    Fault {
        query: "topk-over-joined-union",
        rows: [10, 10],
        sort_below_join: [true, false],
        rows_with_barrier: 10,
    },
    Fault {
        query: "sort-below-join",
        rows: [3854, 3854],
        sort_below_join: [true, true],
        rows_with_barrier: 3854,
    },
];

#[tokio::test]
async fn without_the_barrier_each_line_shows_its_fault() {
    let mut wrong = Vec::new();
    for fault in FAULTS {
        for (at, partitions) in [1, 4].into_iter().enumerate() {
            let ctx = session(partitions, false).await;
            let plan = plan_of(&ctx, &line(fault.query)).await;
            let below = !sorts_below_joins(&plan, false).is_empty();
            let answered = rows(&ctx, plan).await;
            if (answered, below) != (fault.rows[at], fault.sort_below_join[at]) {
                wrong.push(format!(
                    "{} at {partitions}: {answered} rows, sort below a join {below}; measured {} \
                     and {}",
                    fault.query, fault.rows[at], fault.sort_below_join[at]
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[tokio::test]
async fn with_the_barrier_no_sort_lies_below_a_join_and_no_identity_projection_is_left() {
    let mut wrong = Vec::new();
    for fault in FAULTS {
        for partitions in [1, 4] {
            let ctx = session(partitions, true).await;
            let plan = plan_of(&ctx, &line(fault.query)).await;
            let below = sorts_below_joins(&plan, false);
            let identities = identity_projections(&plan);
            let answered = rows(&ctx, plan).await;
            if !below.is_empty() || identities != 0 || answered != fault.rows_with_barrier {
                wrong.push(format!(
                    "{} at {partitions}: sorts below a join {below:?}, {identities} identity \
                     projections, {answered} rows of {}",
                    fault.query, fault.rows_with_barrier
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The text puts this `ORDER BY … LIMIT` below the join, and the barrier leaves it there.
#[tokio::test]
async fn a_subquerys_own_top_n_keeps_its_fetch_below_the_join() {
    let sql = "SELECT d_k, d_name, f_id, f_k FROM dim \
               JOIN (SELECT f_id, f_k FROM fact ORDER BY f_id LIMIT 100) f ON d_k = f_k";
    for partitions in [1, 4] {
        let ctx = session(partitions, true).await;
        let plan = plan_of(&ctx, sql).await;
        let below = sorts_below_joins(&plan, false);
        assert!(
            below.contains(&Some(100)),
            "at {partitions}, no sort with its fetch below the join: {below:?}"
        );
    }
}

/// Upstream check: red means only that DataFusion no longer carries a sort's `fetch` below a
/// join. A sort pushed without it still breaks a device join's order, so the barrier
/// (`planner/join_sort_barrier.rs`) goes only once `without_the_barrier_each_line_shows_its_fault`
/// also finds no sort below the join for `sort-below-join`.
#[tokio::test]
async fn datafusion_45_pushes_a_fetch_below_a_join_without_the_barrier() {
    let ctx = session(1, false).await;
    let plan = plan_of(&ctx, &line("topk-below-join")).await;
    assert_eq!(sorts_below_joins(&plan, false), vec![Some(10)]);
    assert!(rows(&ctx, plan).await < 10);
}

/// `Right` keeps its probe order too, and keeps every probe row, so the pushed top-N still
/// answers the right rows on the cpu: the fault is the sort below a join whose device form
/// keeps no order. No corpus line has it, so the query is here.
#[tokio::test]
async fn a_right_joins_sort_stays_above_it_only_with_the_barrier() {
    let sql = "SELECT d_k, d_name, f_id, f_k \
               FROM (SELECT d_k, d_name FROM dim WHERE d_id % 40 = 1) d \
               RIGHT JOIN fact ON d_k = f_k ORDER BY f_id LIMIT 10";
    for partitions in [1, 4] {
        let without = session(partitions, false).await;
        let plan = plan_of(&without, sql).await;
        assert_eq!(
            hash_join_types(&plan),
            vec![JoinType::Right],
            "at {partitions}"
        );
        assert_eq!(
            sorts_below_joins(&plan, false),
            vec![Some(10)],
            "without the barrier at {partitions}"
        );
        let with = session(partitions, true).await;
        let plan = plan_of(&with, sql).await;
        assert_eq!(
            hash_join_types(&plan),
            vec![JoinType::Right],
            "at {partitions}"
        );
        assert!(
            sorts_below_joins(&plan, false).is_empty(),
            "with at {partitions}"
        );
        assert_eq!(identity_projections(&plan), 0, "at {partitions}");
        assert_eq!(rows(&with, plan).await, 10, "at {partitions}");
    }
}
