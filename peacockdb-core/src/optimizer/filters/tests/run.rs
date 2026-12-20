//! The observer in a CPU run. It reads keys at a `BuildDone` and prunes the run. Its facts agree
//! with the run's counts, and a key reader error fails the run.

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;
use datafusion::prelude::SessionContext;

use crate::executor::{
    BuildDone, BuildLane, CpuBackend, ObserverCounts, PlanIndex, RunObserver, RunReport, StopPoint,
    run_observed,
};
use crate::optimizer::{InFlight, LoaderOrdinals};
use crate::plan::{Expr, GpuCrossJoin, GpuNode, NodeRef, as_node_ref};
use crate::stats::FooterCache;
use crate::test_support::batches_to_sorted_str;
use crate::tests::filter_plans::{
    filtered, hash_join, keys, load, ordered_file, project, schema_of,
};
use crate::tests::parquet::scratch;
use crate::tests::plans::unload;

fn observer(root: &dyn GpuNode) -> InFlight {
    let index = PlanIndex::build(root).expect("an index");
    InFlight::new(root, &FooterCache::new(), LoaderOrdinals::written(&index))
        .expect("the footers read")
}

/// `plan` under an unload, run with `observer` or with none.
fn run(plan: Box<dyn GpuNode>, observer: Option<&mut InFlight>) -> Result<RunReport, String> {
    let root = unload(plan);
    let root = root.as_ref();
    let ctx = SessionContext::new().task_ctx();
    let observer = observer.map(|o| o as &mut dyn RunObserver<CpuBackend>);
    run_observed::<CpuBackend>(root, &ctx, None, None, observer).map_err(|e| e.to_string())
}

fn answer(report: &RunReport) -> String {
    let batches: Vec<_> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    batches_to_sorted_str(&batches)
}

/// The fact load's `k`, joined with the `dim` rows above 0: the probe's column alone is emitted.
/// The join is node 0, the build nodes 1 and 2, and the fact load node 3. Under [`run`]'s unload
/// each is one more.
fn joined(dir: &std::path::Path, groups: u32) -> Box<dyn GpuNode> {
    let dim = keys(&ordered_file(dir, "dim", 1), 1);
    let fact = keys(&ordered_file(dir, "fact", groups as usize), groups);
    hash_join(
        JoinType::Inner,
        filtered(dim),
        fact,
        vec![(0, 0)],
        false,
        Some(vec![1]),
    )
}

/// The `BuildDone` of join 0, its build lane holding no batch.
fn event<'r>(index: &'r PlanIndex<'r>) -> BuildDone<'r, CpuBackend> {
    let loads = index
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(at, node)| match as_node_ref(node.node) {
            NodeRef::LoadParquet(load) if at > 2 => Some((at, load)),
            _ => None,
        })
        .collect();
    BuildDone {
        join: 0,
        lanes: vec![BuildLane {
            batch: None,
            rows: 0,
        }],
        loads,
        stop_point: StopPoint {
            builds: vec![0],
            covered: Vec::new(),
            elsewhere: false,
        },
    }
}

#[test]
fn a_join_with_no_candidate_makes_no_abi_call() {
    let dir = scratch("filters_run_no_call");
    let ctx = SessionContext::new().task_ctx();
    let candidate = joined(&dir, 4);
    let mut with = observer(candidate.as_ref());
    let index = PlanIndex::build(candidate.as_ref()).expect("an index");
    let answered = RunObserver::<CpuBackend>::build_done(&mut with, &event(&index), &ctx);
    assert_eq!(answered.expect("an answer").calls.len(), 1);

    let dim = keys(&ordered_file(&dir, "dim", 1), 1);
    let fact = keys(&ordered_file(&dir, "fact", 4), 4);
    let schema = schema_of(fact.as_ref());
    let crossed = GpuCrossJoin::new(filtered(dim), fact, Some(vec![1]), schema);
    let mut without = observer(&crossed);
    let index = PlanIndex::build(&crossed).expect("an index");
    let answered = RunObserver::<CpuBackend>::build_done(&mut without, &event(&index), &ctx);
    assert_eq!(answered.expect("an answer").calls, []);
}

/// `dim` keeps its row 9, which only the fact load's group 0 can meet.
#[test]
fn a_run_with_the_observer_prunes_and_answers_as_the_run_without() {
    let dir = scratch("filters_run_pruned");
    let unpruned = run(joined(&dir, 4), None).expect("the run");
    let mut observer = observer(unload(joined(&dir, 4)).as_ref());
    let pruned = run(joined(&dir, 4), Some(&mut observer)).expect("the observed run");
    assert_eq!(answer(&pruned), answer(&unpruned));
    assert_eq!(
        pruned.observed,
        ObserverCounts {
            build_dones: 1,
            prunes: 1,
            row_groups_dropped: 3,
        }
    );
    assert_eq!(observer.agrees(&pruned.observed), Ok(()));
}

#[test]
fn facts_that_disagree_with_the_run_s_counts_are_an_err() {
    let dir = scratch("filters_run_counts");
    let mut observer = observer(unload(joined(&dir, 4)).as_ref());
    let report = run(joined(&dir, 4), Some(&mut observer)).expect("the observed run");
    let more_prunes = ObserverCounts {
        prunes: report.observed.prunes + 1,
        ..report.observed
    };
    assert!(observer.agrees(&more_prunes).is_err());
    let more_builds = ObserverCounts {
        build_dones: report.observed.build_dones + 1,
        ..report.observed
    };
    assert!(observer.agrees(&more_builds).is_err());
}

/// An observer made for a plan whose build key is column 1 reads that column of a build that
/// has one column.
#[test]
fn a_key_reader_error_fails_the_run() {
    let dir = scratch("filters_run_reader_error");
    let one = load(
        &ordered_file(&dir, "dim", 1),
        &[("k", DataType::Int64)],
        &[&[0]],
    );
    let twice = vec![Expr::column(0, "k"), Expr::column(0, "k")];
    let wide = project(one, twice, &[DataType::Int64, DataType::Int64]);
    let fact = || keys(&ordered_file(&dir, "fact", 4), 4);
    let made_for = hash_join(
        JoinType::Inner,
        filtered(wide),
        fact(),
        vec![(1, 0)],
        false,
        Some(vec![2]),
    );
    let mut observer = observer(unload(made_for).as_ref());
    let said = run(joined(&dir, 4), Some(&mut observer)).expect_err("no column 1");
    assert!(said.contains("column 1"), "{said}");
}
