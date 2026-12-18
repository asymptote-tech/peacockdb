//! One test per node kind, per expression kind and per planner rule, each from the
//! smallest plan that shows it. The corpus goldens are a regression net over whole plans
//! and a different question from whether a rule is right.

use std::sync::Arc;

use datafusion::arrow::datatypes::DataType;
use datafusion::logical_expr::Aggregate;
use datafusion::physical_plan::ExecutionPlan;

use super::Translator;
use crate::plan::AggregateBody;
use crate::plan::Batching;
use crate::plan::KeyDistribution;
use crate::plan::PlanAgg;
use crate::plan::PlanError;
use crate::plan::{BinaryOp, Expr};
use crate::plan::{GpuNode, RowInterval};
use crate::plan::{NodeRef, as_node_ref};

/// Plain DataFusion planning at tp1 over the committed minimal dataset — the engine
/// translates the physical plan rather than annotating it, so no GPU rule runs.
async fn plan_at(sql: &str, target_partitions: usize) -> Arc<dyn ExecutionPlan> {
    let data = crate::test_support::testdata_minimal_dir();
    let ctx = crate::register_tables_for(crate::build_session_state(target_partitions), &data)
        .await
        .expect("register the minimal tables");
    ctx.sql(sql)
        .await
        .expect("plan the query")
        .create_physical_plan()
        .await
        .expect("physical plan")
}

async fn plan(sql: &str) -> Arc<dyn ExecutionPlan> {
    plan_at(sql, 1).await
}

async fn translated(sql: &str) -> Box<dyn GpuNode> {
    Translator::new(1, Batching::Off)
        .translate(&plan(sql).await)
        .expect("translate the plan")
}

/// tp4 with batching on, which is what makes the small-table threshold bite.
async fn translated_at_tp4(sql: &str, small_table_bytes: u64) -> Box<dyn GpuNode> {
    translate_at_tp4(&plan_at(sql, 4).await, small_table_bytes)
}

/// The same knobs over a plan rather than a query, for the shapes no sql reaches.
fn translate_at_tp4(plan: &Arc<dyn ExecutionPlan>, small_table_bytes: u64) -> Box<dyn GpuNode> {
    Translator::new(
        4,
        Batching::Sized {
            target_batch_bytes: 1 << 20,
        },
    )
    .with_small_table_bytes(small_table_bytes)
    .translate(plan)
    .expect("translate the plan")
}

async fn refused(sql: &str) -> PlanError {
    Translator::new(1, Batching::Off)
        .translate(&plan(sql).await)
        .expect_err("this shape should not plan")
}

fn name_of(node: &dyn GpuNode) -> &'static str {
    match as_node_ref(node) {
        NodeRef::LoadParquet(_) => "LoadParquet",
        NodeRef::Empty(_) => "Empty",
        NodeRef::Filter(_) => "Filter",
        NodeRef::Project(_) => "Project",
        NodeRef::Sort(_) => "Sort",
        NodeRef::CoalesceAllBatches(_) => "CoalesceAllBatches",
        NodeRef::AccumulateBatchesAndSort(_) => "AccumulateBatchesAndSort",
        NodeRef::Limit(_) => "Limit",
        NodeRef::Aggregate(_) => "Aggregate",
        NodeRef::AggregateBatches(_) => "AggregateBatches",
        NodeRef::Join(_) => "Join",
        NodeRef::CrossJoin(_) => "CrossJoin",
        NodeRef::NestedLoopJoin(_) => "NestedLoopJoin",
        NodeRef::MergePartitions(_) => "MergePartitions",
        NodeRef::EmitPartitions(_) => "EmitPartitions",
        NodeRef::MergeSortedPartitions(_) => "MergeSortedPartitions",
        NodeRef::Union(_) => "Union",
        NodeRef::Interleave(_) => "Interleave",
        NodeRef::HoldBuffer(_) => "HoldBuffer",
        NodeRef::Unload(_) => "Unload",
    }
}

/// The tree as `Parent(Child, Child)` — enough to assert which nodes were emitted and
/// where, without standing in for the plan renderer.
fn shape(node: &dyn GpuNode) -> String {
    let children = node.children();
    if children.is_empty() {
        return name_of(node).to_string();
    }
    let inner: Vec<String> = children.iter().map(|c| shape(*c)).collect();
    format!("{}({})", name_of(node), inner.join(", "))
}

fn descend(root: &dyn GpuNode, depth: usize) -> &dyn GpuNode {
    let mut node = root;
    for _ in 0..depth {
        node = node.children()[0];
    }
    node
}

/// The topmost node the predicate accepts, parents before children.
fn find<'a>(
    root: &'a dyn GpuNode,
    accept: &dyn Fn(&dyn GpuNode) -> bool,
) -> Option<&'a dyn GpuNode> {
    if accept(root) {
        return Some(root);
    }
    root.children()
        .into_iter()
        .find_map(|child| find(child, accept))
}

fn validate_all(node: &dyn GpuNode) {
    node.validate_schemas_and_partitions()
        .unwrap_or_else(|e| panic!("{} failed its own validation: {e}", name_of(node)));
    for child in node.children() {
        validate_all(child);
    }
}

#[tokio::test]
async fn a_scan_becomes_a_loader_carrying_the_partitioners_mapping() {
    let tree = translated("SELECT * FROM nation").await;
    assert_eq!(shape(tree.as_ref()), "Unload(LoadParquet)");

    let NodeRef::LoadParquet(load) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected a loader");
    };
    assert_eq!(load.table, "nation");
    // One lane at tp1, one batch per lane with batching off, whole row groups inside.
    assert_eq!(load.partition_groups, vec![vec![vec![0]]]);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_filter_becomes_one_node_and_keeps_its_predicate() {
    let tree = translated("SELECT * FROM nation WHERE n_regionkey > 1").await;
    // The CoalesceBatchesExec DataFusion puts above the filter leaves no node: its
    // target says nothing about the batches a lane will hold in the engine.
    assert_eq!(shape(tree.as_ref()), "Unload(Filter(LoadParquet))");

    let NodeRef::Filter(filter) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected a filter");
    };
    assert!(matches!(filter.predicate, Expr::Binary { .. }));
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_projection_becomes_one_node_per_output_column() {
    let tree = translated("SELECT n_regionkey + 1 AS shifted FROM nation").await;
    assert_eq!(shape(tree.as_ref()), "Unload(Project(LoadParquet))");

    let NodeRef::Project(project) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected a project");
    };
    assert_eq!(project.exprs.len(), 1);
    assert_eq!(project.exprs[0].name, "shifted");
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_sort_becomes_a_per_batch_sort_under_an_accumulator() {
    let tree = translated("SELECT * FROM nation ORDER BY n_name").await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(AccumulateBatchesAndSort(Sort(LoadParquet)))"
    );
    // Sorting each batch leaves them individually ordered and collectively not; the
    // accumulator is what makes the stream sorted.
    let accumulated = descend(tree.as_ref(), 1);
    assert!(accumulated.kind().layout().unwrap().is_stream_sorted());
    assert!(
        !descend(tree.as_ref(), 2)
            .kind()
            .layout()
            .unwrap()
            .is_stream_sorted()
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_top_n_replicates_its_fetch_onto_every_stage() {
    let tree = translated("SELECT * FROM nation ORDER BY n_name LIMIT 3").await;
    let NodeRef::AccumulateBatchesAndSort(accumulator) = as_node_ref(descend(tree.as_ref(), 1))
    else {
        panic!("expected the accumulator");
    };
    let NodeRef::Sort(sort) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected the per-batch sort");
    };
    // Each stage holds at most n rows per live batch instead of its whole input.
    assert_eq!((sort.fetch, accumulator.fetch), (Some(3), Some(3)));
    assert_eq!(sort.keys.len(), 1);
}

