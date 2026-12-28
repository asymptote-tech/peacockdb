//! The new order on the device, against the CPU with the same knobs. Each case plans its query
//! at sf1 with the order alone, over the exact sidecar and the samples. The CPU's log reorders a
//! cluster, its guard keeps the ordered plan, and it holds no fallback. The two run texts are
//! equal byte for byte, and so are the two decision logs. The answer is the written plan's.

use crate::plan_text::render_run;
use crate::planner::OptimizerKnobs;
use crate::test_support::{
    Mode, ORDER_ALONE, answers_meet, mode_named, no_fallback, switched_on_the_cpu,
    switched_on_the_device,
};

async fn holds(dataset: &str, query: &str, mode: &str) {
    let mode: &Mode = mode_named(mode);
    let what = format!("{dataset}/{query} at {} with the order", mode.name);
    let device = switched_on_the_device(dataset, "1", query, mode, ORDER_ALONE).await;
    let cpu = switched_on_the_cpu(dataset, "1", query, mode, ORDER_ALONE).await;
    let log = cpu.log.text();
    no_fallback(&log).unwrap_or_else(|said| panic!("{what}: {said}"));
    assert!(
        log.contains(" verdict=reordered "),
        "{what}: no cluster reordered\n{log}"
    );
    assert!(
        log.contains("\nguard verdict=ordered "),
        "{what}: the guard keeps the written plan\n{log}"
    );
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
}

#[tokio::test]
async fn tpch_q2_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q2", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q2_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q2", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q7_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q7", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q7_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q7", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q8_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q8", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q8_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q8", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q9_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q9", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q9_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q9", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q10_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q10", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q10_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q10", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q11_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q11", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q11_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q11", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q14_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q14", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q14_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q14", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q15_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q15", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q15_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q15", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q17_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q17", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q17_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q17", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q18_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q18", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q18_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q18", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_q21_at_tp1_single_equals_the_cpu() {
    holds("tpch", "q21", "tp1_single").await;
}

#[tokio::test]
async fn tpch_q21_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "q21", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_anti_join_reorder_at_tp1_single_equals_the_cpu() {
    holds("tpch", "anti-join-reorder", "tp1_single").await;
}

#[tokio::test]
async fn tpch_anti_join_reorder_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "anti-join-reorder", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_left_join_reorder_at_tp1_single_equals_the_cpu() {
    holds("tpch", "left-join-reorder", "tp1_single").await;
}

#[tokio::test]
async fn tpch_left_join_reorder_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "left-join-reorder", "tp4_sized").await;
}

#[tokio::test]
async fn tpch_semi_join_reorder_at_tp1_single_equals_the_cpu() {
    holds("tpch", "semi-join-reorder", "tp1_single").await;
}

#[tokio::test]
async fn tpch_semi_join_reorder_at_tp4_sized_equals_the_cpu() {
    holds("tpch", "semi-join-reorder", "tp4_sized").await;
}

#[tokio::test]
async fn tpcds_q17_at_tp1_single_equals_the_cpu() {
    holds("tpcds", "q17", "tp1_single").await;
}

#[tokio::test]
async fn tpcds_q17_at_tp4_sized_equals_the_cpu() {
    holds("tpcds", "q17", "tp4_sized").await;
}

#[tokio::test]
async fn tpcds_q23_at_tp1_single_equals_the_cpu() {
    holds("tpcds", "q23", "tp1_single").await;
}

#[tokio::test]
async fn tpcds_q23_at_tp4_sized_equals_the_cpu() {
    holds("tpcds", "q23", "tp4_sized").await;
}

#[tokio::test]
async fn tpcds_q64_at_tp1_single_equals_the_cpu() {
    holds("tpcds", "q64", "tp1_single").await;
}

#[tokio::test]
async fn tpcds_q64_at_tp4_sized_equals_the_cpu() {
    holds("tpcds", "q64", "tp4_sized").await;
}

#[tokio::test]
async fn tpcds_q85_at_tp1_single_equals_the_cpu() {
    holds("tpcds", "q85", "tp1_single").await;
}

#[tokio::test]
async fn tpcds_q85_at_tp4_sized_equals_the_cpu() {
    holds("tpcds", "q85", "tp4_sized").await;
}
