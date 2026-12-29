//! The planning door with the optimizer's switches: what it refuses before it plans, the tree
//! it keeps while no switch changes one, `order`'s facts and its ordered tree, the fallback when
//! the optimizer or its tree fails (`optimizer-port-design.md`, section 3.2), a returned tree
//! sized again for itself, and the budget's refusal with `order` on.

use std::sync::Arc;

use datafusion::physical_plan::ExecutionPlan;

use datafusion::common::JoinType;

use crate::optimizer::{DecisionLog, Ordered};
use crate::plan::{Batching, GpuNode, GpuUnload, JoinWiring, NodeRef, PlanError};
use crate::plan::{as_node_ref, rebuild, remap_loaders, validate, wired_join};
use crate::plan_text::render_plan;
use crate::planner::{self, MIN_TARGET_BATCH_BYTES, OptimizerKnobs, PlanKnobs, PlanStatistics};
use crate::planner::{estimate, estimate_unrefused, plan_optimized, plan_with};
use crate::stats::{FooterCache, Samples, StatisticsCatalog};
use crate::test_support::testdata_root;
use crate::test_support::{MODES, Mode, ORDER_ALONE, data_dir_for, mode_named, queries_dir_for};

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
    let (_, _, log, _) =
        plan_optimized(&root, mode.knobs(), knobs(false, true, false), None).expect("a plan");
    assert_eq!(log.text(), "rules=order\nfallback error=Invalid\n");
}

/// tpch's committed exact sidecar and its samples.
fn tpch_committed() -> (StatisticsCatalog, Samples) {
    let data = data_dir_for("tpch", "1");
    let sidecar = testdata_root().join("stats/tpch.sf1.json");
    let catalog = StatisticsCatalog::open(&sidecar, &data).expect("the sidecar");
    (catalog, Samples::open_beside(&data).expect("the samples"))
}

/// Statistics over `committed` and `footers`.
fn statistics<'a>(
    committed: &'a (StatisticsCatalog, Samples),
    footers: &'a FooterCache,
) -> PlanStatistics<'a> {
    PlanStatistics {
        catalog: &committed.0,
        footers,
        samples: Some(&committed.1),
    }
}

/// tpch q2 with `order` on over the exact sidecar and the samples: one `cluster` fact per cluster,
/// both reordered as stage O orders them, the guard and the budget; and the ordered tree planned,
/// with its carried ordinals.
#[tokio::test]
async fn order_logs_q2_s_order_and_plans_the_ordered_tree() {
    let mode = &MODES[0];
    let root = tpch_query("q2", mode).await;
    let (committed, footers) = (tpch_committed(), FooterCache::new());
    let statistics = Some(statistics(&committed, &footers));
    let (tree, _, log, ordinals) =
        plan_optimized(&root, mode.knobs(), ORDER_ALONE, statistics).expect("a plan");
    assert_eq!(
        log.text(),
        "rules=order\nbudget footers=92 estimates=27\n\
         cluster id=MJ1 relations=0,1,2,3,4,5 lacks=- verdict=reordered \
         order=(((3,5),4),((0,1),2)) pairs=49\n\
         cluster id=MJ2 relations=5,6,7,8 lacks=- verdict=reordered order=(((5,6),7),8) pairs=10\n\
         guard verdict=ordered written=51003344 ordered=4332830\n"
    );
    assert!(ordinals.is_some(), "the ordered tree runs");
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    assert_ne!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
}