#[tokio::test]
async fn a_root_adjacent_limit_is_not_a_node_at_all() {
    let tree = translated("SELECT * FROM nation LIMIT 3 OFFSET 2").await;
    assert_eq!(shape(tree.as_ref()), "Unload(LoadParquet)");
    // The interval rides the boundary crossing, so the skip prefix never moves.
    assert_eq!(
        tree.row_interval(),
        Some(RowInterval {
            skip: 2,
            fetch: Some(3)
        })
    );
}

#[tokio::test]
async fn a_mid_plan_limit_is_a_node_over_a_one_lane_stream() {
    let tree =
        translated("SELECT count(*) FROM (SELECT * FROM nation WHERE n_regionkey > 1 LIMIT 3) t")
            .await;
    // DataFusion's limit pushdown parks this one on a CoalesceBatchesExec as a
    // fetch, so a translation that merely drops that node counts every row.
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(AggregateBatches(Aggregate(Project(Limit(Filter(LoadParquet))))))"
    );
    assert_eq!(
        descend(tree.as_ref(), 4).row_interval(),
        Some(RowInterval {
            skip: 0,
            fetch: Some(3)
        })
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_mid_plan_limit_over_several_lanes_gets_a_merge_beneath_it() {
    use datafusion::physical_expr::PhysicalExpr;
    use datafusion::physical_plan::ExecutionPlanProperties;
    use datafusion::physical_plan::filter::FilterExec;
    use datafusion::physical_plan::limit::GlobalLimitExec;

    // Hand-built because the sql that reaches this branch also hits #166: a fetch-carrying
    // CoalesceBatchesExec keeps its input's lanes and lowers here too, but only ever with
    // skip=0, and the query that pinned that shape was reshaped away. The branch is live.
    let plan = plan_at("SELECT * FROM customer WHERE c_nationkey > 1", 4).await;
    assert!(
        plan.output_partitioning().partition_count() > 1,
        "the input has to be the multi-lane one, or the branch under test is not reached"
    );
    // Its own predicate, so the filter above the limit reads the same schema the limit
    // hands it. DataFusion parks a CoalesceBatchesExec above the filter at tp4, so the
    // node is found rather than assumed.
    fn predicate_of(plan: &Arc<dyn ExecutionPlan>) -> Option<Arc<dyn PhysicalExpr>> {
        if let Some(filter) = plan.as_any().downcast_ref::<FilterExec>() {
            return Some(filter.predicate().clone());
        }
        plan.children().into_iter().find_map(predicate_of)
    }
    let predicate = predicate_of(&plan).expect("the tp4 plan filters");
    let over_four_lanes: Arc<dyn ExecutionPlan> = Arc::new(GlobalLimitExec::new(plan, 2, Some(5)));
    // A real consumer above it, and not one that vanishes: the interval is mid-plan only
    // when something above it goes on reading, and this is also what makes the tree
    // canonical — the planner refuses a limit whose only parent is the sink.
    let root: Arc<dyn ExecutionPlan> =
        Arc::new(FilterExec::try_new(predicate, over_four_lanes).expect("a filter over the limit"));

    let tree = translate_at_tp4(&root, 0);
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Filter(Limit(MergePartitions(Filter(LoadParquet)))))"
    );
    assert_eq!(
        descend(tree.as_ref(), 3).kind().layout().unwrap().n,
        1,
        "the merge is what makes the interval name rows at all"
    );
    assert_eq!(
        descend(tree.as_ref(), 4).kind().layout().unwrap().n,
        4,
        "and it merges four lanes, not one"
    );
    assert_eq!(
        descend(tree.as_ref(), 2).row_interval(),
        Some(RowInterval {
            skip: 2,
            fetch: Some(5)
        })
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn an_aggregate_over_many_batches_splits_into_init_and_merge() {
    // A count DataFusion can answer from parquet statistics never reaches an
    // aggregate node at all, so the predicate is what makes this a real aggregate.
    let tree = translated("SELECT count(*) FROM nation WHERE n_regionkey > 1").await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(AggregateBatches(Aggregate(Project(Filter(LoadParquet)))))"
    );

    let NodeRef::AggregateBatches(merge) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected the merging aggregate");
    };
    let NodeRef::Aggregate(init) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected the init aggregate");
    };
    // A count merges by SUM — the one place naming the merge separately from the init
    // is the difference between a right and a wrong answer.
    assert_eq!(init.body.aggs[0].func, PlanAgg::Count);
    assert_eq!(merge.body.aggs[0].func, PlanAgg::Sum);
    assert!(init.body.finalize.is_none() && merge.body.finalize.is_some());
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn an_aggregate_over_one_batch_needs_no_merge() {
    // The accumulator below it emits a single batch in a single lane, so the init
    // node is already looking at whole groups and finishes them itself.
    let tree = translated(
        "SELECT count(*) FROM (SELECT n_regionkey, count(*) c FROM nation GROUP BY n_regionkey) t",
    )
    .await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Aggregate(Project(AggregateBatches(Aggregate(LoadParquet)))))"
    );
    let NodeRef::Aggregate(single) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected one aggregate");
    };
    assert!(
        single.body.finalize.is_some(),
        "it finishes the aggregate itself"
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn avg_becomes_two_state_columns_and_a_divide() {
    let tree = translated("SELECT avg(n_regionkey) FROM nation").await;
    let NodeRef::Aggregate(init) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected the init aggregate");
    };
    let NodeRef::AggregateBatches(merge) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected the merging aggregate");
    };
    // Never a mean of means: a sum and a count, each merged by sum, divided at the end.
    assert_eq!(
        init.body.aggs.iter().map(|a| a.func).collect::<Vec<_>>(),
        vec![PlanAgg::Sum, PlanAgg::Count]
    );
    assert_eq!(
        merge.body.aggs.iter().map(|a| a.func).collect::<Vec<_>>(),
        vec![PlanAgg::Sum, PlanAgg::Sum]
    );
    let finalize = &merge.body.finalize.as_ref().unwrap()[0];
    assert!(matches!(
        finalize.expr,
        Expr::Binary {
            op: BinaryOp::Divide,
            ..
        }
    ));
}

