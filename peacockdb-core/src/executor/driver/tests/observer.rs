//! A run observer over the mock backend: the `BuildDone` it sees, the prunes it answers, the
//! refusals of a prune that could change the answer, and the executed mapping.

use datafusion::common::JoinType;

use super::mock::{AccRule, EmitRule, Script, address_of, spec};
use super::*;
use crate::executor::{
    AbiCall, AbiCalls, AbiTarget, BuildDone, ObserverAnswer, ObserverCounts, ObserverDecision,
    RunObserver, StopPoint, run_observed,
};
use crate::executor::{Region, join_regions, node_measured};
use crate::plan::{
    Batching, Expr, GpuCrossJoin, GpuHashJoin, GpuLoadParquet, GpuNestedLoopJoin, JoinFilterColumn,
    JoinSide, PlanError,
};
use crate::plan_text::{render_run, render_timings};
use crate::tests::plans::*;
use crate::wire::FbKind;

/// One `BuildDone`, as the observer saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    join: usize,
    /// Per lane, the rows of the batch in its build slot, or `None`.
    lanes: Vec<Option<u64>>,
    loads: Vec<usize>,
    stop_point: StopPoint,
    /// Every executor the backend had built at that moment, by node address.
    built: Vec<usize>,
}

/// Records each `BuildDone` and answers the decisions scripted for its join.
#[derive(Default)]
struct Watching {
    seen: Vec<Seen>,
    answers: Vec<(usize, Vec<ObserverDecision>)>,
    fails: bool,
    /// Each answer makes two ABI calls on this seq on lane 0, where set.
    calls_on: Option<u32>,
    /// Each answer reports calls for one lane fewer than its event has.
    short_calls: bool,
}

impl Watching {
    fn pruning(answers: Vec<(usize, Vec<ObserverDecision>)>) -> Self {
        Self {
            answers,
            ..Self::default()
        }
    }
}

impl RunObserver<Mock> for Watching {
    fn build_done(
        &mut self,
        event: &BuildDone<'_, Mock>,
        ctx: &Script,
    ) -> Result<ObserverAnswer, String> {
        let lanes = event.lanes.iter().map(|lane| {
            assert_eq!(
                lane.batch.map_or(0, |batch| batch.rows as u64),
                lane.rows,
                "a lane's rows are its batch's"
            );
            lane.batch.map(|batch| batch.rows as u64)
        });
        let built = ctx.built_at.lock().expect("the recording mutex");
        self.seen.push(Seen {
            join: event.join,
            lanes: lanes.collect(),
            loads: event.loads.iter().map(|(at, _)| *at).collect(),
            stop_point: event.stop_point.clone(),
            built: built.iter().map(|(address, _)| *address).collect(),
        });
        if self.fails {
            return Err("the build has no key".to_string());
        }
        let lanes = event.lanes.len() - usize::from(self.short_calls);
        let mut calls = vec![AbiCalls::armed(self.calls_on.is_some()); lanes];
        if let Some(seq) = self.calls_on {
            for _ in 0..2 {
                calls[0].record(AbiCall {
                    seq,
                    target: AbiTarget::Node(FbKind::Filter),
                    call_index: 0,
                    in_rows: 0,
                    in_bytes: 0,
                    out_rows: 0,
                    out_bytes: 0,
                });
            }
        }
        let decisions = self
            .answers
            .iter()
            .filter(|(join, _)| *join == event.join)
            .flat_map(|(_, decisions)| decisions.clone())
            .collect();
        Ok(ObserverAnswer { decisions, calls })
    }
}

fn observed(
    plan: &dyn GpuNode,
    script: &Script,
    observer: &mut Watching,
) -> Result<RunReport, RunError> {
    run_observed::<Mock>(plan, script, None, None, Some(observer))
}

fn prune(load: usize, row_groups: &[u32]) -> ObserverDecision {
    ObserverDecision::Prune {
        load,
        row_groups: row_groups.to_vec(),
    }
}

// -- the event -------------------------------------------------------------------------

/// Pre-order: 0 unload, 1 outer join, 2 coalesce, 3 inner join, 4 coalesce, 5 build source,
/// 6 filter, 7 inner probe source, 8 filter, 9 outer probe source.
fn nested_joins() -> Box<dyn GpuNode> {
    unload(join(
        coalesce_all(join(
            coalesce_all(source("build", 4)),
            filter(source("inner", 4)),
        )),
        filter(source("probe", 4)),
    ))
}

