//! A probe scan pruned on a device by a run observer: its mapping replaced at its join's
//! `BuildDone`, before the scan's first call, needs no device call of its own. It holds when the
//! executed mapping differs from the planned one, the scan calls recorded read exactly the
//! executed mapping, lane by lane and batch by batch, each batch the rows of its groups, and the
//! answer is the unpruned run's by the answer rule.

use crate::test_support::{
    Mode, answer_on_the_device, answers_meet, batches_to_sorted_str, observed_on_the_device,
};
use crate::tests::gpu_tests::measuring::Measuring;
use crate::tests::prune::{
    PruneCase, Q13, Q85, TP1_SINGLE, TP4_SINGLE, TP4_SIZED, prepare, rows_executed,
};
use crate::wire::join_scratch_bytes;

async fn prune_holds_on_the_device(case: &PruneCase, mode: &Mode) {
    let prepared = prepare(case, mode).await;
    let (what, load) = (&prepared.what, prepared.load);
    assert_ne!(
        prepared.executed, prepared.planned,
        "{what}: the prune keeps every planned group"
    );
    let tree = prepared.tree.as_ref();
    let join_scratch = join_scratch_bytes(&mode.knobs_for("tpcds"));
    let unpruned = answer_on_the_device(tree, join_scratch, what);
    let mut observer = prepared.observer();
    let report = {
        let _measuring = Measuring::on();
        observed_on_the_device(tree, join_scratch, &mut observer, what)
    };
    assert_eq!(observer.fired, 1, "{what}: the observer pruned once");
    let read: Vec<Vec<Vec<u32>>> = report.abi_calls[load]
        .iter()
        .map(|lane| {
            lane.iter()
                .map(|made| match made.row_groups() {
                    Some([Some(groups)]) => groups.clone(),
                    other => panic!("{what}: a scan call recorded as {other:?}"),
                })
                .collect()
        })
        .collect();
    assert!(group_count(&read) > 0, "{what}: no scan call was recorded");
    assert_eq!(
        read,
        prepared.executed,
        "{what}: the scan read {} row groups, planned {}, executed {}",
        group_count(&read),
        group_count(&prepared.planned),
        group_count(&prepared.executed)
    );
    let rows: Vec<Vec<u64>> = report.emitted[load]
        .iter()
        .map(|lane| lane.iter().map(|batch| batch.rows).collect())
        .collect();
    assert_eq!(
        rows,
        rows_executed(&prepared),
        "{what}: the load's batch rows"
    );
    let answer: Vec<_> = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    answers_meet("tpcds", "1", case.query, &unpruned, &answer)
        .await
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    // The case's figures, for the run's log.
    println!(
        "prune: {what}: planned={:?} executed={:?} read={read:?} rows={rows:?}\n\
         prune: {what}: answer\n{}",
        prepared.planned,
        prepared.executed,
        batches_to_sorted_str(&answer)
    );
}

/// How many row groups a mapping reads, over every lane and batch.
fn group_count(mapping: &[Vec<Vec<u32>>]) -> usize {
    mapping.iter().flatten().map(Vec::len).sum()
}

#[tokio::test]
async fn q13_pruned_on_the_device_at_tp1_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_device(&Q13, TP1_SINGLE).await;
}

#[tokio::test]
async fn q13_pruned_on_the_device_at_tp4_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_device(&Q13, TP4_SINGLE).await;
}

#[tokio::test]
async fn q85_pruned_on_the_device_at_tp1_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_device(&Q85, TP1_SINGLE).await;
}

#[tokio::test]
async fn q85_pruned_on_the_device_at_tp4_single_reads_its_survivors_and_answers_as_unpruned() {
    prune_holds_on_the_device(&Q85, TP4_SINGLE).await;
}

#[tokio::test]
async fn q13_pruned_on_the_device_at_tp4_sized_with_a_lane_empty_answers_as_unpruned() {
    prune_holds_on_the_device(&Q13, TP4_SIZED).await;
}