#[tokio::test]
async fn stddev_becomes_welford_state_merged_by_merge_m2() {
    let tree = translated("SELECT stddev(n_regionkey) FROM nation").await;
    let NodeRef::Aggregate(init) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected the init aggregate");
    };
    let NodeRef::AggregateBatches(merge) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected the merging aggregate");
    };
    assert_eq!(
        init.body.aggs.iter().map(|a| a.func).collect::<Vec<_>>(),
        vec![PlanAgg::Count, PlanAgg::Mean, PlanAgg::M2]
    );
    // The combine is not a per-column reduction, so it is one call over all three.
    assert_eq!(merge.body.aggs.len(), 1);
    assert_eq!(merge.body.aggs[0].func, PlanAgg::MergeM2);
    assert_eq!(merge.body.aggs[0].outputs.len(), 3);
    let finalize = &merge.body.finalize.as_ref().unwrap()[0];
    assert!(
        matches!(finalize.expr, Expr::Case { .. }),
        "count <= ddof yields NULL"
    );
}

#[tokio::test]
async fn a_cross_join_takes_its_build_side_as_one_batch() {
    let tree = translated("SELECT * FROM nation, region").await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Project(CrossJoin(CoalesceAllBatches(LoadParquet), LoadParquet)))"
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_non_equi_predicate_becomes_a_nested_loop_join() {
    let tree =
        translated("SELECT * FROM nation n, region r WHERE n.n_regionkey < r.r_regionkey").await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Project(NestedLoopJoin(CoalesceAllBatches(LoadParquet), LoadParquet)))"
    );
    let NodeRef::NestedLoopJoin(join) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected a nested-loop join");
    };
    assert_eq!(join.join_type, datafusion::common::JoinType::Inner);
    assert!(matches!(join.filter, Expr::Binary { .. }));
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn an_unrecognized_plan_node_is_refused_and_named() {
    // A count DataFusion answers from parquet statistics is a PlaceholderRowExec and a
    // projection, with no aggregate to translate — refused by name until #158 settles
    // which way out to take.
    let err = refused("SELECT count(*) FROM nation").await;
    assert!(
        matches!(&err, PlanError::Unsupported(what) if what.contains("PlaceholderRowExec")),
        "{err}"
    );
}

