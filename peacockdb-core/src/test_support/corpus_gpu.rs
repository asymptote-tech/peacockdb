//! One corpus query at one mode, on the device.
//!
//! The device side reads what the CPU side wrote and never writes: per-node shape and
//! statistics against that mode's `.cpu.txt` always, and the result where the declaration
//! names a golden. It ignores the regeneration variables rather than honouring them — a
//! device that can author its own golden proves nothing against it.
//!
//! `run` is generic over the backend, so both engines walk one driver over one plan and
//! produce the same shape by construction; the evidence is the rows and the bytes under it.
//! The shape check stays because it costs nothing and goes red the day that stops holding.

use datafusion::arrow::array::RecordBatch;

use crate::executor::{GpuBackend, PlanIndex, RunObserver, run_observed};
use crate::optimizer;
use crate::plan_text::render_run;
use crate::planner::OptimizerKnobs;
use crate::stats::FooterCache;
use crate::wire::join_scratch_bytes;

use super::corpus::{self, plan_variant_at};
use super::corpus_runs;
use super::device_answer::{
    GpuResultMode, cudf_version, device_answer_matches, golden_row_order, gpu_recording,
    gpu_result_mode,
};
use super::gpu_session::Session;
use super::{
    AnswerOrder, GpuRecording, Mode, RowOrder, SwitchedRun, Variant, WRITTEN, assert_results_match,
    corpus_golden, gpu_schema_validator, is_validated_at, line_difference, mode_named,
    section_holds_rows, variant_named,
};

/// The whole of a device corpus case under `variant`: plan with its switches, run on the device
/// with the schema validator installed where the declaration asks for it, record the answer,
/// then the read-only assertions it is recorded ahead of — the variant's decision log, the
/// mode's `.cpu.txt` section of the variant, and the result the declaration names. The run's
/// own accounting is asserted first: a report that held batches it never released is a broken
/// run rather than an answer DuckDB can settle. The recording keeps the line's row order, as the
/// cpu's section does (`corpus::line_row_order`); a variant other than written records nothing.
pub(crate) async fn gpu_case(
    variant: &str,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    gpu_oracle: &str,
    duckdb_oracle: &str,
    validation: &str,
) {
    let variant = variant_named(variant);
    let mode = mode_named(mode);
    let what = format!(
        "{dataset}/{query} at {} under {} on a device",
        mode.name, variant.name
    );
    let validated = is_validated_at(validation, mode, &what);
    let SwitchedRun {
        tree,
        report,
        batches,
        log,
        observer: _,
    } = run_on_the_device(dataset, sf, query, mode, variant.knobs, validated, &what).await;
    // Ahead of the three checks against the cpu's files below, each of which panics. The
    // divergence DuckDB exists to settle is the one that makes them panic — #243's lane split
    // moves an aggregate's group count, which `.cpu.txt` carries — so an answer recorded after
    // them is missing in exactly the case that needs it. Held by `write_order.rs`.
    let order = corpus::line_row_order(duckdb_oracle, gpu_oracle);
    record_gpu_result(dataset, sf, query, mode, variant.name, order, &batches);
    assert_decisions(dataset, sf, query, mode, variant.name, &log.text());
    corpus_golden::assert_section(
        &corpus_golden::variant_golden(dataset, sf, mode.name, variant.name, "cpu"),
        query,
        &render_run(tree.as_ref(), &report),
    );
    assert_result(dataset, sf, query, mode, variant, gpu_oracle, &batches).await;
}

