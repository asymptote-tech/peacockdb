//! The planning door with the optimizer's switches: what it refuses before it plans, the tree
//! it keeps while no switch changes one, `order`'s cluster facts, the fallback when the optimizer
//! or its tree fails (`optimizer-port-design.md`, section 3.2), and a returned tree sized again
//! for itself.

use std::sync::Arc;

use datafusion::physical_plan::ExecutionPlan;

use datafusion::common::JoinType;

use crate::optimizer::DecisionLog;
use crate::plan::{GpuNode, GpuUnload, JoinWiring, NodeRef, PlanError};
use crate::plan::{as_node_ref, rebuild, remap_loaders, validate, wired_join};
use crate::plan_text::render_plan;
use crate::planner::{self, OptimizerKnobs, PlanKnobs, PlanStatistics, estimate};
use crate::planner::{plan_optimized, plan_with};
use crate::stats::{FooterCache, StatisticsCatalog};
use crate::test_support::{MODES, Mode, data_dir_for, mode_named, queries_dir_for, testdata_root};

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

/// `order` does not need `filters`: without them it still plans. With no statistics to read it
/// falls back to the written tree.
#[tokio::test]
async fn order_without_filters_plans() {
    let mode = &MODES[0];
    let root = physical(Q, mode).await;
    let (_, _, log) =
        plan_optimized(&root, mode.knobs(), knobs(false, true, false), None).expect("a plan");
    assert_eq!(log.text(), "rules=order\nfallback error=Invalid\n");
}

