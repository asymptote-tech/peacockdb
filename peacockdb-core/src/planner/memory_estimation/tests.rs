use super::*;
use crate::plan::Batching;
use crate::planner::estimate;
use crate::planner::{BatchSizing, PlanKnobs, plan, translate};

const BUDGET: u64 = 2 * 1024 * 1024 * 1024;

async fn modelled(sql: &str, target_partitions: usize, budget: u64) -> MemoryModel {
    let data = crate::test_support::testdata_minimal_dir();
    let ctx = crate::register_tables_for(crate::build_session_state(target_partitions), &data)
        .await
        .expect("register the minimal tables");
    let plan = ctx
        .sql(sql)
        .await
        .expect("plan the query")
        .create_physical_plan()
        .await
        .expect("physical plan");
    let tree = translate(
        target_partitions,
        Batching::Sized {
            target_batch_bytes: 1 << 20,
        },
        &plan,
    )
    .expect("translate the plan");
    estimate(tree.as_ref(), budget).expect("estimate the plan")
}

/// Planned end to end at one of the three batching forms, which is what decides the
/// mapping the model then prices.
async fn modelled_as(sql: &str, target_partitions: usize, sizing: BatchSizing) -> MemoryModel {
    let data = crate::test_support::testdata_minimal_dir();
    let ctx = crate::register_tables_for(crate::build_session_state(target_partitions), &data)
        .await
        .expect("register the minimal tables");
    let physical = ctx
        .sql(sql)
        .await
        .expect("plan the query")
        .create_physical_plan()
        .await
        .expect("physical plan");
    plan(
        &physical,
        PlanKnobs {
            target_partitions,
            sizing,
            budget: BUDGET,
            small_table_bytes: 0,
        },
    )
    .expect("plan and estimate")
    .1
}

async fn refused(sql: &str, target_partitions: usize, budget: u64) -> PlanError {
    let data = crate::test_support::testdata_minimal_dir();
    let ctx = crate::register_tables_for(crate::build_session_state(target_partitions), &data)
        .await
        .expect("register the minimal tables");
    let plan = ctx
        .sql(sql)
        .await
        .unwrap()
        .create_physical_plan()
        .await
        .unwrap();
    let tree = translate(
        target_partitions,
        Batching::Sized {
            target_batch_bytes: 1 << 20,
        },
        &plan,
    )
    .expect("translate the plan");
    estimate(tree.as_ref(), budget).expect_err("this plan should not fit")
}

#[tokio::test]
async fn what_the_accumulators_hold_comes_off_the_budget_first() {
    let model = modelled(
        "SELECT c_nationkey, count(*) FROM customer GROUP BY c_nationkey",
        4,
        BUDGET,
    )
    .await;
    // The aggregate's state is held whatever the batch size, so it is spent before
    // anything is divided, and what is left is what the source may spend.
    assert!(model.accumulator_bytes > 0);
    assert_eq!(model.share_per_source, BUDGET - model.accumulator_bytes);
}

#[tokio::test]
async fn constants_that_cannot_be_less_and_exceed_the_budget_are_a_plan_time_error() {
    // A sort over a plain scan holds the whole table, and no estimate stands between
    // that number and the truth — which is the shape of a build side larger than vram.
    let err = refused("SELECT * FROM customer ORDER BY c_name", 1, 1 << 16).await;
    assert!(
        matches!(&err, PlanError::Invalid(what) if what.contains("no batch size")),
        "{err}"
    );
}

#[tokio::test]
async fn a_constant_that_rests_on_an_estimate_does_not_refuse_a_plan() {
    // An aggregate's state is one row per input row only because there is no
    // cardinality estimate (#19); tpch q1 groups six million rows into four. Refusing
    // on that would turn "we do not know" into "you cannot run this".
    let model = modelled(
        "SELECT c_nationkey, count(*) FROM customer GROUP BY c_nationkey",
        4,
        1 << 16,
    )
    .await;
    assert!(model.accumulator_bytes > model.budget);
    assert_eq!(model.certain_accumulator_bytes, 0);
    assert!(model.sources[0].target_batch_bytes > 0);
}

#[tokio::test]
async fn a_batch_is_charged_once_per_lane_in_force() {
    let one_lane = modelled("SELECT c_nationkey FROM customer", 1, BUDGET).await;
    let four_lanes = modelled("SELECT c_nationkey FROM customer", 4, BUDGET).await;
    // Four lanes hold four batches at once, so each may be a quarter the size.
    assert_eq!(
        four_lanes.sources[0].amplification,
        one_lane.sources[0].amplification * 4.0
    );
}