/// The device's one opt entry: `query` planned with `knobs` and run on the device, its run's
/// accounting asserted. With `order` on it plans over the committed statistics. The observer
/// `corpus_runs::in_flight_of` gives watches the run over a `FooterCache` of its own. Its facts
/// must agree with the run's counts and go into the log after the run. With no observer the run
/// counts nothing. `validated` installs the schema validator.
pub(crate) async fn run_on_the_device(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    knobs: OptimizerKnobs,
    validated: bool,
    what: &str,
) -> SwitchedRun {
    let footers = FooterCache::new();
    let statistics = corpus_runs::ordering_statistics(dataset, sf, knobs, &footers);
    let (_ctx, tree, mut log, ordinals) =
        plan_variant_at(dataset, sf, query, mode, knobs, statistics).await;
    let index = PlanIndex::build(tree.as_ref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let join_scratch = join_scratch_bytes(&mode.knobs_for(dataset));
    let estimated = corpus_runs::build_rows_of(tree.as_ref(), statistics, what);
    let mut observer =
        corpus_runs::in_flight_of(tree.as_ref(), &footers, knobs, ordinals, estimated, what);
    let mut session = Session::open(tree.as_ref(), join_scratch, what);
    let ctx = session.context();
    let validator = validated.then(|| gpu_schema_validator(&index));
    let hook = corpus_runs::logging_hook::<GpuBackend>(&mut log, validator, optimizer::run_facts);
    let watching = observer
        .as_mut()
        .map(|observer| observer as &mut dyn RunObserver<GpuBackend>);
    let report = run_observed::<GpuBackend>(tree.as_ref(), &ctx, None, Some(hook), watching)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(report.in_flight_bytes, 0, "{what} ended holding batches");
    assert_eq!(
        report.holds, report.releases,
        "{what} held {} batches and released {}",
        report.holds, report.releases
    );
    match &observer {
        Some(observer) => {
            observer
                .agrees(&report.observed)
                .unwrap_or_else(|said| panic!("{what}: {said}"));
            observer
                .facts()
                .into_iter()
                .for_each(|fact| log.record(fact));
        }
        None => {
            corpus_runs::observed_nothing(&report).unwrap_or_else(|said| panic!("{what}: {said}"))
        }
    }
    let batches = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    SwitchedRun {
        tree,
        report,
        batches,
        log,
        observer,
    }
}

/// A variant's decision log against its committed section, text for text: the device's log is
/// the CPU's, byte for byte. The written plan has no log file. Read-only, as every device check.
fn assert_decisions(dataset: &str, sf: &str, query: &str, mode: &Mode, variant: &str, log: &str) {
    if variant == WRITTEN {
        return;
    }
    let path = corpus_golden::variant_golden(dataset, sf, mode.name, variant, "decisions");
    let committed = corpus_golden::section_of(&path, query);
    assert!(
        committed == log,
        "{}: `{query}`'s decision log moved — {}",
        path.display(),
        line_difference(&committed, log)
    );
}

/// The device's own answer, written beside the cpu's goldens when the cycle asks for it. A RECORD
/// and never an authority: the device still asserts against `mini.result.txt`, and nothing
/// compares this file with its previous version — GPU float reductions are not reproducible run
/// to run. What reads it is the DuckDB comparison in the cpu binary.
///
/// Which file, if any, is [`GpuRecording`]'s — never `UPDATE_CANONICAL` or `PCK_UPDATE_SECTIONS`,
/// which own the cpu's goldens. The benchmark records its chosen run's answer here too, at sf40.
/// A variant other than written records nothing: its sf40 answers are `time-session`'s.
pub(crate) fn record_gpu_result(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    variant: &str,
    order: RowOrder,
    batches: &[RecordBatch],
) {
    if variant != WRITTEN {
        return;
    }
    let version = match gpu_recording() {
        GpuRecording::No => return,
        GpuRecording::Committed => None,
        GpuRecording::Versioned(version) => Some(version),
    };
    // The cuDF the binary is linked against, not the value the operator typed: the committed
    // file is 25.02's, and a cycle on any other cuDF is refused here rather than noticed in a
    // diff after it has overwritten answers nothing else holds.
    let cudf = cudf_version();
    corpus_golden::recording_cudf_suits_the_path(&cudf, version.as_deref())
        .unwrap_or_else(|said| panic!("{dataset}/{query}: {said}"));
    let (body, _over_cap) = corpus::rendered_or_fingerprint(batches, order);
    corpus_golden::merge_mode_section(
        &corpus_golden::gpu_result_golden(dataset, sf, version.as_deref()),
        dataset,
        sf,
        query,
        mode.name,
        &body,
        &cudf,
    );
}

/// The two conditions that decide which authority is available, and the check that the
/// declaration named the right one. Derivable is why a CHECK can exist, never why the value
/// would be absent: a `golden(…)` where the section is a marker is a test that fails on
/// correct behaviour, and a `live_cpu` where a committed section serves spends a device-side
/// cpu run on a comparison a file makes faster and harder.
fn assert_oracle_suits_the_golden(
    dataset: &str,
    sf: &str,
    query: &str,
    gpu_oracle: &str,
    what: &str,
) {
    let section = corpus_golden::section_of(&corpus_golden::result_golden(dataset, sf), query);
    let frozen = section_holds_rows(&section);
    match gpu_result_mode(gpu_oracle) {
        GpuResultMode::LiveCpu => assert!(
            !frozen,
            "{what}: gpu_oracle is live_cpu and `.result.txt` holds this query's rows — a \
             device-side cpu run for a comparison the committed section already makes"
        ),
        _ => assert!(
            frozen,
            "{what}: gpu_oracle names a golden and `.result.txt` has none for this query — \
             the section says `{}`, so this compare fails on correct behaviour",
            section.trim_end()
        ),
    }
}

/// The device's answer against whichever authority the declaration names.
///
/// The frozen section is one mode's answer serving every mode's run. Where that cannot hold
/// the declaration says `live_cpu`, so a golden compare here is also the claim that the modes
/// agree — which is why `device_answer_matches` is handed the author line too.
async fn assert_result(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    variant: &Variant,
    gpu_oracle: &str,
    batches: &[RecordBatch],
) {
    let what = format!(
        "{dataset}/{query} at {} under {} on a device",
        mode.name, variant.name
    );
    assert_oracle_suits_the_golden(dataset, sf, query, gpu_oracle, &what);
    // A live cpu run at the SAME mode, because where the SQL does not fix the row set,
    // another mode's answer is not an authority on this one's — which is the reason this
    // value exists rather than a frozen section serving all five.
    if gpu_result_mode(gpu_oracle) == GpuResultMode::LiveCpu {
        let run = corpus_runs::switched_on_the_cpu(dataset, sf, query, mode, variant.knobs).await;
        assert_results_match(&run.batches, batches, None, &what);
        return;
    }
    let golden = corpus_golden::section_of(&corpus_golden::result_golden(dataset, sf), query);
    // A variant's plan may take other rows under an unordered `LIMIT`, so it is held by the
    // answer rule on every golden line, as its cpu cell is; a written cell by its line's order.
    let held = match variant.name {
        WRITTEN => {
            let order = match golden_row_order(gpu_oracle) {
                Some(RowOrder::NoSort) => corpus::answer_rule_order(dataset, sf, query).await,
                _ => AnswerOrder::Unordered,
            };
            device_answer_matches(&golden, gpu_oracle, &order, batches)
        }
        _ => {
            let order = corpus::answer_rule_order(dataset, sf, query).await;
            corpus::variant_answer_matches(&golden, gpu_oracle, &order, batches)
        }
    };
    held.unwrap_or_else(|said| panic!("{what}: {said}"));
}