fn nested_script() -> Script {
    Script::default()
        .source(
            "build",
            vec![
                vec![spec(1, 8), spec(1, 8), spec(1, 8)],
                vec![spec(1, 8), spec(1, 8)],
                vec![spec(1, 8)],
                vec![spec(1, 8)],
            ],
        )
        .source("inner", vec![vec![spec(2, 16)]; 4])
        .source("probe", vec![vec![spec(10, 80)]; 4])
}

#[test]
fn a_build_done_fires_once_per_join_before_any_set_build_with_every_lanes_batch() {
    let plan = nested_joins();
    let script = nested_script();
    let mut watching = Watching::default();
    let report = observed(plan.as_ref(), &script, &mut watching).expect("the plan runs");
    let index = PlanIndex::build(plan.as_ref()).expect("the plan indexes");
    let joins: Vec<usize> = watching.seen.iter().map(|seen| seen.join).collect();
    assert_eq!(joins, vec![3, 1], "the inner join's build is done first");
    assert_eq!(
        watching.seen[0].lanes,
        vec![Some(3), Some(2), Some(1), Some(1)]
    );
    assert_eq!(
        watching.seen[1].lanes,
        vec![Some(2), Some(2), Some(1), Some(1)]
    );
    assert_eq!(watching.seen[0].loads, vec![7]);
    assert_eq!(watching.seen[1].loads, vec![9]);
    for seen in &watching.seen {
        let join = address_of(index.nodes[seen.join].node);
        assert!(
            !seen.built.contains(&join),
            "join {} had a lane built, so set, at its BuildDone",
            seen.join
        );
    }
    assert_eq!(
        report.observed,
        ObserverCounts {
            build_dones: 2,
            prunes: 0,
            row_groups_dropped: 0,
        }
    );
    let joins: Vec<(usize, usize)> = report
        .observer_calls
        .iter()
        .map(|calls| (calls.join, calls.lanes.len()))
        .collect();
    assert_eq!(
        joins,
        vec![(3, 4), (1, 4)],
        "each event's join, one entry per lane"
    );
    assert!(report.executed_groups.iter().all(Option::is_none));
}

/// Pre-order: 0 unload, 1 join, 2 coalesce, 3 emit, 4 build source, 5 filter, 6 probe source.
#[test]
fn a_build_lane_that_ended_with_no_batch_is_seen_as_none() {
    let plan = unload(join(
        coalesce_all(emit(source("build", 1), 4)),
        filter(source("probe", 4)),
    ));
    let script = Script::default()
        .source("build", vec![vec![spec(4, 32)]])
        .source("probe", vec![vec![spec(10, 80)]; 4])
        .with_emit(EmitRule::ToLane(0));
    let mut watching = Watching::default();
    observed(plan.as_ref(), &script, &mut watching).expect("the plan runs");
    assert_eq!(watching.seen.len(), 1);
    assert_eq!(watching.seen[0].lanes, vec![Some(4), None, None, None]);
}

#[test]
fn the_stop_point_names_the_builds_a_stop_may_keep() {
    let plan = nested_joins();
    let mut watching = Watching::default();
    observed(plan.as_ref(), &nested_script(), &mut watching).expect("the plan runs");
    assert_eq!(
        watching.seen[0].stop_point,
        StopPoint {
            builds: vec![3],
            covered: vec![3, 4, 5],
            elsewhere: false,
        },
        "at the inner build only its own subtree has run"
    );
    assert_eq!(
        watching.seen[1].stop_point,
        StopPoint {
            builds: vec![1],
            covered: vec![1, 2, 3, 4, 5, 6, 7],
            elsewhere: false,
        },
        "the inner join has probed, so only the outer build is kept, and it covers the inner"
    );
}

