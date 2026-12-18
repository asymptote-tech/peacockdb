//! The filter in flight on the device, against the CPU with the same knobs. The two run texts are
//! equal byte for byte, and so are the two decision logs. The answer is the written plan's, and
//! each load's executed mapping is the row groups the observer held at the end.

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use crate::executor::PlanIndex;
use crate::optimizer::{InFlight, LoaderOrdinals};
use crate::plan::{Expr, GpuNode};
use crate::plan_text::render_run;
use crate::planner::OptimizerKnobs;
use crate::stats::FooterCache;
use crate::test_support::{
    Mode, SwitchedRun, answers_meet, mode_named, observed_on_the_device, switched_on_the_cpu,
    switched_on_the_device,
};
use crate::tests::filter_plans::{filtered, hash_join, keys, load, ordered_file, project};
use crate::tests::parquet::scratch;
use crate::tests::plans::unload;
use crate::wire::join_scratch_bytes;

const FILTERS: OptimizerKnobs = OptimizerKnobs {
    filters: true,
    order: false,
    probe_first: false,
    replan: false,
};

/// What a case's counts must show beyond the CPU's: a prune, a filter that fires and prunes
/// nothing, or neither.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Prunes {
    Some,
    NoneThoughFired,
    Any,
}

async fn holds(dataset: &str, query: &str, mode: &str, prunes: Prunes) {
    let mode: &Mode = mode_named(mode);
    let what = format!("{dataset}/{query} at {} with filters", mode.name);
    let device = switched_on_the_device(dataset, "1", query, mode, FILTERS).await;
    let cpu = switched_on_the_cpu(dataset, "1", query, mode, FILTERS).await;
    assert_eq!(
        render_run(device.tree.as_ref(), &device.report),
        render_run(cpu.tree.as_ref(), &cpu.report),
        "{what}: the device's run text and the CPU's"
    );
    assert_eq!(
        device.log.text(),
        cpu.log.text(),
        "{what}: the device's facts and the CPU's"
    );
    let written = switched_on_the_cpu(dataset, "1", query, mode, OptimizerKnobs::default()).await;
    answers_meet(dataset, "1", query, &written.batches, &device.batches)
        .await
        .unwrap_or_else(|said| panic!("{what}: the answer is not the written plan's — {said}"));
    survivors_alone(&device, &what);
    match prunes {
        Prunes::Some => assert!(device.report.observed.prunes > 0, "{what}: no prune"),
        Prunes::NoneThoughFired => {
            let fired = device.log.text();
            let fired = fired.lines().find(|line| line.starts_with("fired "));
            assert!(
                fired
                    .is_some_and(|line| line.ends_with(" pruned=0") && !line.contains("filters=0")),
                "{what}: {fired:?}, and a filter that prunes nothing is wanted"
            );
        }
        Prunes::Any => {}
    }
}

/// Each load the observer reached read the groups it held at the end, and no other.
fn survivors_alone(run: &SwitchedRun, what: &str) {
    let observer = run.observer.as_ref().expect("an observer");
    let index = PlanIndex::build(run.tree.as_ref()).expect("an index");
    for (load, held) in observer.held() {
        let mut read: Vec<u32> = match &run.report.executed_groups[*load] {
            Some(executed) => executed.iter().flatten().flatten().copied().collect(),
            None => planned(index.nodes[*load].node),
        };
        read.sort_unstable();
        assert_eq!(&read, held, "{what}: load {load} read other groups");
    }
}

fn planned(node: &dyn GpuNode) -> Vec<u32> {
    let crate::plan::NodeRef::LoadParquet(scan) = crate::plan::as_node_ref(node) else {
        panic!("a candidate reaches a load")
    };
    let mut groups: Vec<u32> = scan
        .partition_groups
        .iter()
        .flatten()
        .flatten()
        .copied()
        .collect();
    groups.sort_unstable();
    groups
}