/// The `asked` facts `optimize` writes, one per set asked and not counted, and the ones
/// `analyze --asked` reads back: tpch q5's set walls its cluster, which keeps its written order,
/// and q7's set leaves its cluster reordered.
#[tokio::test]
async fn order_logs_the_sets_q5_and_q7_ask() {
    let mode = &MODES[0];
    let committed = tpch_committed();
    let set =
        |table: &str, columns: [&str; 2]| (table.to_string(), columns.map(str::to_string).to_vec());
    for (query, asked, cluster, wanted) in [
        (
            "q5",
            "asked cluster=MJ1 table=lineitem columns=l_orderkey,l_suppkey",
            "cluster id=MJ1 relations=0,1,2,3,4,5 lacks=lineitem(l_orderkey,l_suppkey) \
             verdict=walled order=(0,(1,(2,((3,4),5)))) pairs=68",
            set("lineitem", ["l_orderkey", "l_suppkey"]),
        ),
        (
            "q7",
            "asked cluster=MJ1 table=orders columns=o_orderkey,o_custkey",
            "cluster id=MJ1 relations=0,1,2,3,4,5 lacks=- verdict=reordered \
             order=(((0,2),5),((1,3),4)) pairs=35",
            set("orders", ["o_orderkey", "o_custkey"]),
        ),
    ] {
        let root = tpch_query(query, mode).await;
        let footers = FooterCache::new();
        let statistics = Some(statistics(&committed, &footers));
        let (_, _, log, _) =
            plan_optimized(&root, mode.knobs(), ORDER_ALONE, statistics).expect("a plan");
        let text = log.text();
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines.contains(&asked), "{query}:\n{text}");
        assert!(lines.contains(&cluster), "{query}:\n{text}");
        let read = DecisionLog::parse(&text).expect("the log reads back");
        assert_eq!(read.asked(), Ok(vec![wanted]), "{query}");
    }
}

/// tpch q3's one cluster is `kept`, so with `order` on it plans the tree `planner::plan` plans,
/// byte for byte, and no carried ordinals. At `tp4-sized` the seed is sized without the budget's
/// refusal, and where it fits the model is the one the refusal gives.
#[tokio::test]
async fn order_plans_q3_s_kept_cluster_as_written() {
    for mode in [mode_named("tp1_single"), mode_named("tp4_sized")] {
        let root = tpch_query("q3", mode).await;
        let (committed, footers) = (tpch_committed(), FooterCache::new());
        let statistics = Some(statistics(&committed, &footers));
        let (tree, model, log, ordinals) =
            plan_optimized(&root, mode.knobs(), ORDER_ALONE, statistics).expect("a plan");
        assert!(log.text().contains("verdict=kept"), "{}", log.text());
        assert!(ordinals.is_none(), "the written tree runs");
        let (written, written_model) =
            planner::plan(&root, mode.knobs()).expect("the written plan");
        assert_eq!(
            format!("{tree:#?}"),
            format!("{written:#?}"),
            "{}",
            mode.name
        );
        assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
        assert_eq!(model, written_model, "{}", mode.name);
        let budget = mode.knobs().budget;
        assert_eq!(
            estimate_unrefused(written.as_ref(), budget).expect("a model"),
            estimate(written.as_ref(), budget).expect("a model"),
            "{}",
            mode.name
        );
    }
}

/// With every switch off the optimizer keeps the written tree at every mode, the budgeted one
/// included, and its log is the header alone.
#[tokio::test]
async fn every_switch_off_plans_the_written_tree_and_logs_only_its_header() {
    for mode in &MODES {
        let root = physical(Q, mode).await;
        let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
        let (tree, _, log, _) =
            plan_optimized(&root, mode.knobs(), OptimizerKnobs::default(), None)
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
        let (tree, _, log, _) =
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
            Ok(Some(Ordered::planted(Box::new(GpuUnload::new(
                other, None,
            )))))
        };
        let (tree, _, log, _) =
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

/// With `order` on, an ordered tree `checked` refuses falls back after `optimize` returns: the
/// order's facts stay, `fallback error=Invalid` joins them, and the written tree plans with no
/// carried ordinals.
#[tokio::test]
async fn with_order_on_a_refused_ordered_tree_keeps_its_facts_and_plans_the_written_tree() {
    let mode = &MODES[0];
    let root = physical(Q, mode).await;
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    let invalid = |seed: &dyn GpuNode, _: OptimizerKnobs, log: &mut DecisionLog| {
        log.record(crate::optimizer::Fact::guard(false, 7, 5));
        let unloaded = Box::new(GpuUnload::new(swapped_as(seed, true), None));
        Ok(Some(Ordered::planted(unloaded)))
    };
    let (tree, _, log, ordinals) =
        plan_with(&root, mode.knobs(), ORDER_ALONE, invalid).expect("a plan");
    assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
    assert_eq!(
        log.text(),
        "rules=order\nfallback error=Invalid\nguard verdict=ordered written=7 ordered=5\n"
    );
    assert!(ordinals.is_none(), "the written tree runs");
}

/// A tree the optimizer returns and `checked` accepts is the one planned.
#[tokio::test]
async fn a_tree_the_optimizer_returns_is_planned() {
    let (single, four) = (&MODES[0], &MODES[2]);
    let root = physical(Q, single).await;
    let (other, _) = planner::plan(&physical(Q, four).await, four.knobs()).expect("the tp4 plan");
    let expected = render_plan(other.as_ref());
    let replaced = move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
        Ok(Some(Ordered::planted(other)))
    };
    let (tree, _, log, _) =
        plan_with(&root, single.knobs(), OptimizerKnobs::default(), replaced).expect("a plan");
    assert_eq!(render_plan(tree.as_ref()), expected);
    assert_eq!(log.text(), "rules=none\n");
}