/// Pre-order: 0 unload, 1 union, 2 join a, 3 coalesce, 4 source a, 5 source fa, 6 join b,
/// 7 coalesce, 8 source b, 9 source fb.
#[test]
fn a_node_that_ran_outside_the_kept_builds_is_started_elsewhere() {
    let plan = unload(union(vec![
        join(coalesce_all(source("a", 1)), source("fa", 1)),
        join(coalesce_all(source("b", 1)), source("fb", 1)),
    ]));
    let script = Script::default()
        .source("a", vec![vec![spec(1, 8)]])
        .source("fa", vec![vec![spec(4, 32)]])
        .source("b", vec![vec![spec(1, 8)]])
        .source("fb", vec![vec![spec(4, 32)]]);
    let mut watching = Watching::default();
    observed(plan.as_ref(), &script, &mut watching).expect("the plan runs");
    let b = watching
        .seen
        .iter()
        .find(|seen| seen.join == 6)
        .expect("join b fired");
    assert!(b.stop_point.builds.contains(&6));
    assert!(
        b.stop_point.elsewhere,
        "the other branch has probed by then: {:?}",
        b.stop_point
    );
}

/// The build-side coalesces journal an init call on seq 0 on every lane, before the inner
/// join's `BuildDone` and between the two events. One batch per build lane, so each coalesce
/// still gives its join one build batch.
#[test]
fn an_observers_calls_share_the_seq_counter_with_the_plans_and_are_reported_apart() {
    let plan = nested_joins();
    let script = Script::default()
        .source("build", vec![vec![spec(1, 8)]; 4])
        .source("inner", vec![vec![spec(2, 16)]; 4])
        .source("probe", vec![vec![spec(10, 80)]; 4])
        .with_accumulator(AccRule::Init { keyless: true });
    let mut watching = Watching {
        calls_on: Some(0),
        ..Watching::default()
    };
    let report = observed(plan.as_ref(), &script, &mut watching).expect("the plan runs");
    let indices = |calls: &AbiCalls| -> Vec<u64> {
        calls
            .recorded()
            .unwrap_or_default()
            .iter()
            .filter(|call| call.seq == 0)
            .map(|call| call.call_index)
            .collect()
    };
    let observers: Vec<Vec<u64>> = report
        .observer_calls
        .iter()
        .map(|calls| indices(&calls.lanes[0]))
        .collect();
    assert_eq!(
        observers,
        vec![vec![4, 5], vec![10, 11]],
        "each event after its coalesce"
    );
    assert!(
        report
            .observer_calls
            .iter()
            .all(|calls| calls.lanes[1..].iter().all(|lane| indices(lane).is_empty())),
        "the calls stay on the lane that made them"
    );
    let mut every: Vec<u64> = report
        .abi_calls
        .iter()
        .flatten()
        .flatten()
        .flat_map(indices)
        .chain(observers.iter().flatten().copied())
        .collect();
    assert!(
        every.len() > 4,
        "the plan's nodes call on seq 0 too: {every:?}"
    );
    every.sort_unstable();
    let expected: Vec<u64> = (0..every.len() as u64).collect();
    assert_eq!(
        every, expected,
        "one counter numbers the plan's and the observer's calls on a seq: {observers:?}"
    );
}

/// Every call the run journalled, the plan's and the observer's, answered by one region each:
/// a plan's at 1 µs on the device, an observer's at 100.
fn regions_for_every_call(report: &RunReport) -> Vec<Region> {
    let region = |call: &AbiCall, device_us: u64| Region {
        seq: call.seq,
        partition: 0,
        call_index: call.call_index,
        host_us: device_us,
        device_us,
    };
    let plans = report.abi_calls.iter().flatten().flatten();
    let observers = report.observer_calls.iter().flat_map(|calls| &calls.lanes);
    plans
        .flat_map(|made| {
            made.recorded()
                .unwrap_or_default()
                .iter()
                .map(|c| region(c, 1))
        })
        .chain(observers.flat_map(|made| {
            made.recorded()
                .unwrap_or_default()
                .iter()
                .map(|c| region(c, 100))
        }))
        .collect()
}