/// tpch q2 with `order` on over the exact sidecar: one `cluster` fact per cluster, and the
/// written tree planned.
#[tokio::test]
async fn order_logs_q2_s_clusters_and_plans_the_written_tree() {
    let mode = &MODES[0];
    let sql = std::fs::read_to_string(queries_dir_for("tpch").join("q2.sql")).expect("q2");
    let root = physical(&sql, mode).await;
    let data = data_dir_for("tpch", "1");
    let sidecar = testdata_root().join("stats/tpch.sf1.json");
    let catalog = StatisticsCatalog::open(&sidecar, &data).expect("the sidecar");
    let footers = FooterCache::new();
    let statistics = PlanStatistics {
        catalog: &catalog,
        footers: &footers,
        samples: None,
    };
    let (tree, _, log) = plan_optimized(
        &root,
        mode.knobs(),
        knobs(false, true, false),
        Some(statistics),
    )
    .expect("a plan");
    assert_eq!(
        log.text(),
        "rules=order\ncluster id=MJ1 relations=0,1,2,3,4,5 lacks=-\n\
         cluster id=MJ2 relations=5,6,7,8 lacks=-\n"
    );
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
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

/// `node` and everything below it, rebuilt: a stand-in returns a tree of its own.
fn copied(node: &dyn GpuNode) -> Box<dyn GpuNode> {
    rebuild(node, node.children().into_iter().map(copied).collect())
}

/// `node` with its first hash join in pre-order wired again, sides exchanged by
/// `JoinWiring::swapped`: the join order a stand-in optimizer chose.
fn swapped_first_join(node: &dyn GpuNode, done: &mut bool) -> Box<dyn GpuNode> {
    if let (false, NodeRef::Join(join)) = (*done, as_node_ref(node))
        && join.join_type != JoinType::LeftMark
    {
        *done = true;
        let [build, probe] = node.children()[..] else {
            unreachable!("a join has two sides")
        };
        let width =
            |side: &dyn GpuNode| side.kind().schema().expect("a side").fields.fields().len();
        let wiring = JoinWiring {
            join_type: join.join_type,
            keys: join.keys.clone(),
            residual: join
                .filter
                .clone()
                .map(|filter| (filter, join.filter_columns.clone())),
            null_equals_null: join.null_equals_null,
            projection: join.projection.clone(),
        };
        let swapped = wiring
            .swapped(width(build), width(probe))
            .expect("a mirror");
        return wired_join(copied(probe), copied(build), swapped).expect("wired");
    }
    let children = node
        .children()
        .into_iter()
        .map(|child| swapped_first_join(child, done))
        .collect();
    rebuild(node, children)
}

fn swapped(tree: &dyn GpuNode) -> Box<dyn GpuNode> {
    let mut done = false;
    let swapped = swapped_first_join(tree, &mut done);
    assert!(done, "the tree has a hash join to swap");
    swapped
}

/// Every loader's mapping, in post-order.
fn mappings(node: &dyn GpuNode, into: &mut Vec<Vec<Vec<Vec<u32>>>>) {
    for child in node.children() {
        mappings(child, into);
    }
    if let NodeRef::LoadParquet(load) = as_node_ref(node) {
        into.push(load.partition_groups.clone());
    }
}

async fn tpch_query(name: &str, mode: &Mode) -> Arc<dyn ExecutionPlan> {
    let path = queries_dir_for("tpch").join(format!("{name}.sql"));
    physical(&std::fs::read_to_string(path).expect("the query"), mode).await
}

/// In the budgeted arm the optimizer's tree is sized for itself: estimated, and its loaders
/// mapped again at the targets it solved for, before the rest of the checks. q21's first join
/// swapped is a tree whose targets move a loader's mapping; most swaps move none, since a
/// target is a power of two capped at the source's bytes.
#[tokio::test]
async fn a_tree_the_optimizer_returns_is_sized_for_itself() {
    let mode = mode_named("tp4_sized");
    let root = tpch_query("q21", mode).await;
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    let returned = swapped(written.as_ref());

    validate(returned.as_ref()).expect("the swapped tree validates");
    let targets: Vec<u64> = estimate(returned.as_ref(), mode.knobs().budget)
        .expect("its estimate")
        .sources
        .iter()
        .map(|source| source.target_batch_bytes)
        .collect();
    let expected = remap_loaders(returned.as_ref(), &targets).expect("remapped");
    let (mut at_written, mut at_own) = (Vec::new(), Vec::new());
    mappings(returned.as_ref(), &mut at_written);
    mappings(expected.as_ref(), &mut at_own);
    assert_ne!(
        at_written, at_own,
        "no loader's mapping moves, so this query no longer shows the sizing"
    );

    let stand_in =
        move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| Ok(Some(returned));
    let (tree, _, log) =
        plan_with(&root, mode.knobs(), OptimizerKnobs::default(), stand_in).expect("a plan");
    assert_eq!(format!("{tree:#?}"), format!("{expected:#?}"));
    assert_eq!(render_plan(tree.as_ref()), render_plan(expected.as_ref()));
    assert_eq!(log.text(), "rules=none\n");
}

/// A returned tree the estimate refuses when it is sized for itself: the written tree runs,
/// and the log names the error. tpch's `hash-join` holds 39 MB for certain as written and
/// 195 MB with its sides swapped, so a budget between the two refuses the swap alone.
#[tokio::test]
async fn a_tree_its_own_estimate_refuses_falls_back_to_the_written_tree() {
    let mode = mode_named("tp4_sized");
    let knobs = PlanKnobs {
        budget: 128 * 1024 * 1024,
        ..mode.knobs()
    };
    let root = tpch_query("hash-join", mode).await;
    let (written, _) = planner::plan(&root, knobs).expect("the written plan fits");
    let returned = swapped(written.as_ref());
    match estimate(returned.as_ref(), knobs.budget) {
        Err(PlanError::Invalid(what)) => assert!(what.contains("no batch size"), "{what}"),
        other => panic!("the swapped tree's estimate: {other:?}"),
    }

    let stand_in =
        move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| Ok(Some(returned));
    let (tree, _, log) =
        plan_with(&root, knobs, OptimizerKnobs::default(), stand_in).expect("a plan");
    assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
    assert_eq!(log.text(), "rules=none\nfallback error=Invalid\n");
}