#[tokio::test]
async fn amplification_is_the_widest_point_on_the_path_not_either_end() {
    // The aggregate above the scan is where a batch is widest — its output row carries
    // a key and a count where the input row carried a key — and that is what sizes the
    // source, though it is neither end of the walk.
    let plain = modelled("SELECT c_nationkey FROM customer", 4, BUDGET).await;
    let widened = modelled(
        "SELECT c_nationkey, count(*) FROM customer GROUP BY c_nationkey",
        4,
        BUDGET,
    )
    .await;
    assert!(
        widened.sources[0].amplification > plain.sources[0].amplification,
        "the widening above the source did not size it: {} vs {}",
        widened.sources[0].amplification,
        plain.sources[0].amplification
    );
}

#[tokio::test]
async fn an_accumulator_ends_the_walk() {
    // Everything above the aggregate's merge is served by what the merge emits, so a
    // project up there cannot change what the source may spend.
    let bare = modelled(
        "SELECT c_nationkey, count(*) AS n FROM customer GROUP BY c_nationkey",
        4,
        BUDGET,
    )
    .await;
    let with_project = modelled(
        "SELECT c_nationkey, count(*) * 1000 AS n FROM customer GROUP BY c_nationkey",
        4,
        BUDGET,
    )
    .await;
    assert_eq!(bare.sources, with_project.sources);
}

#[tokio::test]
async fn two_sources_get_equal_shares_rather_than_proportional_ones() {
    let model = modelled(
        "SELECT c.c_name, s.s_name FROM customer c JOIN supplier s ON c.c_nationkey = s.s_nationkey",
        4,
        BUDGET,
    )
    .await;
    // customer is 150k rows and supplier 10k; a proportional split would hand the most
    // budget to the source already producing the most bytes. Both get the same share,
    // and what separates their targets afterwards is their own size.
    assert_eq!(model.sources.len(), 2);
    assert_eq!(
        model.share_per_source,
        (BUDGET - model.accumulator_bytes) / 2
    );
    for source in &model.sources {
        assert!(
            source.target_batch_bytes as f64 <= model.share_per_source as f64,
            "a source was given more than its share"
        );
    }
}

#[tokio::test]
async fn a_target_lands_on_the_coarse_grid() {
    // The share these sources can afford is far above what they hold, so each target
    // is the source's own size: a batch is never larger than what there is to read.
    let capped = modelled(
        "SELECT c.c_name, s.s_name FROM customer c JOIN supplier s ON c.c_nationkey = s.s_nationkey",
        4,
        BUDGET,
    )
    .await;
    for source in &capped.sources {
        assert!(source.target_batch_bytes < capped.share_per_source);
    }
    // Where the budget is what binds, the target lands on the grid — powers of two,
    // so an estimate that drifts slightly does not regenerate every golden.
    let bound = modelled("SELECT * FROM customer", 4, 64 * 1024 * 1024).await;
    let target = bound.sources[0].target_batch_bytes;
    assert!(target.is_power_of_two(), "{target} is not on the grid");
    assert!(target >= MIN_TARGET_BATCH_BYTES);
}

#[tokio::test]
async fn a_build_preserving_join_is_charged_for_its_matched_column() {
    // One byte per BUILD row saying which matched, where the frozen surface accumulated
    // the probe's keys (#136) — so a Left costs its build's rows more than an Inner over
    // the same sides. The small table on the left is what keeps this a Left join:
    // DataFusion swaps the sides, and remaps the type, when the right one is smaller.
    let left = modelled(
        "SELECT s.s_name, c.c_name FROM supplier s LEFT JOIN customer c ON s.s_nationkey = c.c_nationkey",
        4,
        BUDGET,
    )
    .await;
    let inner = modelled(
        "SELECT s.s_name, c.c_name FROM supplier s JOIN customer c ON s.s_nationkey = c.c_nationkey",
        4,
        BUDGET,
    )
    .await;
    // Exactly supplier's 10,000 rows, one byte each. The frozen surface's term was the
    // PROBE's rows times its key width, so an inexact comparison passes under both models
    // and says nothing: this is the arithmetic that separates them.
    assert_eq!(
        left.accumulator_bytes - inner.accumulator_bytes,
        10_000,
        "the matched column is one byte per BUILD row: {} vs {}",
        left.accumulator_bytes,
        inner.accumulator_bytes
    );
}