#[test]
fn the_join_of_regions_claims_the_observers_calls_into_a_total_apart_from_the_nodes() {
    let plan = nested_joins();
    let script = Script::default()
        .source("build", vec![vec![spec(1, 8)]; 4])
        .source("inner", vec![vec![spec(2, 16)]; 4])
        .source("probe", vec![vec![spec(10, 80)]; 4])
        .with_accumulator(AccRule::Init { keyless: true });
    let mut watching = Watching {
        calls_on: Some(0),
        ..Watching::default()
    };
    let report = observed(plan.as_ref(), &script, &mut watching).expect("the plan runs");
    let regions = regions_for_every_call(&report);
    let times = join_regions(&report, &regions).expect("every region is claimed");
    let observer = times.observer().expect("the observer made calls");
    assert_eq!(observer.regions, 4, "two calls at each of two events");
    assert_eq!(observer.device_us, 400);
    let nodes: u64 = (0..times.nodes())
        .filter_map(|node| node_measured(&times, node))
        .map(|measured| measured.device_us)
        .sum();
    assert_eq!(
        nodes as usize,
        regions.len() - 4,
        "no node is charged for the observer's calls"
    );
}

#[test]
fn the_join_of_regions_of_a_run_whose_observer_made_no_call_has_no_observer_total() {
    let plan = nested_joins();
    let mut watching = Watching::default();
    let report = observed(plan.as_ref(), &nested_script(), &mut watching).expect("the run");
    assert_eq!(report.observed.build_dones, 2);
    let times = join_regions(&report, &[]).expect("nothing was journalled and nothing measured");
    assert_eq!(times.observer(), None);
}

#[test]
fn an_observers_err_fails_the_run_naming_the_join() {
    let plan = nested_joins();
    let mut watching = Watching {
        fails: true,
        ..Watching::default()
    };
    match observed(plan.as_ref(), &nested_script(), &mut watching) {
        Err(RunError::CallFailed(said)) => {
            assert!(said.contains("GpuHashJoin 3"), "{said}");
            assert!(said.contains("the build has no key"), "{said}");
        }
        other => panic!("expected the run to fail at the inner join, got {other:?}"),
    }
}

#[test]
fn an_answer_with_calls_for_another_lane_count_fails_the_run_naming_the_join() {
    let plan = nested_joins();
    let mut watching = Watching {
        calls_on: Some(0),
        short_calls: true,
        ..Watching::default()
    };
    match observed(plan.as_ref(), &nested_script(), &mut watching) {
        Err(RunError::Protocol(said)) => {
            assert!(said.contains("GpuHashJoin 3"), "{said}");
            assert!(said.contains("3 lanes of 4"), "{said}");
        }
        other => panic!("expected the run to be refused at the inner join, got {other:?}"),
    }
}

/// The gate's step sets every lane's build, so no plan delivers a join's event twice. The two
/// deliveries here stand for a step after which every lane of the join is still unset.
#[test]
fn a_build_done_fires_once_per_join_where_its_lanes_stay_unset_after_the_event() {
    let plan = pruned_plan(JoinType::Inner);
    let script = pruned_script();
    let mut watching = Watching::default();
    let mut driver = Driver::<Mock>::new(plan.as_ref(), &script, None)
        .expect("the plan indexes")
        .with_observer(&mut watching);
    driver.seed().expect("the limits settle");
    for _ in 0..2 {
        assert!(
            driver.deliver_build_done(1).is_ok(),
            "the event is delivered"
        );
    }
    assert_eq!(driver.observed_counts().build_dones, 1);
    drop(driver);
    assert_eq!(watching.seen.len(), 1, "the observer saw the join once");
}

#[test]
fn a_run_with_no_observer_builds_no_event_and_counts_nothing() {
    let report = run(nested_joins().as_ref(), &nested_script());
    assert_eq!(report.observed, ObserverCounts::default());
    assert!(report.observer_calls.is_empty());
    assert!(report.executed_groups.iter().all(Option::is_none));
}

// -- the override -------------------------------------------------------------------------

/// Pre-order: 0 unload, 1 join, 2 coalesce, 3 dim source, 4 fact source. The fact table reads
/// eight row groups over two lanes, one batch each.
fn pruned_plan(join_type: JoinType) -> Box<dyn GpuNode> {
    unload(join_of(join_type, coalesce_all(source("dim", 2)), fact()))
}

fn fact() -> Box<dyn GpuNode> {
    mapped(
        "fact",
        vec![vec![vec![0, 1, 2, 3]], vec![vec![4, 5, 6, 7]]],
        Batching::Off,
    )
}

