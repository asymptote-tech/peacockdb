//! A probe scan pruned by a run observer on the CPU backend, the device rung's cases run where
//! every call reads real row groups: the load's batches follow the executed mapping, and the
//! answer is the unpruned one by the answer rule.

use crate::executor::{CpuBackend, run, run_observed};
use crate::test_support::{Mode, answers_meet, load_bytes};
use crate::tests::prune::{
    PruneCase, Q13, Q85, TP1_SINGLE, TP4_SINGLE, TP4_SIZED, prepare, rows_executed,
};

/// The case pruned at `mode`, whose executed mapping leaves a lane empty where `empty`.
async fn prune_holds_on_the_cpu(case: &PruneCase, mode: &Mode, empty: bool) {
    let prepared = prepare(case, mode).await;
    let what = &prepared.what;
    assert_ne!(
        prepared.executed, prepared.planned,
        "{what}: the prune keeps every planned group"
    );
    assert_eq!(
        prepared.executed.iter().any(Vec::is_empty),
        empty,
        "{what}: a lane left empty, in {:?}",
        prepared.executed
    );
    let mut observer = prepared.observer();
    let report = run_observed::<CpuBackend>(
        prepared.tree.as_ref(),
        &prepared.ctx.task_ctx(),
        None,
        None,
        Some(&mut observer),
    )
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(observer.fired, 1, "{what}: the observer pruned once");
    assert_eq!(report.in_flight_bytes, 0, "{what} ended holding batches");
    assert_eq!(
        report.executed_groups[prepared.load].as_ref(),
        Some(&prepared.executed),
        "{what}: the report's executed mapping"
    );
    let rows: Vec<Vec<u64>> = report.emitted[prepared.load]
        .iter()
        .map(|lane| lane.iter().map(|batch| batch.rows).collect())
        .collect();
    assert_eq!(
        rows,
        rows_executed(&prepared),
        "{what}: the load's batch rows"
    );
    let unpruned = run::<CpuBackend>(prepared.tree.as_ref(), &prepared.ctx.task_ctx(), None)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let (read, _) = load_bytes(prepared.tree.as_ref(), &report, what);
    let (planned, _) = load_bytes(prepared.tree.as_ref(), &unpruned, what);
    assert!(
        prepared.dropped_bytes > 0,
        "{what}: the prune drops no bytes"
    );
    assert_eq!(
        read + prepared.dropped_bytes,
        planned,
        "{what}: the loads read the executed mapping's bytes"
    );
    let answer: Vec<_> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    answers_meet("tpcds", "1", case.query, &prepared.unpruned, &answer)
        .await
        .unwrap_or_else(|e| panic!("{what}: {e}"));
}

#[tokio::test]
async fn q13_pruned_at_tp1_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_cpu(&Q13, TP1_SINGLE, false).await;
}

#[tokio::test]
async fn q13_pruned_at_tp4_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_cpu(&Q13, TP4_SINGLE, false).await;
}

#[tokio::test]
async fn q85_pruned_at_tp1_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_cpu(&Q85, TP1_SINGLE, false).await;
}

#[tokio::test]
async fn q85_pruned_at_tp4_single_leaves_two_lanes_empty_and_answers_as_unpruned() {
    prune_holds_on_the_cpu(&Q85, TP4_SINGLE, true).await;
}

#[tokio::test]
async fn q13_pruned_at_tp4_sized_leaves_a_lane_empty_and_answers_as_unpruned() {
    prune_holds_on_the_cpu(&Q13, TP4_SIZED, true).await;
}