/// `node` and everything below it, rebuilt: a stand-in returns a tree of its own.
fn copied(node: &dyn GpuNode) -> Box<dyn GpuNode> {
    rebuild(node, node.children().into_iter().map(copied).collect())
}

/// `node` with its first hash join in pre-order wired again, sides exchanged by
/// `JoinWiring::swapped`: the join order a stand-in optimizer chose. Where `bare`, the old build
/// side probes without its `GpuCoalesceAllBatches`, so what it held for certain is streamed.
fn swapped_first_join(node: &dyn GpuNode, done: &mut bool, bare: bool) -> Box<dyn GpuNode> {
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
        let probing = match (bare, as_node_ref(build)) {
            (true, NodeRef::CoalesceAllBatches(_)) => build.children()[0],
            _ => build,
        };
        return wired_join(copied(probe), copied(probing), swapped).expect("wired");
    }
    let children = node
        .children()
        .into_iter()
        .map(|child| swapped_first_join(child, done, bare))
        .collect();
    rebuild(node, children)
}

fn swapped(tree: &dyn GpuNode) -> Box<dyn GpuNode> {
    swapped_as(tree, false)
}

fn swapped_as(tree: &dyn GpuNode, bare: bool) -> Box<dyn GpuNode> {
    let mut done = false;
    let swapped = swapped_first_join(tree, &mut done, bare);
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

    let stand_in = move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
        Ok(Some(Ordered::planted(returned)))
    };
    let (tree, _, log, _) =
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

    let stand_in = move |_: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
        Ok(Some(Ordered::planted(returned)))
    };
    let (tree, _, log, _) =
        plan_with(&root, knobs, OptimizerKnobs::default(), stand_in).expect("a plan");
    assert_eq!(render_plan(tree.as_ref()), render_plan(written.as_ref()));
    assert_eq!(log.text(), "rules=none\nfallback error=Invalid\n");
}

/// tpch `hash-join` at `tp4-sized` holds 39 MB for certain, over a budget of 32 MiB. With `order`
/// on the seed is sized without the refusal, every load at `MIN_TARGET_BATCH_BYTES` or its bytes;
/// with no ordered tree `checked` takes the seed, and the budget refuses the query.
#[tokio::test]
async fn with_order_on_a_seed_the_budget_refuses_is_sized_and_then_refused() {
    let mode = mode_named("tp4_sized");
    let knobs = PlanKnobs {
        budget: 32 * 1024 * 1024,
        ..mode.knobs()
    };
    let root = tpch_query("hash-join", mode).await;
    let mut targets = Vec::new();
    let reading = |seed: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
        loads(seed, &mut targets);
        Ok(None)
    };
    match plan_with(&root, knobs, ORDER_ALONE, reading) {
        Err(PlanError::Invalid(what)) => assert!(what.contains("no batch size"), "{what}"),
        Err(other) => panic!("refused as {other:?}"),
        Ok(_) => panic!("planned"),
    }
    assert!(!targets.is_empty(), "the seed has loads");
    for (target, bytes) in targets {
        assert_eq!(target, MIN_TARGET_BATCH_BYTES.min(bytes.max(1)));
    }
}

/// Each load's batch target and its bytes, in pre-order.
fn loads(node: &dyn GpuNode, into: &mut Vec<(u64, u64)>) {
    if let NodeRef::LoadParquet(load) = as_node_ref(node) {
        let Batching::Sized { target_batch_bytes } = load.batching else {
            panic!("a budgeted load is sized: {:?}", load.batching)
        };
        into.push((target_batch_bytes as u64, load.bytes()));
    }
    for child in node.children() {
        loads(child, into);
    }
}