fn pruned_script() -> Script {
    Script::default()
        .source("dim", vec![vec![spec(1, 8)]; 2])
        .mapped("fact", 100)
}

const FACT: usize = 4;

/// Per lane, the rows of each batch `node` emitted.
fn batch_rows(report: &RunReport, node: usize) -> Vec<Vec<u64>> {
    report.emitted[node]
        .iter()
        .map(|lane| lane.iter().map(|batch| batch.rows).collect())
        .collect()
}

#[test]
fn a_pruned_load_reads_its_survivors_partitioned_again_over_its_lanes() {
    let plan = pruned_plan(JoinType::Inner);
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[1, 2, 6])])]);
    let script = pruned_script();
    let report = observed(plan.as_ref(), &script, &mut watching).expect("the run");
    let executed = vec![vec![vec![1]], vec![vec![2, 6]]];
    assert_eq!(report.executed_groups[FACT], Some(executed));
    let mut given: Vec<(usize, Vec<Vec<u32>>)> = script
        .mappings_given
        .lock()
        .expect("the recording mutex")
        .iter()
        .filter(|(table, _, _)| table == "fact")
        .map(|(_, lane, groups)| (*lane, groups.clone()))
        .collect();
    given.sort();
    assert_eq!(
        given,
        vec![(0, vec![vec![1]]), (1, vec![vec![2, 6]])],
        "the driver builds each lane of the load from the executed mapping"
    );
    assert_eq!(batch_rows(&report, FACT), vec![vec![100], vec![200]]);
    assert_eq!(
        report.observed,
        ObserverCounts {
            build_dones: 1,
            prunes: 1,
            row_groups_dropped: 5,
        }
    );
    assert_accounted(&report);
}

#[test]
fn the_run_text_prints_the_executed_mapping_on_the_loads_figure_line() {
    let plan = pruned_plan(JoinType::Inner);
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[1, 2, 6])])]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    let text = render_run(plan.as_ref(), &report);
    let lines: Vec<&str> = text.lines().collect();
    let load = lines
        .iter()
        .position(|line| line.contains("table=fact"))
        .expect("the load's node line");
    assert!(
        lines[load].contains("partition_groups=[[[0,1,2,3]],[[4,5,6,7]]]"),
        "the node line keeps the planned mapping: {}",
        lines[load]
    );
    assert_eq!(
        lines[load + 1].trim(),
        "in_rows=[] batch_rows=[[100],[200]] batch_bytes=[[800],[1600]] \
         executed_groups=[[[1]],[[2,6]]]"
    );
    let unpruned = render_run(plan.as_ref(), &run(plan.as_ref(), &pruned_script()));
    assert!(
        !unpruned.contains("executed_groups="),
        "a load that read its planned mapping prints none"
    );
}

#[test]
fn the_benchmark_text_prints_the_executed_mapping_on_the_loads_figure_line() {
    let plan = pruned_plan(JoinType::Inner);
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[1, 2, 6])])]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    let times = join_regions(&report, &[]).expect("nothing was journalled and nothing measured");
    let text = render_timings(plan.as_ref(), &times, &report);
    let lines: Vec<&str> = text.lines().collect();
    let load = lines
        .iter()
        .position(|line| line.contains("table=fact"))
        .expect("the load's node line");
    assert!(
        lines[load].contains("partition_groups=[[[0,1,2,3]],[[4,5,6,7]]]"),
        "the node line keeps the planned mapping: {}",
        lines[load]
    );
    assert!(
        lines[load + 1].ends_with(
            "batch_rows=[[100],[200]] batch_bytes=[[800],[1600]] executed_groups=[[[1]],[[2,6]]]"
        ),
        "the figure line ends with the executed mapping: {}",
        lines[load + 1]
    );
}