// The comment above a test names the shape its query was chosen for. The test does not check
// that shape.

// An empty build lane.
#[tokio::test]
async fn tpch_q2_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q2", "tp4_sized", Prunes::Any).await;
}

// An interleave and empty build lanes.
#[tokio::test]
async fn tpcds_q66_at_tp4_single_equals_the_cpu() {
    holds("tpcds", "q66", "tp4_single", Prunes::Any).await;
}

// The deepest pruning.
#[tokio::test]
async fn tpcds_q39_at_tp1_single_prunes() {
    holds("tpcds", "q39", "tp1_single", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q39_at_tp4_single_prunes() {
    holds("tpcds", "q39", "tp4_single", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q21_at_tp1_single_prunes() {
    holds("tpcds", "q21", "tp1_single", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q21_at_tp4_single_prunes() {
    holds("tpcds", "q21", "tp4_single", Prunes::Some).await;
}

// Lanes that a prune leaves empty.
#[tokio::test]
async fn tpcds_q15_at_tp4_single_prunes() {
    holds("tpcds", "q15", "tp4_single", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q15_at_tp4_sized_prunes() {
    holds("tpcds", "q15", "tp4_sized", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q45_at_tp4_single_prunes() {
    holds("tpcds", "q45", "tp4_single", Prunes::Some).await;
}

#[tokio::test]
async fn tpcds_q45_at_tp4_sized_prunes() {
    holds("tpcds", "q45", "tp4_sized", Prunes::Some).await;
}

// A `Left` join that narrows a load.
#[tokio::test]
async fn tpcds_q75_at_tp1_single_prunes() {
    holds("tpcds", "q75", "tp1_single", Prunes::Some).await;
}

// A `LeftAnti` join that keeps each held group.
#[tokio::test]
async fn tpcds_q16_at_tp1_single_fires_and_prunes_nothing() {
    holds("tpcds", "q16", "tp1_single", Prunes::NoneThoughFired).await;
}

// A lift through a union.
#[tokio::test]
async fn tpcds_q5_at_tp1_single_prunes() {
    holds("tpcds", "q5", "tp1_single", Prunes::Some).await;
}

/// An observer made for a plan whose build key is column 1 runs on a plan whose build has one
/// column. The device's key reader fails, and so does the run.
#[tokio::test]
async fn a_key_reader_error_fails_the_run_on_the_device() {
    let dir = scratch("filters_device_reader_error");
    let one = load(
        &ordered_file(&dir, "dim", 1),
        &[("k", DataType::Int64)],
        &[&[0]],
    );
    let twice = vec![Expr::column(0, "k"), Expr::column(0, "k")];
    let wide = project(one, twice, &[DataType::Int64, DataType::Int64]);
    let fact = || keys(&ordered_file(&dir, "fact", 4), 4);
    let made_for = unload(hash_join(
        JoinType::Inner,
        filtered(wide),
        fact(),
        vec![(1, 0)],
        false,
        Some(vec![2]),
    ));
    let index = PlanIndex::build(made_for.as_ref()).expect("an index");
    let mut observer = InFlight::new(
        made_for.as_ref(),
        &FooterCache::new(),
        LoaderOrdinals::written(&index),
    )
    .expect("the footers read");
    let dim = keys(&ordered_file(&dir, "dim", 1), 1);
    let run_on = unload(hash_join(
        JoinType::Inner,
        filtered(dim),
        fact(),
        vec![(0, 0)],
        false,
        Some(vec![1]),
    ));
    let what = "a build of one column read at column 1, on a device";
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let join_scratch = join_scratch_bytes(&mode_named("tp1_single").knobs());
        observed_on_the_device(run_on.as_ref(), join_scratch, &mut observer, what)
    }));
    let panic = failed.expect_err("the run fails");
    let said = panic
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| "a panic with no text".to_string());
    assert!(said.contains("build key 1"), "{said}");
}