/// A dimension scan joined to an aggregate: its build over the scan holds certain rows, and a build
/// of the aggregate does not. No tpch query's first join swapped holds fewer certain bytes.
const SCAN_AND_AGGREGATE: &str = "select c_name, o.cnt from customer join (select o_custkey, \
                                  count(*) as cnt from orders group by o_custkey) o \
                                  on c_custkey = o.o_custkey";

/// The certain bytes of [`SCAN_AND_AGGREGATE`] at `tp4-sized` written and with its first join
/// swapped bare, and a budget between them: the swap holds fewer.
async fn swap_under_the_budget() -> (Arc<dyn ExecutionPlan>, PlanKnobs, u64, u64) {
    let mode = mode_named("tp4_sized");
    let root = physical(SCAN_AND_AGGREGATE, mode).await;
    let (written, _) = planner::plan(&root, mode.knobs()).expect("the written plan");
    let certain = |tree: &dyn GpuNode| {
        estimate_unrefused(tree, mode.knobs().budget)
            .expect("a model")
            .certain_accumulator_bytes
    };
    let (written_bytes, swapped_bytes) = (
        certain(written.as_ref()),
        certain(swapped_as(written.as_ref(), true).as_ref()),
    );
    assert!(
        swapped_bytes < written_bytes,
        "the swap holds {swapped_bytes} bytes, the written tree {written_bytes}"
    );
    let knobs = PlanKnobs {
        budget: swapped_bytes + (written_bytes - swapped_bytes) / 2,
        ..mode.knobs()
    };
    (root, knobs, written_bytes, swapped_bytes)
}

/// A planted ordered tree runs where the budget refuses the written tree, and the log says
/// `refused plan=written`. [`SCAN_AND_AGGREGATE`] at `tp4-sized` holds 2,700,000 bytes for certain
/// as written, customer's build, and 0 with its first join swapped bare; the budget is their
/// midpoint.
#[tokio::test]
async fn an_ordered_tree_runs_where_the_budget_refuses_the_written_tree() {
    let (root, knobs, _, _) = swap_under_the_budget().await;
    let planting = |seed: &dyn GpuNode, _: OptimizerKnobs, _: &mut DecisionLog| {
        Ok(Some(Ordered::planted(swapped_as(seed, true))))
    };
    let (tree, _, log, ordinals) = plan_with(&root, knobs, ORDER_ALONE, planting).expect("a plan");
    assert_eq!(log.text(), "rules=order\nrefused plan=written\n");
    assert!(ordinals.is_some(), "the ordered tree runs");
    let written = planner::plan(
        &root,
        PlanKnobs {
            budget: u64::MAX,
            ..knobs
        },
    )
    .expect("written");
    assert_ne!(render_plan(tree.as_ref()), render_plan(written.0.as_ref()));
}

/// The same tree marked dearer: the budget refuses the written tree, so the ordered tree runs
/// and the log holds the planted guard and `refused plan=written`. At a budget both trees reach,
/// the query refuses with the written tree's error. The figures are those of
/// [`an_ordered_tree_runs_where_the_budget_refuses_the_written_tree`].
#[tokio::test]
async fn a_dearer_ordered_tree_runs_where_the_budget_refuses_the_written_tree() {
    let (root, knobs, written_bytes, swapped_bytes) = swap_under_the_budget().await;
    let dearer = |seed: &dyn GpuNode, _: OptimizerKnobs, log: &mut DecisionLog| {
        log.record(crate::optimizer::Fact::guard(true, 1, 2));
        Ok(Some(Ordered {
            dearer: true,
            ..Ordered::planted(swapped_as(seed, true))
        }))
    };
    let (_, _, log, ordinals) = plan_with(&root, knobs, ORDER_ALONE, dearer).expect("a plan");
    assert_eq!(
        log.text(),
        "rules=order\nguard verdict=written written=1 ordered=2\nrefused plan=written\n"
    );
    assert!(ordinals.is_some(), "the ordered tree runs");

    let both = PlanKnobs {
        budget: swapped_bytes,
        ..knobs
    };
    match plan_with(&root, both, ORDER_ALONE, dearer) {
        Err(PlanError::Invalid(what)) => {
            assert!(what.contains(&format!("({written_bytes} bytes)")), "{what}")
        }
        Err(other) => panic!("refused as {other:?}"),
        Ok(_) => panic!("planned"),
    }
}