#[test]
fn two_decisions_from_one_build_keep_the_groups_both_keep() {
    let plan = pruned_plan(JoinType::Inner);
    let decisions = vec![prune(FACT, &[0, 1, 2, 5]), prune(FACT, &[1, 2, 3, 4, 5])];
    let mut watching = Watching::pruning(vec![(1, decisions)]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    assert_eq!(
        report.executed_groups[FACT],
        Some(vec![vec![vec![1]], vec![vec![2, 5]]])
    );
    assert_eq!(report.observed.prunes, 2);
    assert_eq!(report.observed.row_groups_dropped, 5);
}

/// Pre-order: 0 unload, 1 outer join, 2 coalesce, 3 dim a, 4 inner join, 5 coalesce, 6 dim b,
/// 7 fact. The fact table is in both joins' probe regions.
#[test]
fn two_builds_reaching_one_load_keep_the_groups_both_keep() {
    let plan = unload(join(
        coalesce_all(source("a", 2)),
        join(
            coalesce_all(source("b", 2)),
            mapped(
                "fact",
                vec![vec![vec![0, 1, 2, 3]], vec![vec![4, 5, 6, 7]]],
                Batching::Off,
            ),
        ),
    ));
    let script = Script::default()
        .source("a", vec![vec![spec(1, 8)]; 2])
        .source("b", vec![vec![spec(1, 8)]; 2])
        .mapped("fact", 100);
    let mut watching = Watching::pruning(vec![
        (1, vec![prune(7, &[0, 1, 2, 5])]),
        (4, vec![prune(7, &[1, 2, 3])]),
    ]);
    let report = observed(plan.as_ref(), &script, &mut watching).expect("the run");
    let joins: Vec<usize> = watching.seen.iter().map(|seen| seen.join).collect();
    assert_eq!(joins, vec![1, 4], "the outer build is done first");
    assert_eq!(
        report.executed_groups[7],
        Some(vec![vec![vec![1]], vec![vec![2]]])
    );
    assert_eq!(batch_rows(&report, 7), vec![vec![100], vec![100]]);
    assert_eq!(report.observed.row_groups_dropped, 6);
}

#[test]
fn a_load_with_no_survivor_keeps_its_lanes_each_empty() {
    let plan = pruned_plan(JoinType::Inner);
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[])])]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    assert_eq!(
        report.executed_groups[FACT],
        Some(vec![Vec::new(), Vec::new()])
    );
    assert_eq!(
        batch_rows(&report, FACT),
        vec![Vec::<u64>::new(), Vec::new()]
    );
    assert_eq!(report.observed.row_groups_dropped, 8);
    assert_eq!(rows_returned(&report), 0);
    assert_accounted(&report);
}

/// A sized load keeps each batch less its dropped groups, and a lane all of whose batches are
/// dropped is left empty.
#[test]
fn a_pruned_sized_load_keeps_its_batches_less_the_dropped_groups() {
    let plan = unload(join(
        coalesce_all(source("dim", 2)),
        mapped(
            "fact",
            vec![vec![vec![0, 1], vec![2, 3]], vec![vec![4, 5], vec![6, 7]]],
            Batching::Sized {
                target_batch_bytes: 1600,
            },
        ),
    ));
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[1, 6, 7])])]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    assert_eq!(
        report.executed_groups[FACT],
        Some(vec![vec![vec![1]], vec![vec![6, 7]]])
    );
    let mut watching = Watching::pruning(vec![(1, vec![prune(FACT, &[6])])]);
    let report = observed(plan.as_ref(), &pruned_script(), &mut watching).expect("the run");
    assert_eq!(
        report.executed_groups[FACT],
        Some(vec![Vec::new(), vec![vec![6]]])
    );
    assert_eq!(batch_rows(&report, FACT), vec![vec![], vec![100]]);
}

// -- the refusals ---------------------------------------------------------------------------

fn refused(
    plan: &dyn GpuNode,
    script: &Script,
    join: usize,
    decision: ObserverDecision,
    says: &str,
) {
    let mut watching = Watching::pruning(vec![(join, vec![decision])]);
    protocol_error(observed(plan, script, &mut watching), says);
}

#[test]
fn a_prune_of_a_node_that_is_not_a_load_is_refused() {
    let plan = pruned_plan(JoinType::Inner);
    refused(
        plan.as_ref(),
        &pruned_script(),
        1,
        prune(0, &[0]),
        "is not a load",
    );
}

#[test]
fn a_prune_of_a_load_outside_the_probe_region_is_refused() {
    let plan = pruned_plan(JoinType::Inner);
    refused(
        plan.as_ref(),
        &pruned_script(),
        1,
        prune(3, &[0]),
        "probe region",
    );
}