/// The same byte for a nested loop: the session keeps `matched` for every type that answers
/// at the finish, hash table or none.
#[tokio::test]
async fn a_build_preserving_nested_loop_is_charged_for_its_matched_column() {
    let left = modelled(
        "SELECT s.s_name, c.c_name FROM supplier s LEFT JOIN customer c ON s.s_nationkey < c.c_nationkey",
        4,
        BUDGET,
    )
    .await;
    let inner = modelled(
        "SELECT s.s_name, c.c_name FROM supplier s JOIN customer c ON s.s_nationkey < c.c_nationkey",
        4,
        BUDGET,
    )
    .await;
    assert_eq!(
        left.accumulator_bytes - inner.accumulator_bytes,
        10_000,
        "the matched column is one byte per BUILD row: {} vs {}",
        left.accumulator_bytes,
        inner.accumulator_bytes
    );
}

/// A RightSemi or RightAnti session copies its build's keys distinct and keeps the copy for
/// its table to view (design §3.1): the key's bytes again, a build row. A residual reading
/// both sides takes `mixed_left_semi_join` or the pairs path instead, which copy no keys.
#[tokio::test]
async fn a_probe_side_semi_join_is_charged_for_its_distinct_build_keys() {
    let distinct = modelled(
        "SELECT s_name FROM supplier WHERE EXISTS \
         (SELECT 1 FROM nation WHERE n_nationkey = s_nationkey)",
        4,
        BUDGET,
    )
    .await;
    let crossing = modelled(
        "SELECT s_name FROM supplier WHERE EXISTS \
         (SELECT 1 FROM nation WHERE n_nationkey = s_nationkey AND n_nationkey <> s_suppkey)",
        4,
        BUDGET,
    )
    .await;
    // Both plan a RightSemi over nation's 25 rows, keyed on an Int32: 4 bytes a row.
    assert_eq!(
        distinct.accumulator_bytes - crossing.accumulator_bytes,
        25 * 4,
        "the distinct keys are the build key's width per BUILD row: {} vs {}",
        distinct.accumulator_bytes,
        crossing.accumulator_bytes
    );
}

#[tokio::test]
async fn a_loader_is_priced_by_the_batches_its_mapping_makes() {
    // Two batching forms, one budget: what a loader holds is the largest batch the
    // mapping produces, so per-row-group holds a row group where one-batch-per-lane
    // holds the lane. A model reading the budget's target instead would say the same
    // number for both.
    let per_lane = modelled_as("SELECT * FROM customer", 1, BatchSizing::OneBatchPerLane).await;
    let per_group = modelled_as(
        "SELECT * FROM customer",
        1,
        BatchSizing::OneBatchPerRowGroup,
    )
    .await;
    assert!(
        per_group.resident[0] < per_lane.resident[0],
        "per-row-group holds {} where per-lane holds {}",
        per_group.resident[0],
        per_lane.resident[0]
    );
}

#[tokio::test]
async fn a_limit_bounds_what_the_nodes_above_it_hold() {
    let limited = modelled(
        "SELECT c_name FROM (SELECT * FROM customer WHERE c_nationkey > 1 LIMIT 10) t \
         ORDER BY c_name",
        1,
        BUDGET,
    )
    .await;
    let whole = modelled(
        "SELECT c_name FROM customer WHERE c_nationkey > 1 ORDER BY c_name",
        1,
        BUDGET,
    )
    .await;
    assert!(
        limited.accumulator_bytes < whole.accumulator_bytes,
        "the sort above a limit accumulates the whole table: {} vs {}",
        limited.accumulator_bytes,
        whole.accumulator_bytes
    );
}

/// A relation DataFusion proved empty reads nothing, so it has no batch to size and takes
/// no share of the budget: the estimate and the remap of the loaders both count the one scan.
#[tokio::test]
async fn an_empty_relation_is_not_a_source_the_budget_sizes() {
    let model = modelled_as(
        "SELECT n.n_name, r.r_name FROM nation n \
         LEFT JOIN (SELECT * FROM region WHERE false) r ON n.n_regionkey = r.r_regionkey",
        4,
        BatchSizing::Budgeted,
    )
    .await;
    assert_eq!(model.sources.len(), 1, "{:?}", model.sources);
    assert_eq!(model.resident[0], 0, "the empty relation holds nothing");
}

#[test]
fn a_buffer_is_charged_everything_its_child_emits() {
    use crate::plan::new_hold_buffer;
    use crate::tests::plans::{coalesce_all, filter, join, source, unload};
    let plan = |buffered: bool| {
        let probe = filter(source("p", 1));
        let probe: Box<dyn GpuNode> = match buffered {
            true => Box::new(new_hold_buffer(probe)),
            false => probe,
        };
        unload(join(coalesce_all(source("b", 1)), probe))
    };
    let (with, without) = (plan(true), plan(false));
    let model = estimate(with.as_ref(), BUDGET).expect("estimate the plan");
    let bare = estimate(without.as_ref(), BUDGET).expect("estimate the plan");
    // Post-order: 0 b, 1 coalesce, 2 p, 3 filter, 4 buffer, 5 join, 6 unload.
    let tree = Tree::of(&[with.as_ref()]);
    assert_eq!(tree.nodes[4].name(), "GpuHoldBuffer");
    let filter_bytes = tree.bytes(3);
    assert!(filter_bytes > 0);
    assert_eq!(model.resident[4], filter_bytes);
    assert_eq!(
        model.accumulator_bytes,
        bare.accumulator_bytes + filter_bytes
    );
    assert_eq!(
        tree.batch_bytes()[4],
        tree.batch_bytes()[3],
        "it emits the batches it was handed"
    );
}

