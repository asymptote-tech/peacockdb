//! The build gate: a join sets its build on every lane in one step, once every lane that has
//! not set it has a batch in its build slot or a done slot.

use datafusion::common::JoinType;

use super::mock::{EmitRule, Script, spec};
use super::*;
use crate::tests::plans::*;

/// The steps at which `node` ran `SetBuild`, one entry per lane, in trace order.
fn set_build_steps(report: &RunReport, node: u32) -> Vec<u32> {
    calls(report, CallKind::SetBuild)
        .iter()
        .filter(|event| event.node == node)
        .map(|event| event.step)
        .collect()
}

/// The step at which `node` last emitted, on any lane.
fn last_emission_step(report: &RunReport, node: u32) -> u32 {
    report
        .trace
        .iter()
        .filter(|event| event.node == node && event.outputs > 0)
        .map(|event| event.step)
        .max()
        .expect("the node emitted")
}

/// Every lane of `node` set its build in one step, after `build` emitted its last batch.
fn assert_set_at_once(report: &RunReport, node: u32, build: u32, lanes: usize) {
    let steps = set_build_steps(report, node);
    assert_eq!(
        steps.len(),
        lanes,
        "every lane of node {node} set its build"
    );
    assert!(
        steps.iter().all(|step| *step == steps[0]),
        "node {node} set its build at steps {steps:?}"
    );
    assert!(
        steps[0] > last_emission_step(report, build),
        "node {node} set its build before its build side emitted its last batch"
    );
}

/// The build's lanes finish at different steps, lane 0 last: it coalesces three batches.
fn uneven_build_script() -> Script {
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
        .source("probe", vec![vec![spec(10, 80)]; 4])
}

// Pre-order: 0 unload, 1 join, 2 coalesce, 3 build source, 4 filter, 5 probe source.
#[test]
fn lanes_whose_builds_arrive_at_different_steps_set_them_in_one_step() {
    let plan = unload(join(
        coalesce_all(source("build", 4)),
        filter(source("probe", 4)),
    ));
    let report = run(plan.as_ref(), &uneven_build_script());
    assert_set_at_once(&report, 1, 2, 4);
    assert_eq!(
        rows_returned(&report),
        7,
        "each lane matched its build's rows"
    );
    assert_accounted(&report);
}

// Pre-order: 0 unload, 1 join, 2 project, 3 coalesce, 4 build source. Once lane 0 takes the
// project's batch, that slot neither holds a batch nor is done: a gate checked inside the loop
// over lanes refuses lanes 1 to 3 there.
#[test]
fn a_four_lane_build_whose_child_is_an_executor_sets_every_lane_in_one_step() {
    let plan = unload(join(
        project(coalesce_all(source("build", 4))),
        filter(source("probe", 4)),
    ));
    let report = run(plan.as_ref(), &uneven_build_script());
    assert_set_at_once(&report, 1, 2, 4);
    assert_eq!(
        rows_returned(&report),
        7,
        "each lane matched its build's rows"
    );
    assert_accounted(&report);
}

// Pre-order: 0 unload, 1 join, 2 coalesce, 3 emit, 4 build source. Lanes 1 to 3 of the
// coalesce end with no batch, so their slots are done and never hold one.
#[test]
fn a_build_with_empty_lanes_sets_every_lane_in_one_step() {
    let plan = unload(join_of(
        JoinType::Inner,
        coalesce_all(emit(source("build", 1), 4)),
        filter(source("probe", 4)),
    ));
    let script = Script::default()
        .source("build", vec![vec![spec(4, 32)]])
        .source("probe", vec![vec![spec(10, 80)]; 4])
        .with_emit(EmitRule::ToLane(0));
    let report = run(plan.as_ref(), &script);
    assert_set_at_once(&report, 1, 3, 4);
    assert_accounted(&report);
}

// Pre-order: 0 unload, 1 join, 2 coalesce, 3 interleave, 4 filter, 5 source a, 6 filter,
// 7 source b, 8 filter, 9 probe source.
#[test]
fn a_build_behind_an_interleave_sets_every_lane_in_one_step() {
    let plan = unload(join(
        coalesce_all(interleave(vec![
            filter(source("a", 4)),
            filter(source("b", 4)),
        ])),
        filter(source("probe", 4)),
    ));
    let script = Script::default()
        .source(
            "a",
            vec![
                vec![spec(1, 8)],
                vec![spec(1, 8)],
                vec![spec(1, 8)],
                vec![spec(1, 8)],
            ],
        )
        .source(
            "b",
            vec![
                vec![],
                vec![spec(1, 8)],
                vec![spec(1, 8), spec(1, 8)],
                vec![spec(1, 8), spec(1, 8), spec(1, 8)],
            ],
        )
        .source("probe", vec![vec![spec(10, 80)]; 4]);
    let report = run(plan.as_ref(), &script);
    assert_set_at_once(&report, 1, 2, 4);
    assert_eq!(
        rows_returned(&report),
        10,
        "each lane matched its build's rows"
    );
    assert_accounted(&report);
}

// Pre-order: 0 unload, 1 outer join, 2 coalesce, 3 inner join, 4 coalesce, 5 build source,
// 6 filter, 7 inner probe source, 8 filter, 9 outer probe source.
#[test]
fn nested_joins_each_set_every_lane_in_one_step() {
    let plan = unload(join(
        coalesce_all(join(
            coalesce_all(source("build", 4)),
            filter(source("inner", 4)),
        )),
        filter(source("probe", 4)),
    ));
    let script = uneven_build_script().source(
        "inner",
        vec![
            vec![spec(2, 16)],
            vec![spec(2, 16), spec(2, 16)],
            vec![],
            vec![spec(2, 16)],
        ],
    );
    let report = run(plan.as_ref(), &script);
    assert_set_at_once(&report, 3, 4, 4);
    assert_set_at_once(&report, 1, 2, 4);
    assert!(
        set_build_steps(&report, 3)[0] < set_build_steps(&report, 1)[0],
        "the inner join set its build before the outer one"
    );
    assert_accounted(&report);
}
