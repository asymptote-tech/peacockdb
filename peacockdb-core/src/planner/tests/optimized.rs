//! The planning door with the optimizer's switches: what it refuses before it plans, the tree
//! it keeps while no rule is written, and the fallback when the optimizer or its tree fails
//! (`optimizer-port-design.md`, section 3.2).

use std::sync::Arc;

use datafusion::physical_plan::ExecutionPlan;

use crate::optimizer::DecisionLog;
use crate::plan::{GpuNode, GpuUnload, PlanError};
use crate::plan_text::render_plan;
use crate::planner::{self, OptimizerKnobs, plan_optimized, plan_with};
use crate::test_support::{MODES, Mode, data_dir_for};

/// tpch `sql`'s physical plan at `mode`'s partitions.
async fn physical(sql: &str, mode: &Mode) -> Arc<dyn ExecutionPlan> {
    let ctx = crate::register_tables_for(
        crate::build_session_state(mode.target_partitions),
        &data_dir_for("tpch", "1"),
    )
    .await
    .expect("register the tables");
    ctx.sql(sql)
        .await
        .expect("DataFusion plans it")
        .create_physical_plan()
        .await
        .expect("a physical plan")
}

const Q: &str = "select l_returnflag, count(*) from lineitem join orders on l_orderkey = \
                 o_orderkey group by l_returnflag";

fn knobs(filters: bool, order: bool, probe_first: bool) -> OptimizerKnobs {
    OptimizerKnobs {
        filters,
        order,
        probe_first,
        replan: false,
    }
}

/// `probe_first` reads what `order` and `filters` make, so without them it is refused by name,
/// as an error the caller gets rather than a fallback to the written tree.
#[tokio::test]
async fn probe_first_without_order_and_filters_is_refused_naming_them() {
    let mode = &MODES[0];
    let root = physical(Q, mode).await;
    for (asked, missing) in [
        (knobs(false, false, true), "order, filters"),
        (knobs(true, false, true), "order"),
        (knobs(false, true, true), "filters"),
    ] {
        match plan_optimized(&root, mode.knobs(), asked, None) {
            Err(PlanError::Invalid(said)) => assert!(
                said.contains(&format!("probe_first needs {missing}")),
                "{asked:?}: {said}"
            ),
            Err(other) => panic!("{asked:?}: refused as {other:?}"),
            Ok(_) => panic!("{asked:?}: planned"),
        }
    }
    plan_optimized(&root, mode.knobs(), knobs(true, true, true), None)
        .expect("probe_first with both is a plan");
}

/// `order` does not need `filters`: a reordered plan is a plan without them.
#[tokio::test]
async fn order_without_filters_plans() {
    let mode = &MODES[0];
    let root = physical(Q, mode).await;
    let (_, _, log) =
        plan_optimized(&root, mode.knobs(), knobs(false, true, false), None).expect("a plan");
    assert_eq!(log.text(), "rules=order\n");
}

/// With every switch off the optimizer keeps the written tree at every mode, the budgeted one
/// included, and its log is the header alone.
#[tokio::test]
async fn every_switch_off_plans_the_written_tree_and_logs_only_its_header() {
    for mode in &MODES {
        let root = physical(Q, mode).await;
        let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
        let (tree, _, log) = plan_optimized(&root, mode.knobs(), OptimizerKnobs::default(), None)
            .expect("the optimized plan");
        assert_eq!(
            render_plan(tree.as_ref()),
            render_plan(written.as_ref()),
            "{}",
            mode.name
        );
        assert_eq!(log.text(), "rules=none\n", "{}", mode.name);
    }
}

/// The optimizer's own error: the written tree runs, and the log names the error's variant.
#[tokio::test]
async fn an_optimizer_that_errs_falls_back_to_the_written_tree() {
    for mode in &MODES {
        let root = physical(Q, mode).await;
        let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
        let erring = |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
            Err(PlanError::Unsupported("a planted refusal".to_string()))
        };
        let (tree, _, log) =
            plan_with(&root, mode.knobs(), OptimizerKnobs::default(), erring).expect("a plan");
        assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
        assert_eq!(
            log.text(),
            "rules=none\nfallback error=Unsupported\n",
            "{}",
            mode.name
        );
    }
}

/// A tree `validate` refuses — a sink under a sink — is never planned: the written tree runs,
/// and the log names the refusal's variant.
#[tokio::test]
async fn a_tree_validation_refuses_falls_back_to_the_written_tree() {
    for mode in &MODES {
        let root = physical(Q, mode).await;
        let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
        let (other, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
        let invalid = move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
            Ok(Some(
                Box::new(GpuUnload::new(other, None)) as Box<dyn GpuNode>
            ))
        };
        let (tree, _, log) =
            plan_with(&root, mode.knobs(), OptimizerKnobs::default(), invalid).expect("a plan");
        assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
        assert_eq!(
            log.text(),
            "rules=none\nfallback error=Invalid\n",
            "{}",
            mode.name
        );
    }
}

/// A tree the optimizer returns and `checked` accepts is the one planned.
#[tokio::test]
async fn a_tree_the_optimizer_returns_is_planned() {
    let (single, four) = (&MODES[0], &MODES[2]);
    let root = physical(Q, single).await;
    let (other, _) = planner::plan(&physical(Q, four).await, four.knobs()).expect("the tp4 plan");
    let expected = render_plan(other.as_ref());
    let replaced = move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| Ok(Some(other));
    let (tree, _, log) =
        plan_with(&root, single.knobs(), OptimizerKnobs::default(), replaced).expect("a plan");
    assert_eq!(render_plan(tree.as_ref()), expected);
    assert_eq!(log.text(), "rules=none\n");
}
