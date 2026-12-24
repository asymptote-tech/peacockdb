//! What a build's key holds, read on the device by `peacock_key_summary` and on the CPU by the
//! reducer. The two summaries are equal: for each type and each edge over uploaded lanes, and for
//! each build of the corpus at sf1, where the count of builds is the count in
//! `llm-wiki/artifacts/key-stats/builds.tsv`. A measured run whose observer reads every build
//! records what the same run without the observer records. A refused reading leaves the session.

use datafusion::arrow::datatypes::DataType;
use datafusion::arrow::record_batch::RecordBatch;

use super::device::Device;
use super::harness_cases::empty_plan;
use super::measuring::Measuring;
use crate::executor::{
    AbiCall, AbiTarget, CpuBackend, CpuBatch, GpuBackend, GpuBatch, KeyReader, Measurements,
    RowRange, RunReport, join_regions, key_type_has_summary, node_measured,
};
use crate::plan_text::render_run;
use crate::test_support::{
    batches_to_sorted_str, measured_on_the_device, mode_named, observed_on_the_device, plan_at,
};
use crate::tests::key_stats::{
    BuildKey, Counts, ReadEvery, build_keys, corpus_queries, edge_cases, four_lanes, in_key_order,
    read_lanes, read_on_the_cpu, recorded_counts, type_batches,
};
use crate::wire::{AbiSymbol, Seq, join_scratch_bytes};

fn on_the_device(device: &Device, lanes: &[Option<RecordBatch>]) -> Vec<Option<GpuBatch>> {
    lanes
        .iter()
        .map(|lane| lane.as_ref().map(|batch| device.upload_as_held(batch)))
        .collect()
}

fn on_the_cpu(lanes: &[Option<RecordBatch>]) -> Vec<Option<CpuBatch>> {
    lanes
        .iter()
        .map(|lane| lane.clone().map(CpuBatch::new))
        .collect()
}

#[test]
fn each_type_reads_alike_on_both_backends_over_one_lane_and_four() {
    let device = Device::open(&empty_plan());
    for (cut, batch) in type_batches() {
        for lanes in [vec![Some(batch.clone())], four_lanes(&batch)] {
            let cpu_lanes = on_the_cpu(&lanes);
            let gpu_lanes = on_the_device(&device, &lanes);
            for (column, field) in batch.schema().fields().iter().enumerate() {
                let declared = field.data_type();
                let what = format!(
                    "{} ({declared}), {cut}, {} lanes",
                    field.name(),
                    lanes.len()
                );
                let cpu = read_lanes::<CpuBackend>(&cpu_lanes, column, declared)
                    .unwrap_or_else(|e| panic!("{what} on the cpu: {e}"));
                let gpu = read_lanes::<GpuBackend>(&gpu_lanes, column, declared)
                    .unwrap_or_else(|e| panic!("{what} on the device: {e}"));
                assert_eq!(gpu, cpu, "{what}");
                assert_eq!(gpu.is_some(), key_type_has_summary(declared), "{what}");
            }
        }
    }
}

#[test]
fn the_edges_read_alike_on_both_backends() {
    let device = Device::open(&empty_plan());
    for case in edge_cases() {
        let gpu =
            read_lanes::<GpuBackend>(&on_the_device(&device, &case.lanes), 0, &DataType::Int64);
        assert_eq!(gpu, Ok(Some(case.expected)), "{}", case.name);
    }
}