// -- several roots -----------------------------------------------------------------

fn refs(roots: &[Box<dyn GpuNode>]) -> Vec<&dyn GpuNode> {
    roots.iter().map(|root| root.as_ref()).collect()
}

#[test]
fn a_shared_source_is_charged_once() {
    use crate::tests::plans::{filter, project, shared, source, unload};
    let s = shared("s", 2);
    let roots = vec![
        unload(filter(Box::new(s.clone()))),
        unload(project(Box::new(s.clone()))),
    ];
    // Post-order: 0 S, 1 filter, 2 unload, 3 project, 4 unload.
    let model = estimate_roots(&refs(&roots), BUDGET).expect("estimate the plan");
    let alone = estimate(unload(filter(source("s", 2))).as_ref(), BUDGET).expect("estimate");
    assert_eq!(model.resident.len(), 5, "S is one node");
    assert_eq!(model.sources.len(), 1, "and one source the budget sizes");
    assert_eq!(model.sources[0].seq, 0);
    assert_eq!(
        model.resident[0], alone.resident[0],
        "charged one batch per lane"
    );
    assert_eq!(
        model.share_per_source, alone.share_per_source,
        "the whole remainder is its share"
    );
}

#[test]
fn a_buffered_reader_leaves_the_source_charged_one_batch() {
    use crate::plan::new_hold_buffer;
    use crate::tests::plans::{coalesce_all, filter, join, shared, source, unload};
    let s = shared("s", 1);
    let roots = vec![
        unload(join(
            coalesce_all(source("b", 1)),
            Box::new(new_hold_buffer(filter(Box::new(s.clone())))),
        )),
        unload(filter(Box::new(s.clone()))),
    ];
    // Post-order: 0 b, 1 coalesce, 2 S, 3 filter, 4 buffer, 5 join, 6 unload, 7 filter,
    // 8 unload.
    let model = estimate_roots(&refs(&roots), BUDGET).expect("estimate the plan");
    let tree = Tree::of(&refs(&roots));
    assert_eq!(tree.nodes[2].name(), "GpuLoadParquet");
    assert_eq!(tree.nodes[4].name(), "GpuHoldBuffer");
    assert_eq!(model.resident[2], tree.batch_bytes()[2] * tree.lanes(2));
    assert_eq!(
        model.resident[4],
        tree.bytes(3),
        "what the buffer keeps is its own"
    );
}

#[test]
fn two_roots_estimate_as_the_sum_of_their_accumulators() {
    use crate::tests::plans::{coalesce_all, join, shared, source, unload};
    let s = shared("s", 1);
    let first = || unload(coalesce_all(Box::new(s.clone())));
    let second = || unload(join(coalesce_all(source("b", 1)), Box::new(s.clone())));
    let roots = vec![first(), second()];
    let model = estimate_roots(&refs(&roots), BUDGET).expect("estimate the plan");
    let alone: u64 = [first(), second()]
        .iter()
        .map(|root| {
            estimate(root.as_ref(), BUDGET)
                .expect("estimate the plan")
                .accumulator_bytes
        })
        .sum();
    assert!(alone > 0);
    assert_eq!(model.accumulator_bytes, alone);
}

#[test]
fn a_shared_source_is_amplified_by_its_widest_reader() {
    use crate::tests::plans::{emit, filter, merge, shared, unload};
    let s = shared("s", 1);
    let narrow = || unload(filter(Box::new(s.clone())));
    let wide = || unload(merge(emit(Box::new(s.clone()), 4)));
    let amplification = |roots: Vec<Box<dyn GpuNode>>| {
        estimate_roots(&refs(&roots), BUDGET)
            .expect("estimate the plan")
            .sources[0]
            .amplification
    };
    assert_eq!(amplification(vec![narrow()]), 1.0);
    assert_eq!(
        amplification(vec![wide()]),
        4.0,
        "four lanes live after the emit"
    );
    assert_eq!(
        amplification(vec![narrow(), wide()]),
        4.0,
        "the second reader counts"
    );
}