#[tokio::test]
async fn a_hash_repartition_becomes_a_merge_and_a_scatter() {
    let tree = translated_at_tp4(
        "SELECT c_nationkey, count(*) FROM customer GROUP BY c_nationkey",
        0,
    )
    .await;
    // The per-lane merge shrinks what crosses the shuffle; the coalesce below the
    // scatter is what makes it one call rather than one per merged batch.
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(AggregateBatches(EmitPartitions(CoalesceAllBatches(MergePartitions(\
         AggregateBatches(Aggregate(LoadParquet)))))))"
    );
    let NodeRef::EmitPartitions(emit) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected the scatter");
    };
    assert_eq!(emit.hash_keys, vec![0]);
    assert_eq!(emit.kind().layout().unwrap().n, 4);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_round_robin_repartition_leaves_no_node() {
    // It carries no key, so it says nothing the engine acts on: lanes come from the
    // partitioner's mapping instead.
    let tree = translated_at_tp4("SELECT * FROM customer WHERE c_nationkey > 1", 0).await;
    assert_eq!(shape(tree.as_ref()), "Unload(Filter(LoadParquet))");
    assert_eq!(descend(tree.as_ref(), 1).kind().layout().unwrap().n, 4);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_keyless_aggregate_collapses_its_lanes_instead_of_shuffling() {
    // There is no key to re-land rows by, so DataFusion coalesces and the sequence
    // merges into one lane rather than scattering into four.
    let tree = translated_at_tp4("SELECT sum(c_acctbal) FROM customer", 0).await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(AggregateBatches(MergePartitions(AggregateBatches(Aggregate(LoadParquet)))))"
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_sort_preserving_merge_replaces_the_per_lane_accumulator() {
    let tree = translated_at_tp4("SELECT * FROM customer ORDER BY c_name", 0).await;
    // One accumulator, not two: the N-into-1 merge is what the parent needs, so the
    // per-lane accumulate-and-sort is not emitted at all.
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(MergeSortedPartitions(Sort(LoadParquet)))"
    );
    assert!(
        descend(tree.as_ref(), 1)
            .kind()
            .layout()
            .unwrap()
            .is_stream_sorted()
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn an_equi_join_is_co_partitioned_by_a_scatter_on_each_side() {
    let tree = translated_at_tp4(
        "SELECT c.c_name, s.s_name FROM customer c JOIN supplier s ON c.c_nationkey = s.s_nationkey",
        0,
    )
    .await;
    // Both sides scatter on their join key, so lane p of one holds exactly what can
    // match lane p of the other; the round-robin repartition below the small side
    // leaves no node at all.
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Project(Join(CoalesceAllBatches(EmitPartitions(MergePartitions(LoadParquet))), \
         EmitPartitions(MergePartitions(LoadParquet)))))"
    );
    let NodeRef::Join(join) = as_node_ref(descend(tree.as_ref(), 2)) else {
        panic!("expected an equi-join");
    };
    // Lane p of one side holds exactly the rows that can match lane p of the other.
    assert_eq!(join.keys.len(), 1);
    assert!(!join.null_equals_null);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_broadcast_shaped_join_runs_in_one_lane_until_140() {
    // Both tables are tiny, so DataFusion collects the left rather than hashing both
    // sides. Nothing co-locates them, and the engine has no broadcast to do it with.
    let tree = translated_at_tp4(
        "SELECT n.n_name, r.r_name FROM nation n JOIN region r ON n.n_regionkey = r.r_regionkey",
        0,
    )
    .await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Project(Join(CoalesceAllBatches(MergePartitions(LoadParquet)), \
         MergePartitions(LoadParquet))))"
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn an_outer_join_with_a_residual_filter_streams_its_probe() {
    // The residual reads both sides, so it stays on the join (#153); the probe streams
    // under it as under every join.
    let tree = translated_at_tp4(
        "SELECT c.c_name, s.s_name FROM customer c LEFT JOIN supplier s \
         ON c.c_nationkey = s.s_nationkey AND s.s_acctbal > c.c_acctbal",
        0,
    )
    .await;
    let join = find(tree.as_ref(), &|node| {
        matches!(as_node_ref(node), NodeRef::Join(_))
    })
    .unwrap_or_else(|| panic!("no join in {}", shape(tree.as_ref())));
    let NodeRef::Join(node) = as_node_ref(join) else {
        unreachable!()
    };
    assert!(
        node.filter.is_some(),
        "the residual was pushed below the join"
    );
    assert!(
        !matches!(
            as_node_ref(join.children()[1]),
            NodeRef::CoalesceAllBatches(_)
        ),
        "{}",
        shape(tree.as_ref())
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_union_forwards_its_branches_into_one_lane_numbering() {
    let tree = translated_at_tp4(
        "SELECT c_nationkey FROM customer UNION ALL SELECT s_nationkey FROM supplier",
        0,
    )
    .await;
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(Union(LoadParquet, Project(LoadParquet)))"
    );
    // Lane counts sum, and no branch's hash survives the renumbering.
    let union = descend(tree.as_ref(), 1);
    assert_eq!(union.kind().layout().unwrap().n, 8);
    assert_eq!(
        union.kind().layout().unwrap().key_distribution,
        KeyDistribution::NotSpecified
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_small_source_plans_one_lane_and_the_shuffle_around_it_disappears() {
    let query =
        |table: &str, key: &str| format!("SELECT {key}, count(*) FROM {table} GROUP BY {key}");
    // nation reads a couple of KB, under the threshold: one lane, so nothing to merge back
    // and no shuffle to re-land rows the lane never split.
    let small = translated_at_tp4(&query("nation", "n_regionkey"), 64 * 1024).await;
    assert_eq!(
        shape(small.as_ref()),
        "Unload(AggregateBatches(Aggregate(LoadParquet)))"
    );
    assert_eq!(descend(small.as_ref(), 2).kind().layout().unwrap().n, 1);

    // customer's key column reads several hundred KB at the same threshold, and gets the
    // whole sequence.
    let large = translated_at_tp4(&query("customer", "c_nationkey"), 64 * 1024).await;
    assert_eq!(
        shape(large.as_ref()),
        "Unload(AggregateBatches(EmitPartitions(CoalesceAllBatches(MergePartitions(\
         AggregateBatches(Aggregate(LoadParquet)))))))"
    );
    assert_eq!(descend(large.as_ref(), 5).kind().layout().unwrap().n, 4);
    validate_all(small.as_ref());
    validate_all(large.as_ref());
}

/// `sql` planned at every mode over the minimal dataset, through the planner the corpus
/// uses — the estimate, the remap of the loaders and the validator included, so a tree the
/// validator refuses fails here.
async fn planned_at_every_mode(sql: &str) -> Vec<(String, Box<dyn GpuNode>)> {
    let mut planned = Vec::new();
    for mode in &crate::test_support::MODES {
        let plan = plan_at(sql, mode.target_partitions).await;
        let (tree, _memory) = crate::planner::plan(&plan, mode.knobs())
            .unwrap_or_else(|error| panic!("{sql} at {}: {error}", mode.name));
        planned.push((mode.name.to_string(), tree));
    }
    planned
}

fn is_limit_over_a_loader(node: &dyn GpuNode) -> bool {
    matches!(as_node_ref(node), NodeRef::Limit(_))
        && node
            .children()
            .first()
            .is_some_and(|child| matches!(as_node_ref(*child), NodeRef::LoadParquet(_)))
}

/// The interval of every limit directly over a loader, parents before children.
fn limits_over_loaders(node: &dyn GpuNode, found: &mut Vec<RowInterval>) {
    if is_limit_over_a_loader(node) {
        found.extend(node.row_interval());
    }
    for child in node.children() {
        limits_over_loaders(child, found);
    }
}

/// The row groups the tree's first loader maps, in mapping order.
fn mapped_groups(tree: &dyn GpuNode) -> Vec<u32> {
    let loader = find(tree, &|node| {
        matches!(as_node_ref(node), NodeRef::LoadParquet(_))
    })
    .expect("a loader");
    let NodeRef::LoadParquet(load) = as_node_ref(loader) else {
        unreachable!("find accepted only a loader");
    };
    let survivors: Vec<u32> = load.survivors.iter().map(|group| group.index).collect();
    let mapped: Vec<u32> = load
        .partition_groups
        .iter()
        .flatten()
        .flatten()
        .copied()
        .collect();
    assert_eq!(
        mapped, survivors,
        "the mapping addresses exactly the survivors"
    );
    mapped
}

#[tokio::test]
async fn a_scan_limit_with_nothing_above_it_is_the_unloads_interval_at_every_mode() {
    // DataFusion pushes the bound into the scan and, over one partition, erases the limit
    // node above it. A GpuLimit here would feed only the sink, which the validator refuses:
    // a root-adjacent interval is the unload's. The scan is one lane, since rows from
    // several have no order a cut could follow.
    for (mode, tree) in planned_at_every_mode("SELECT n_nationkey FROM nation LIMIT 3").await {
        assert_eq!(shape(tree.as_ref()), "Unload(LoadParquet)", "at {mode}");
        assert_eq!(
            tree.row_interval(),
            Some(RowInterval {
                skip: 0,
                fetch: Some(3)
            }),
            "at {mode}"
        );
        assert_eq!(
            descend(tree.as_ref(), 1).kind().layout().unwrap().n,
            1,
            "at {mode}"
        );
    }
    // With an offset DataFusion pushes skip + fetch into the scan and keeps a limit above
    // for the skip; the two fold into the one cut the query meant.
    for (mode, tree) in
        planned_at_every_mode("SELECT n_nationkey FROM nation LIMIT 3 OFFSET 2").await
    {
        assert_eq!(shape(tree.as_ref()), "Unload(LoadParquet)", "at {mode}");
        assert_eq!(
            tree.row_interval(),
            Some(RowInterval {
                skip: 2,
                fetch: Some(3)
            }),
            "at {mode}"
        );
    }
}

#[tokio::test]
async fn a_limited_scan_under_a_subquery_or_a_join_is_a_limit_over_a_one_lane_scan_at_every_mode() {
    let cut = |fetch| RowInterval {
        skip: 0,
        fetch: Some(fetch),
    };
    // Under an aggregate: DataFusion's pushdown erases the limit node and leaves the cut in
    // the scan alone, so until #186 no reader applied it and the count was of all 25 rows.
    let subquery = "SELECT count(n_name) FROM (SELECT * FROM nation LIMIT 3)";
    for (mode, tree) in planned_at_every_mode(subquery).await {
        assert!(
            shape(tree.as_ref()).contains("Aggregate(Limit(LoadParquet))"),
            "at {mode}: {}",
            shape(tree.as_ref())
        );
        let mut found = Vec::new();
        limits_over_loaders(tree.as_ref(), &mut found);
        assert_eq!(found, vec![cut(3)], "at {mode}");
        let limit = find(tree.as_ref(), &is_limit_over_a_loader).expect("found above");
        assert_eq!(
            limit.children()[0].kind().layout().unwrap().n,
            1,
            "at {mode}"
        );
    }
    // Under a cross join: nested-limits, whose two scans each carry a pushed cut.
    let sql = std::fs::read_to_string(
        crate::test_support::queries_dir_for("tpch").join("nested-limits.sql"),
    )
    .expect("the corpus query");
    for (mode, tree) in planned_at_every_mode(&sql).await {
        let mut found = Vec::new();
        limits_over_loaders(tree.as_ref(), &mut found);
        assert_eq!(
            found,
            vec![cut(23), cut(28)],
            "at {mode}: {}",
            shape(tree.as_ref())
        );
    }
    // A scan DataFusion pushed nothing into gains no node.
    for (mode, tree) in planned_at_every_mode("SELECT n_nationkey + 1 AS k FROM nation").await {
        assert!(
            find(tree.as_ref(), &|node| matches!(
                as_node_ref(node),
                NodeRef::Limit(_)
            ))
            .is_none(),
            "at {mode}: {}",
            shape(tree.as_ref())
        );
    }
}

#[tokio::test]
async fn a_limited_scan_maps_only_the_row_groups_that_reach_its_limit_at_every_mode() {
    // The minimal part is two row groups, 122,880 rows and 77,120. At the single-batch
    // modes a scan of every survivor would be one batch of the whole file whatever the cut.
    let cases = [
        ("SELECT p_partkey FROM part LIMIT 10", vec![0]),
        ("SELECT p_partkey FROM part LIMIT 122880", vec![0]),
        ("SELECT p_partkey FROM part LIMIT 122881", vec![0, 1]),
        ("SELECT p_partkey FROM part", vec![0, 1]),
    ];
    for (sql, expected) in cases {
        for (mode, tree) in planned_at_every_mode(sql).await {
            assert_eq!(mapped_groups(tree.as_ref()), expected, "{sql} at {mode}");
        }
    }
}

#[test]
fn an_interval_over_another_keeps_the_rows_both_keep() {
    let interval = |skip, fetch| RowInterval { skip, fetch };
    // (outer, inner, the one interval over inner's input)
    let cases = [
        // scan-limit at tp4: the root limit and the scan's are the same cut
        (
            interval(0, Some(10)),
            interval(0, Some(10)),
            interval(0, Some(10)),
        ),
        // LIMIT 3 OFFSET 2 over the scan's 0..+5
        (
            interval(2, Some(3)),
            interval(0, Some(5)),
            interval(2, Some(3)),
        ),
        // the inner cut is the tighter one
        (
            interval(0, Some(10)),
            interval(0, Some(4)),
            interval(0, Some(4)),
        ),
        // the outer skip passes the whole inner cut: nothing
        (
            interval(5, Some(10)),
            interval(0, Some(3)),
            interval(5, Some(0)),
        ),
        // a pure offset over a cut, and a cut over a pure offset
        (
            interval(3, None),
            interval(0, Some(8)),
            interval(3, Some(5)),
        ),
        (
            interval(0, Some(4)),
            interval(2, None),
            interval(2, Some(4)),
        ),
        (interval(1, None), interval(2, None), interval(3, None)),
    ];
    for (outer, inner, expected) in cases {
        assert_eq!(outer.over(&inner), expected, "{outer:?} over {inner:?}");
    }
}

#[tokio::test]
async fn the_threshold_is_inert_while_batching_is_off() {
    // With one batch per lane there is nothing for a batch-size threshold to size, so
    // the rule that drops a source to one lane has nothing to act on either.
    let tree = Translator::new(4, Batching::Off)
        .with_small_table_bytes(64 * 1024)
        .translate(
            &plan_at(
                "SELECT n_regionkey, count(*) FROM nation GROUP BY n_regionkey",
                4,
            )
            .await,
        )
        .expect("translate the plan");
    assert_eq!(descend(tree.as_ref(), 5).kind().layout().unwrap().n, 4);
}

#[tokio::test]
async fn a_nested_loop_join_with_no_predicate_is_a_cross_join() {
    // DataFusion emits one where the product itself is what the query asked for — pairing
    // one-row aggregates, as tpcds q9 does — and there is nothing to evaluate per pair.
    let tree = translated(
        "SELECT * FROM (SELECT count(*) AS a FROM nation WHERE n_regionkey > 1) x, \
         (SELECT count(*) AS b FROM region WHERE r_regionkey > 1) y",
    )
    .await;
    assert!(
        shape(tree.as_ref()).contains("CrossJoin("),
        "{}",
        shape(tree.as_ref())
    );
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn grouping_sets_expand_at_the_init_and_group_on_the_id_above_it() {
    // No special operator: the init emits __grouping_id as an ordinary column, and every
    // node above groups on the keys plus that column. The id's value and width are
    // execution-side and not pinned here.
    let tree = translated_at_tp4(
        "SELECT c_nationkey, c_mktsegment, count(*) FROM customer \
         GROUP BY ROLLUP(c_nationkey, c_mktsegment)",
        0,
    )
    .await;
    let init = find(tree.as_ref(), &|node| {
        matches!(as_node_ref(node), NodeRef::Aggregate(_))
    })
    .unwrap_or_else(|| panic!("no init aggregate in {}", shape(tree.as_ref())));
    let NodeRef::Aggregate(init) = as_node_ref(init) else {
        unreachable!()
    };
    // One mask per set: everything, the first key, neither.
    assert_eq!(init.body.grouping_sets.len(), 3);
    assert_eq!(init.body.group_by.len(), 2);
    assert_eq!(init.body.null_exprs.len(), 2);

    let merging = find(tree.as_ref(), &|node| {
        matches!(as_node_ref(node), NodeRef::AggregateBatches(_))
    })
    .unwrap_or_else(|| panic!("no merging aggregate in {}", shape(tree.as_ref())));
    let NodeRef::AggregateBatches(merge) = as_node_ref(merging) else {
        unreachable!()
    };
    // Keys plus the id, so a rollup row is merged with its own set and not another's.
    assert_eq!(merge.body.group_by.len(), 3);
    assert!(matches!(
        &merge.body.group_by[2],
        Expr::Column(reference) if reference.name == "__grouping_id"
    ));
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_rollup_shuffle_hashes_its_keys_and_never_the_grouping_id() {
    // The Final groups on keys plus the id, and hashing the keys alone still lands each group
    // in one lane (the subset rule), so the id is never hashed. #189 has the history.
    let tree = translated_at_tp4(
        "SELECT c_nationkey, c_mktsegment, count(*) FROM customer \
         GROUP BY ROLLUP(c_nationkey, c_mktsegment)",
        0,
    )
    .await;
    let emit = find(tree.as_ref(), &|node| {
        matches!(as_node_ref(node), NodeRef::EmitPartitions(_))
    })
    .unwrap_or_else(|| panic!("no shuffle in {}", shape(tree.as_ref())));
    let NodeRef::EmitPartitions(emit) = as_node_ref(emit) else {
        unreachable!()
    };
    assert_eq!(emit.hash_keys, vec![0, 1]);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_window_function_is_refused_at_plan_time() {
    let err = refused("SELECT sum(n_regionkey) OVER () FROM nation").await;
    assert!(
        matches!(&err, PlanError::Unsupported(what) if what.contains("#143")),
        "{err}"
    );
}

/// A nested loop with no predicate over two scans, at whatever join type. Hand-built: no
/// sql over this dataset reaches the shape for anything but Inner, and the point of the
/// rule is what the other eight do.
async fn predicate_free_nested_loop(
    join_type: datafusion::common::JoinType,
) -> Arc<dyn ExecutionPlan> {
    use datafusion::physical_plan::joins::NestedLoopJoinExec;
    let build = plan_at("SELECT r_regionkey FROM region", 4).await;
    let probe = plan_at("SELECT c_nationkey FROM customer", 4).await;
    Arc::new(
        NestedLoopJoinExec::try_new(build, probe, None, &join_type, None)
            .expect("a predicate-free nested loop"),
    )
}

#[tokio::test]
async fn a_predicate_free_left_nested_loop_is_not_a_cross_join() {
    // Only Inner is a cross join by another name. A Left owes its unmatched build rows
    // padded, which a cross join never emits — so the predicate becomes `true` and the node
    // stays a nested loop. tpcds q9 pairs one-row aggregates this way, fifteen times.
    use datafusion::common::JoinType;
    use datafusion::common::ScalarValue;
    let tree = translate_at_tp4(&predicate_free_nested_loop(JoinType::Left).await, 0);
    let NodeRef::NestedLoopJoin(join) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected a nested-loop join: {}", shape(tree.as_ref()));
    };
    assert_eq!(join.join_type, JoinType::Left);
    assert_eq!(join.filter, Expr::Literal(ScalarValue::Boolean(Some(true))));
    assert!(join.filter_columns.is_empty(), "{:?}", join.filter_columns);
    validate_all(tree.as_ref());
}

#[tokio::test]
async fn a_predicate_free_inner_nested_loop_merges_its_probe() {
    // A cross join reads its probe as one stream, so the lanes are merged here rather than
    // left for a node above to discover (design §4.1); today's arm does not merge.
    use datafusion::common::JoinType;
    let tree = translate_at_tp4(&predicate_free_nested_loop(JoinType::Inner).await, 0);
    assert_eq!(
        shape(tree.as_ref()),
        "Unload(CrossJoin(CoalesceAllBatches(MergePartitions(LoadParquet)), MergePartitions(LoadParquet)))",
        "{}",
        shape(tree.as_ref())
    );
    validate_all(tree.as_ref());
}

/// pbench's `outer-on-true-empty`, `tiny LEFT JOIN empty ON true`, as DataFusion swaps it: a
/// predicate-free Right nested loop whose build side has no row. The empty side is `tiny`
/// filtered by what no footer statistic prunes, so the build is a batch of no rows rather than
/// no batch. DuckDB answers every `tiny` row, padded: eight.
#[tokio::test]
async fn a_predicate_free_outer_nested_loop_pads_its_preserved_side() {
    use datafusion::arrow::array::{Array, AsArray};
    use datafusion::arrow::datatypes::Int32Type;
    use datafusion::common::JoinType;
    use datafusion::physical_plan::joins::NestedLoopJoinExec;
    let data = crate::test_support::data_dir_for("pbench", "1");
    let ctx = crate::register_tables_for(crate::build_session_state(4), &data)
        .await
        .expect("register pbench");
    let side = async |sql: &str| {
        ctx.sql(sql)
            .await
            .expect("plan the side")
            .create_physical_plan()
            .await
            .expect("physical plan")
    };
    let build = side("SELECT t_id AS e_id FROM tiny WHERE t_id + 1 < 0").await;
    let probe = side("SELECT t_id FROM tiny").await;
    let plan: Arc<dyn ExecutionPlan> = Arc::new(
        NestedLoopJoinExec::try_new(build, probe, None, &JoinType::Right, None)
            .expect("a predicate-free nested loop"),
    );
    let (tree, _) = crate::planner::plan(
        &plan,
        crate::tests::join_fixture::knobs(crate::planner::BatchSizing::OneBatchPerRowGroup),
    )
    .expect("a predicate-free Right nested loop plans (#160)");
    let report =
        crate::executor::run::<crate::executor::CpuBackend>(tree.as_ref(), &ctx.task_ctx(), None)
            .expect("it runs");
    let (mut padded, mut kept) = (0, Vec::new());
    for batch in &report.batches {
        let batch = batch.record_batch();
        padded += batch.column(0).null_count();
        kept.extend(batch.column(1).as_primitive::<Int32Type>().iter().flatten());
    }
    kept.sort();
    assert_eq!(kept, (0..8).collect::<Vec<i32>>(), "every tiny row, once");
    assert_eq!(padded, 8, "each of them padded");
}

// #63 — a table of no columns reads as no rows on a device, so where DataFusion plans rows and
// no column the plan declares `__rowmarker__` instead, and a join above drops it again.

/// Every node, parents before children.
fn every(root: &dyn GpuNode) -> Vec<&dyn GpuNode> {
    let mut nodes = vec![root];
    for child in root.children() {
        nodes.extend(every(child));
    }
    nodes
}

fn declares_no_column(node: &dyn GpuNode) -> bool {
    node.kind()
        .schema()
        .is_some_and(|schema| schema.fields.fields().is_empty())
}

fn declares_the_rowmarker(node: &dyn GpuNode) -> bool {
    node.kind().schema() == Some(&crate::plan::Schema::rowmarker())
}

fn field_names(node: &dyn GpuNode) -> Vec<String> {
    let schema = node.kind().schema().expect("not a sink");
    schema
        .fields
        .fields()
        .iter()
        .map(|f| f.name().clone())
        .collect()
}

#[tokio::test]
async fn a_projection_of_no_column_declares_the_rowmarker() {
    // `count(*)` over a join reads rows and no column, so DataFusion projects the join down
    // to nothing — tpcds q88's shape, eight times over.
    use datafusion::common::ScalarValue;
    let tree = translated_at_tp4(
        "SELECT count(*) FROM customer, nation WHERE c_nationkey = n_nationkey",
        0,
    )
    .await;
    let nodes = every(tree.as_ref());
    assert!(
        !nodes.iter().any(|node| declares_no_column(*node)),
        "{}",
        shape(tree.as_ref())
    );
    let marker = nodes
        .iter()
        .find_map(|node| match as_node_ref(*node) {
            NodeRef::Project(project) if declares_the_rowmarker(*node) => Some(project),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no project declares the marker: {}", shape(tree.as_ref())));
    assert_eq!(marker.exprs.len(), 1);
    assert_eq!(marker.exprs[0].name, crate::plan::ROWMARKER);
    assert_eq!(
        marker.exprs[0].expr,
        Expr::Literal(ScalarValue::Int8(Some(0)))
    );
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

#[tokio::test]
async fn a_scan_of_no_column_declares_the_rowmarker_and_the_cross_join_drops_it() {
    // tpch nested-limits' and pbench cross-projection's shape: region contributes rows and
    // nothing else, and a project cannot go below a scan.
    let tree = translated("SELECT p_partkey FROM part, region").await;
    let nodes = every(tree.as_ref());
    let scan = nodes
        .iter()
        .find_map(|node| match as_node_ref(*node) {
            NodeRef::LoadParquet(load) if load.table == "region" => Some(*node),
            _ => None,
        })
        .expect("a scan of region");
    assert!(
        declares_the_rowmarker(scan),
        "the scan declares {:?}",
        field_names(scan)
    );
    let cross = nodes
        .iter()
        .find(|node| matches!(as_node_ref(**node), NodeRef::CrossJoin(_)))
        .expect("a cross join");
    let NodeRef::CrossJoin(join) = as_node_ref(*cross) else {
        unreachable!("found as a cross join")
    };
    // `[__rowmarker__, p_partkey]` crossed, and only the key kept.
    assert_eq!(join.projection, Some(vec![1]));
    assert_eq!(field_names(*cross), vec!["p_partkey"]);
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

#[tokio::test]
async fn a_left_nested_loop_over_a_side_of_no_column_drops_the_rowmarker() {
    // tpcds q9's: a scalar subquery over `FROM reason WHERE r_reason_sk = 1` reads no column
    // of the outer side, so the predicate-free Left join's build is rows alone.
    let tree = translated(
        "SELECT (SELECT count(*) FROM nation WHERE n_regionkey = 1) AS a \
         FROM region WHERE r_regionkey = 1",
    )
    .await;
    let nodes = every(tree.as_ref());
    assert!(
        !nodes.iter().any(|node| declares_no_column(*node)),
        "{}",
        shape(tree.as_ref())
    );
    let join = nodes
        .iter()
        .find(|node| matches!(as_node_ref(**node), NodeRef::NestedLoopJoin(_)))
        .unwrap_or_else(|| panic!("a nested loop: {}", shape(tree.as_ref())));
    assert!(
        declares_the_rowmarker(join.children()[0]),
        "the build declares {:?}",
        field_names(join.children()[0])
    );
    let NodeRef::NestedLoopJoin(nested) = as_node_ref(*join) else {
        unreachable!("found as a nested loop")
    };
    // `[__rowmarker__, a]`, the marker dropped.
    assert_eq!(nested.projection, Some(vec![1]));
    assert!(
        !field_names(*join).contains(&crate::plan::ROWMARKER.to_string()),
        "the join keeps the marker: {:?}",
        field_names(*join)
    );
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

#[tokio::test]
async fn a_cross_join_of_two_sides_of_no_column_keeps_one_rowmarker() {
    // No sql over this dataset keeps the shape — DataFusion answers such a count from
    // statistics — so the two sides are projected to nothing by hand.
    use datafusion::physical_plan::joins::CrossJoinExec;
    use datafusion::physical_plan::projection::ProjectionExec;
    let nothing = |plan: Arc<dyn ExecutionPlan>| -> Arc<dyn ExecutionPlan> {
        Arc::new(ProjectionExec::try_new(vec![], plan).expect("a projection of no column"))
    };
    let build = nothing(plan("SELECT r_regionkey FROM region").await);
    let probe = nothing(plan("SELECT n_nationkey FROM nation").await);
    let cross: Arc<dyn ExecutionPlan> = Arc::new(CrossJoinExec::new(build, probe));
    let tree = Translator::new(1, Batching::Off)
        .translate(&cross)
        .expect("translate the plan");
    let NodeRef::CrossJoin(join) = as_node_ref(descend(tree.as_ref(), 1)) else {
        panic!("expected a cross join: {}", shape(tree.as_ref()));
    };
    assert_eq!(join.projection, Some(vec![0]));
    assert!(declares_the_rowmarker(descend(tree.as_ref(), 1)));
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

// A relation DataFusion proved empty (review row 8). `PropagateEmptyRelation` keeps an outer
// join over one and folds every other operator above it away, so those are the two shapes.

#[tokio::test]
async fn an_empty_relation_plans_as_a_one_lane_leaf_under_the_join_that_kept_it() {
    // pbench's `empty-side-left-join` over this dataset: DataFusion swaps the Left join into
    // a Right one whose build side is the `EmptyExec`.
    let tree = translated_at_tp4(
        "SELECT n.n_name, r.r_name FROM nation n \
         LEFT JOIN (SELECT * FROM region WHERE false) r ON n.n_regionkey = r.r_regionkey",
        0,
    )
    .await;
    let text = crate::plan_text::render_plan(tree.as_ref());
    assert!(
        text.contains("GpuEmpty: lanes=1, batches=single, schema=[r_regionkey:Int32, r_name:Utf8]"),
        "{text}"
    );
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

#[tokio::test]
async fn an_empty_relation_alone_is_the_whole_plan_under_its_unload() {
    let tree = translated("SELECT n_name FROM nation WHERE false").await;
    assert_eq!(
        crate::plan_text::render_plan(tree.as_ref()),
        "GpuUnload\n  GpuEmpty: lanes=1, batches=single, schema=[n_name:Utf8]\n"
    );
    crate::plan::validate(tree.as_ref()).expect("the tree validates");
}

/// Every aggregate node in the tree, parents first.
fn aggregates_in(node: &dyn GpuNode) -> Vec<&dyn GpuNode> {
    let mut found = match as_node_ref(node) {
        NodeRef::Aggregate(_) | NodeRef::AggregateBatches(_) => vec![node],
        _ => Vec::new(),
    };
    for child in node.children() {
        found.extend(aggregates_in(child));
    }
    found
}

fn body_of(node: &dyn GpuNode) -> &AggregateBody {
    match as_node_ref(node) {
        NodeRef::Aggregate(aggregate) => &aggregate.body,
        NodeRef::AggregateBatches(aggregate) => &aggregate.body,
        _ => panic!("{} is not an aggregate", name_of(node)),
    }
}

#[tokio::test]
async fn a_distinct_beside_an_avg_lowers_to_an_inner_and_an_outer_stage() {
    let tree = translated(
        "SELECT c_nationkey, avg(c_acctbal), count(DISTINCT c_mktsegment) \
         FROM customer GROUP BY c_nationkey",
    )
    .await;
    validate_all(tree.as_ref());
    let nodes = aggregates_in(tree.as_ref());
    // The innermost is the inner init: the distinct argument, then the key; the avg's inits.
    let inner_init = body_of(*nodes.last().expect("an inner init"));
    assert_eq!(inner_init.group_by.len(), 2);
    assert_eq!(
        inner_init.aggs.iter().map(|a| a.func).collect::<Vec<_>>(),
        vec![PlanAgg::Sum, PlanAgg::Count]
    );
    // The outer init sums the avg's two state columns and counts the deduplicated argument.
    let outer_init = *nodes
        .iter()
        .rev()
        .find(|node| body_of(**node).group_by.len() == 1)
        .expect("an outer stage grouping on the key alone");
    assert_eq!(
        body_of(outer_init)
            .aggs
            .iter()
            .map(|a| a.func)
            .collect::<Vec<_>>(),
        vec![PlanAgg::Sum, PlanAgg::Sum, PlanAgg::Count]
    );
    // Its avg sum is the inner Decimal128(25, 2) summed again: declared widened.
    let sum_state = &body_of(outer_init).aggs[0].outputs[0];
    assert_eq!(
        sum_state.data_type(),
        &DataType::Decimal128(35, 2),
        "{sum_state:?}"
    );
}

#[tokio::test]
async fn a_grouped_distinct_at_four_lanes_shuffles_once_on_the_keys_one_column_right() {
    let tree = translated_at_tp4(
        "SELECT c_nationkey, avg(c_acctbal), count(DISTINCT c_mktsegment) \
         FROM customer GROUP BY c_nationkey",
        0,
    )
    .await;
    validate_all(tree.as_ref());
    let emit = find(tree.as_ref(), &|node| {
        matches!(as_node_ref(node), NodeRef::EmitPartitions(_))
    })
    .expect("the inner stage's shuffle");
    let NodeRef::EmitPartitions(emit) = as_node_ref(emit) else {
        unreachable!()
    };
    assert_eq!(emit.hash_keys, vec![1], "the key, after __distinct_arg");
    assert_eq!(
        shape(tree.as_ref()).matches("EmitPartitions").count(),
        1,
        "{}",
        shape(tree.as_ref())
    );
    // The outer stage's finishing merge is co-located with no shuffle of its own.
    let outer = *aggregates_in(tree.as_ref())
        .first()
        .expect("the outer finish");
    let layout = outer.kind().layout().expect("a layout");
    assert_eq!(layout.n, 4);
    assert_eq!(
        layout.key_distribution,
        KeyDistribution::ByHash { hash_keys: vec![0] }
    );
}

#[tokio::test]
async fn a_keyless_distinct_at_four_lanes_collapses_only_the_inner_stage() {
    let tree = translated_at_tp4(
        "SELECT count(c_custkey), count(DISTINCT c_nationkey) FROM customer",
        0,
    )
    .await;
    validate_all(tree.as_ref());
    assert_eq!(
        shape(tree.as_ref()).matches("MergePartitions").count(),
        1,
        "{}",
        shape(tree.as_ref())
    );
}

#[tokio::test]
async fn a_count_and_a_sum_distinct_of_one_int32_column_share_the_inner_key() {
    // DataFusion casts sum's argument to Int64 and leaves count's: one column, two
    // expressions. count(*) keeps DataFusion's own rewrite out of the way.
    let tree = translated(
        "SELECT count(DISTINCT c_nationkey), sum(DISTINCT c_nationkey), count(*) FROM customer",
    )
    .await;
    validate_all(tree.as_ref());
    let inner_init = body_of(*aggregates_in(tree.as_ref()).last().unwrap());
    assert_eq!(
        inner_init.group_by.len(),
        1,
        "one key: the stripped argument"
    );
}

#[tokio::test]
async fn a_distinct_argument_that_is_also_a_key_is_still_its_own_inner_key() {
    let tree = translated(
        "SELECT c_nationkey, count(DISTINCT c_nationkey), count(*) FROM customer \
         GROUP BY c_nationkey",
    )
    .await;
    validate_all(tree.as_ref());
    assert_eq!(
        body_of(*aggregates_in(tree.as_ref()).last().unwrap())
            .group_by
            .len(),
        2
    );
}

/// Whether some project casts an expression to `target`.
fn project_casts_to(tree: &dyn GpuNode, target: &DataType) -> bool {
    find(tree, &|node| match as_node_ref(node) {
        NodeRef::Project(project) => project
            .exprs
            .iter()
            .any(|named| matches!(&named.expr, Expr::Cast { target: t, .. } if t == target)),
        _ => false,
    })
    .is_some()
}

#[tokio::test]
async fn a_distinct_under_a_rollup_keeps_its_argument_unmasked_in_every_set() {
    let tree = translated(
        "SELECT c_nationkey, c_mktsegment, count(DISTINCT c_custkey), avg(c_acctbal) \
         FROM customer GROUP BY ROLLUP(c_nationkey, c_mktsegment)",
    )
    .await;
    validate_all(tree.as_ref());
    let inner_init = body_of(*aggregates_in(tree.as_ref()).last().unwrap());
    assert!(!inner_init.grouping_sets.is_empty());
    assert!(
        inner_init.grouping_sets.iter().all(|mask| !mask[0]),
        "{:?}",
        inner_init.grouping_sets
    );
    // Two keys and the argument make three: the id stays UInt8, and nothing narrows it.
    assert!(
        !project_casts_to(tree.as_ref(), &DataType::UInt8),
        "{}",
        shape(tree.as_ref())
    );
}

#[tokio::test]
async fn a_rollup_over_eight_keys_narrows_the_id_above_the_outer_stage() {
    // Eight keys and the argument make nine: the inner id is UInt16 and DataFusion's UInt8.
    let tree = translated(
        "SELECT c_custkey, c_name, c_address, c_nationkey, c_phone, c_acctbal, c_mktsegment, \
         c_comment, count(DISTINCT n_regionkey), count(*) \
         FROM customer JOIN nation ON c_nationkey = n_nationkey \
         GROUP BY ROLLUP(c_custkey, c_name, c_address, c_nationkey, c_phone, c_acctbal, \
         c_mktsegment, c_comment)",
    )
    .await;
    validate_all(tree.as_ref());
    let inner = *aggregates_in(tree.as_ref()).last().unwrap();
    let fields = &inner.kind().schema().unwrap().fields;
    let id = fields
        .field_with_name(Aggregate::INTERNAL_GROUPING_ID)
        .expect("the inner id");
    assert_eq!(id.data_type(), &DataType::UInt16);
    assert!(
        project_casts_to(tree.as_ref(), &DataType::UInt8),
        "{}",
        shape(tree.as_ref())
    );
}

#[tokio::test]
async fn a_decimal_sum_companion_casts_its_finalize_back_to_the_declared_type() {
    // The cast-back's only live arm, and the only test that can see it: the cpu backend's
    // `declared_as` casts the same widening away per batch, so a run answers (25, 2) either
    // way and the plan's declaration is what is actually at stake. `state_type` widens a
    // decimal sum twice — c_acctbal (15, 2), the inner state (25, 2), the outer init (35, 2).
    let tree = translated(
        "SELECT c_nationkey, sum(c_acctbal), count(*), count(DISTINCT c_mktsegment) \
         FROM customer GROUP BY c_nationkey",
    )
    .await;
    validate_all(tree.as_ref());
    let outer = *aggregates_in(tree.as_ref())
        .first()
        .expect("the outer stage");
    let body = body_of(outer);
    let state = &body
        .aggs
        .iter()
        .find(|call| call.outputs[0].name().starts_with("sum("))
        .expect("the outer init's sum over the inner's state")
        .outputs[0];
    assert_eq!(state.data_type(), &DataType::Decimal128(35, 2), "{state:?}");
    let finalize = body.finalize.as_ref().expect("the outer stage finalizes");
    let sum = finalize
        .iter()
        .find(|named| named.name.starts_with("sum("))
        .expect("the sum's finalized column");
    assert!(
        matches!(&sum.expr, Expr::Cast { target, .. } if target == &DataType::Decimal128(25, 2)),
        "{:?}",
        sum.expr
    );
    // And the cast target is what the node declares it outputs, which is the claim the wire
    // carries to a device that has no `declared_as` to paper over it.
    let declared = outer.kind().schema().expect("a layout").fields.clone();
    assert_eq!(
        declared
            .field_with_name(&sum.name)
            .expect("the declared column")
            .data_type(),
        &DataType::Decimal128(25, 2)
    );
}