#[test]
fn a_prune_under_a_join_that_keeps_unmatched_probe_rows_is_refused() {
    for join_type in [JoinType::Right, JoinType::Full, JoinType::RightAnti] {
        let plan = pruned_plan(join_type);
        refused(
            plan.as_ref(),
            &pruned_script(),
            1,
            prune(FACT, &[0]),
            "unmatched probe rows",
        );
    }
}

#[test]
fn a_prune_under_null_equal_keys_is_refused() {
    let plan = unload(Box::new(GpuHashJoin::new(
        coalesce_all(source("dim", 2)),
        mapped(
            "fact",
            vec![vec![vec![0, 1, 2, 3]], vec![vec![4, 5, 6, 7]]],
            Batching::Off,
        ),
        JoinType::Inner,
        vec![(0, 0)],
        None,
        Vec::new(),
        true,
        None,
        schema(),
    )));
    refused(
        plan.as_ref(),
        &pruned_script(),
        1,
        prune(FACT, &[0]),
        "NULL-equal",
    );
}

#[test]
fn a_prune_naming_a_group_outside_the_planned_mapping_is_refused() {
    let plan = pruned_plan(JoinType::Inner);
    refused(
        plan.as_ref(),
        &pruned_script(),
        1,
        prune(FACT, &[1, 9]),
        "row group 9",
    );
}

/// A join with no key runs one lane: one dim batch, and the fact table's four row groups.
fn keyless_script() -> Script {
    Script::default()
        .source("dim", vec![vec![spec(1, 8)]])
        .mapped("fact", 100)
}

fn one_lane_fact() -> Box<dyn GpuNode> {
    mapped("fact", vec![vec![vec![0, 1, 2, 3]]], Batching::Off)
}

/// A nested-loop join has no build key, so no key range of its build applies to the probe side.
#[test]
fn a_prune_under_a_nested_loop_join_is_refused() {
    let plan = unload(Box::new(GpuNestedLoopJoin::new(
        coalesce_all(source("dim", 1)),
        one_lane_fact(),
        JoinType::Inner,
        Expr::column(0, "k"),
        vec![JoinFilterColumn {
            side: JoinSide::Build,
            index: 0,
        }],
        None,
        schema(),
    )));
    refused(
        plan.as_ref(),
        &keyless_script(),
        1,
        prune(FACT, &[0]),
        "nested loop join has no build key",
    );
}

/// A cross join has no build key, and with a build row it keeps every probe row.
#[test]
fn a_prune_under_a_cross_join_is_refused() {
    let plan = unload(Box::new(GpuCrossJoin::new(
        coalesce_all(source("dim", 1)),
        one_lane_fact(),
        None,
        schema(),
    )));
    refused(
        plan.as_ref(),
        &keyless_script(),
        1,
        prune(FACT, &[0]),
        "cross join has no build key",
    );
}

/// Pre-order: 0 unload, 1 join, 2 coalesce, 3 dim, 4 union, 5 buffer, 6 s, 7 buffer. The one
/// source `s` is read twice inside the probe region.
#[test]
fn a_prune_of_a_shared_source_is_refused() {
    let s = shared("s", 1);
    let plan = unload(join(
        coalesce_all(source("dim", 2)),
        union(vec![buffer(read(&s)), buffer(read(&s))]),
    ));
    let script = Script::default()
        .source("dim", vec![vec![spec(1, 8)]; 2])
        .source("s", vec![vec![spec(4, 32)]]);
    refused(plan.as_ref(), &script, 1, prune(6, &[0]), "2 readers");
}

// -- the mapping a lane reads ---------------------------------------------------------------

/// Pre-order: 0 unload, 1 fact. The load runs two lanes and its mapping has one.
#[test]
fn a_load_lane_its_mapping_does_not_have_is_refused() {
    let mut load = fact()
        .into_any_box()
        .downcast::<GpuLoadParquet>()
        .expect("mapped builds a loader");
    load.partition_groups.truncate(1);
    let plan = unload(load);
    match run_with(plan.as_ref(), &pruned_script(), None) {
        Err(RunError::Backend(PlanError::Invalid(said))) => assert!(
            said.contains("lane 1 of a scan the partitioner mapped into 1 lanes"),
            "{said}"
        ),
        other => panic!("expected the lane to be refused, got {other:?}"),
    }
}