#[test]
fn a_refused_reading_leaves_the_session_and_the_batch_standing() {
    let device = Device::open(&empty_plan());
    let (_, batch) = type_batches().remove(1);
    let schema = batch.schema();
    let at = |name: &str| schema.index_of(name).expect("a key-stats column");
    let gpu = device.upload_as_held(&batch);
    let past = GpuBackend::read_key(&gpu, batch.num_columns(), &DataType::Int64)
        .expect_err("no such column");
    assert!(past.contains("column"), "{past}");
    let float = GpuBackend::read_key(&gpu, at("f64"), &DataType::Int64)
        .expect_err("the device holds a FLOAT64, which cuDF names `double`");
    assert!(float.contains("a double column"), "{float}");
    let (after, _) = GpuBackend::read_key(&gpu, at("k64"), &DataType::Int64)
        .expect("one more call on the same session");
    let (cpu, _) = CpuBackend::read_key(&CpuBatch::new(batch.clone()), at("k64"), &DataType::Int64)
        .expect("the cpu reads it");
    assert_eq!(after, cpu);
    let fetched = device
        .fetch(gpu, RowRange::WHOLE, Some(schema.as_ref()))
        .expect("the batch still exports")
        .expect("rows");
    assert_eq!(fetched.num_rows(), batch.num_rows());
}

/// Every corpus query of `dataset` at `mode`, its builds read on the CPU and on the device: each
/// build key once on each, equal summaries, and the counts the artifact holds.
async fn every_build_reads_alike_on_both_backends(dataset: &str, mode: &str) {
    let mode = mode_named(mode);
    let join_scratch = join_scratch_bytes(&mode.knobs_for(dataset));
    let mut counts = Counts {
        queries: 0,
        builds: 0,
        keys: 0,
    };
    for query in corpus_queries(dataset, mode) {
        let what = format!("{dataset}/{query} at {}", mode.name);
        let (keys, cpu) = read_on_the_cpu(dataset, &query, mode).await;
        let (_ctx, tree) = plan_at(dataset, "1", &query, mode).await;
        let mut observer = ReadEvery::<GpuBackend>::new(keys.clone());
        observed_on_the_device(tree.as_ref(), join_scratch, &mut observer, &what);
        let gpu = in_key_order(&keys, observer.reads);
        let read: Vec<BuildKey> = gpu.iter().map(|read| read.key.clone()).collect();
        assert_eq!(read, keys, "{what}: each build key once");
        assert_eq!(gpu, in_key_order(&keys, cpu), "{what}");
        counts.add(&keys);
    }
    assert_eq!(
        counts,
        recorded_counts(dataset, mode),
        "{dataset} at {}: the artifact's counts",
        mode.name
    );
}

macro_rules! every_build_reads_alike_on_both_backends {
    ($($dataset:ident: $($mode:ident),+;)+) => {
        $($(
            paste::paste! {
                #[tokio::test]
                async fn [<every_build_of_ $dataset _at_ $mode _reads_alike_on_both_backends>]() {
                    every_build_reads_alike_on_both_backends(
                        stringify!($dataset),
                        stringify!($mode),
                    )
                    .await;
                }
            }
        )+)+
    };
}

every_build_reads_alike_on_both_backends! {
    tpch: tp1_single, tp1_rowgroup, tp4_single, tp4_rowgroup, tp4_sized;
    tpcds: tp1_single, tp1_rowgroup, tp4_single, tp4_rowgroup, tp4_sized;
}

type CallWithoutTime = (Seq, AbiTarget, (u64, u64), (u64, u64));

/// Per node, per lane, each call's seq, symbol, and rows and bytes in and out. Not its index:
/// the observer's calls take indices from the counter of the seq they read.
fn calls_without_times(report: &RunReport) -> Vec<Vec<Vec<CallWithoutTime>>> {
    report
        .abi_calls
        .iter()
        .map(|lanes| {
            lanes
                .iter()
                .map(|made| {
                    made.iter()
                        .flat_map(|calls| calls.recorded().unwrap_or_default())
                        .map(|call| {
                            let rows = (call.in_rows, call.out_rows);
                            (call.seq, call.target, rows, (call.in_bytes, call.out_bytes))
                        })
                        .collect()
                })
                .collect()
        })
        .collect()
}

/// A measured device run of `query` with an observer that reads every build, against the same
/// run without it.
async fn reading_every_build_changes_nothing_the_run_records(
    dataset: &str,
    query: &str,
    mode: &str,
) {
    let mode = mode_named(mode);
    let what = format!("{dataset}/{query} at {}", mode.name);
    let join_scratch = join_scratch_bytes(&mode.knobs_for(dataset));
    let (_ctx, tree) = plan_at(dataset, "1", query, mode).await;
    let keys = build_keys(tree.as_ref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert!(!keys.is_empty(), "{what}: no build key");
    let _measuring = Measuring::on();
    let (bare, bare_regions) = measured_on_the_device(tree.as_ref(), join_scratch, None, &what);
    let mut observer = ReadEvery::<GpuBackend>::new(keys);
    let (watched, watched_regions) =
        measured_on_the_device(tree.as_ref(), join_scratch, Some(&mut observer), &what);
    let bare_times = join_regions(&bare, &bare_regions).unwrap_or_else(|e| panic!("{what}: {e}"));
    let watched_times = join_regions(&watched, &watched_regions)
        .unwrap_or_else(|e| panic!("{what}, observed: {e}"));
    assert_eq!(
        calls_without_times(&watched),
        calls_without_times(&bare),
        "{what}: the nodes' calls"
    );
    let regions = |times: &Measurements| -> Vec<Option<usize>> {
        (0..bare.abi_calls.len())
            .map(|node| node_measured(times, node).map(|measured| measured.regions))
            .collect()
    };
    assert_eq!(
        regions(&watched_times),
        regions(&bare_times),
        "{what}: the nodes' regions"
    );
    let readings: Vec<&AbiCall> = watched
        .observer_calls
        .iter()
        .flat_map(|calls| &calls.lanes)
        .flat_map(|made| made.recorded().unwrap_or_default())
        .collect();
    assert!(!readings.is_empty(), "{what}: the observer made no call");
    assert!(
        readings
            .iter()
            .all(|call| call.target == AbiTarget::Bare(AbiSymbol::KeySummary)),
        "{what}: {readings:?}"
    );
    assert_eq!(bare_times.observer(), None, "{what}");
    assert_eq!(
        watched_times.observer().map(|measured| measured.regions),
        Some(readings.len()),
        "{what}: one region per reading, all in the observer's total"
    );
    assert_eq!(
        render_run(tree.as_ref(), &watched),
        render_run(tree.as_ref(), &bare),
        "{what}: the run text"
    );
    let answer = |report: &RunReport| -> String {
        let batches: Vec<RecordBatch> = report
            .batches
            .iter()
            .map(|batch| batch.record_batch().clone())
            .collect();
        batches_to_sorted_str(&batches)
    };
    assert_eq!(answer(&watched), answer(&bare), "{what}: the answer");
}

#[tokio::test]
async fn reading_every_build_of_tpcds_q13_at_tp4_single_changes_nothing_the_run_records() {
    reading_every_build_changes_nothing_the_run_records("tpcds", "q13", "tp4_single").await;
}

#[tokio::test]
async fn reading_every_build_of_tpch_q5_at_tp4_sized_changes_nothing_the_run_records() {
    reading_every_build_changes_nothing_the_run_records("tpch", "q5", "tp4_sized").await;
}

#[tokio::test]
async fn a_failed_reading_on_the_device_fails_the_run() {
    let mode = mode_named("tp4_single");
    let what = "tpcds/q13 at tp4-single, read past every column";
    let (_ctx, tree) = plan_at("tpcds", "1", "q13", mode).await;
    let keys = build_keys(tree.as_ref()).expect("a plan");
    let join_scratch = join_scratch_bytes(&mode.knobs_for("tpcds"));
    let mut observer = ReadEvery::<GpuBackend>::failing(keys);
    let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        observed_on_the_device(tree.as_ref(), join_scratch, &mut observer, what)
    }));
    let panic = failed.expect_err("the run fails");
    let said = panic
        .downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| "a panic with no text".to_string());
    assert!(said.contains("the run observer failed"), "{said}");
    assert!(said.contains("key_summary"), "{said}");
}
