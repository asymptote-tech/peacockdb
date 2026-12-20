//! One corpus query at one mode: plan it, run it, and hold the answer to the oracle.
//!
//! What a `corpus_query!` case does, minus the golden — the two corpus binaries define the
//! macro and this is the body both of their cases reach. The declaration list is
//! `tests/common/corpus_cases.inc`, included by each, so the two engines' coverage is read
//! off one line per query rather than two lists that can disagree.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::DataType;
use datafusion::execution::context::SessionContext;
use datafusion::physical_plan::ExecutionPlan;

use crate::executor::{
    Backend, Batch, CpuBackend, ObserverCounts, OutputHook, PlanIndex, RunObserver, RunReport,
    run_observed,
};
use crate::optimizer::{self, DecisionLog, Fact, InFlight, LoaderOrdinals};
use crate::plan::{GpuNode, validate};
use crate::plan_text::render_run;
use crate::planner::{self, OptimizerKnobs, PlanStatistics};
use crate::stats::{FooterCache, StatisticsCatalog};

use super::{
    AnswerOrder, CellKind, CostModel, DUCKDB_FLOAT_TOLERANCE, DuckdbOracle, FILTERS_ALONE, MODES,
    Mode, Regeneration, ResultDigest, RowOrder, SwitchedRun, assert_results_match, corpus_golden,
    data_dir_for, fingerprint, mode_named, order_hazard, queries_dir_for, registry, result_text,
    testdata_root, tight, total_rows, variant_named,
};

use super::dark::{
    OPT_KNOBS_ENV, bytes_within, dark_record, dark_switches, rules_name_the_switches,
};
use super::device_answer::{self, GpuResultMode, class, golden_row_order, gpu_result_mode};

#[cfg(test)]
mod tests;

/// Max rendered size for a committed `.result.txt` golden. Above this the golden is
/// NOT written (full-result text doesn't scale — e.g. tpch anti-join renders ~240
/// MB / 1.2M rows and trips the repo's push size guard). Large-result queries fall
/// back to the live CPU oracle in the merged GPU test.
pub(crate) const RESULT_GOLDEN_MAX_BYTES: usize = 256 * 1024;

/// A query planned and run at one mode, with everything a caller needs to check it.
pub(crate) struct CpuRun {
    pub(crate) tree: Box<dyn GpuNode>,
    pub(crate) report: RunReport,
    pub(crate) batches: Vec<RecordBatch>,
}

/// Plan `query` at `mode`. Panics naming the query and the mode: a corpus case's whole
/// context is those two, and a bare planner error names neither. The session comes back
/// with the tree because both engines need it — the cpu backend runs against its task
/// context and the device's oracle runs against the same session.
pub(crate) async fn plan_at(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
) -> (SessionContext, Box<dyn GpuNode>) {
    let (ctx, tree, _log) =
        plan_variant_at(dataset, sf, query, mode, OptimizerKnobs::default(), None).await;
    (ctx, tree)
}

/// [`plan_at`] with the optimizer's `switches` and `statistics`, and the log of what it decided.
pub(crate) async fn plan_variant_at(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    switches: OptimizerKnobs,
    statistics: Option<PlanStatistics<'_>>,
) -> (SessionContext, Box<dyn GpuNode>, DecisionLog) {
    let what = format!("{dataset}/{query} at {}", mode.name);
    let ctx = session_for(dataset, sf, mode.target_partitions).await;
    let plan = physical_plan(&ctx, dataset, query, &what).await;
    let knobs = mode.knobs_for(dataset);
    let (tree, _memory, log) = planner::plan_optimized(&plan, knobs, switches, statistics)
        .unwrap_or_else(|e| panic!("{what}: this mode refuses it: {e}"));
    // The planner's own check, made again: the driver asks only for canonical form, so a
    // tree that met neither would run and answer.
    validate(tree.as_ref()).unwrap_or_else(|e| panic!("{what} is not a plan: {e}"));
    (ctx, tree, log)
}

/// DataFusion's physical plan of `query` in `ctx`, panicking naming `what`.
pub(crate) async fn physical_plan(
    ctx: &SessionContext,
    dataset: &str,
    query: &str,
    what: &str,
) -> Arc<dyn ExecutionPlan> {
    ctx.sql(&query_text(dataset, query))
        .await
        .unwrap_or_else(|e| panic!("{what}: the query does not plan: {e}"))
        .create_physical_plan()
        .await
        .unwrap_or_else(|e| panic!("{what}: no physical plan: {e}"))
}

/// Plan and run on the CPU backend, with the two accounting assertions every run makes.
pub(crate) async fn run_cpu(dataset: &str, sf: &str, query: &str, mode: &Mode) -> CpuRun {
    let what = format!("{dataset}/{query} at {}", mode.name);
    let (ctx, tree) = plan_at(dataset, sf, query, mode).await;
    run_planned(&ctx, tree, &what)
}

/// Run a planned `tree` on the CPU backend in `ctx`, with the two accounting assertions every
/// run makes.
pub(crate) fn run_planned(ctx: &SessionContext, tree: Box<dyn GpuNode>, what: &str) -> CpuRun {
    run_hooked(ctx, tree, what, None, None)
}

/// `tree` run as [`run_planned`] runs it, with `observe`'s facts on every batch a node emits
/// recorded into `log`: the log planning returned, so the case writes one text for both.
pub(crate) fn run_logged(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    log: &mut DecisionLog,
    observe: impl FnMut(usize, usize, usize) -> Vec<Fact>,
) -> CpuRun {
    run_hooked(
        ctx,
        tree,
        what,
        Some(logging_hook::<CpuBackend>(log, None, observe)),
        None,
    )
}

/// `tree` run as [`run_logged`] runs it with [`optimizer::run_facts`]. Where `switches` turn
/// `filters` on, the filter in flight observes the run over `footers`, and comes back with it.
/// Its facts must agree with the run's counts, and go into `log` after the run.
pub(crate) fn run_switched(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    log: &mut DecisionLog,
    switches: OptimizerKnobs,
    footers: &FooterCache,
) -> (CpuRun, Option<InFlight>) {
    if !switches.filters {
        return (run_logged(ctx, tree, what, log, optimizer::run_facts), None);
    }
    let mut observer = in_flight_of(tree.as_ref(), footers, what);
    let hook = logging_hook::<CpuBackend>(log, None, optimizer::run_facts);
    let run = run_hooked(ctx, tree, what, Some(hook), Some(&mut observer));
    observer
        .agrees(&run.report.observed)
        .unwrap_or_else(|said| panic!("{what}: {said}"));
    for fact in observer.facts() {
        log.record(fact);
    }
    (run, Some(observer))
}

/// `query` planned at `mode` with `switches` and run on the CPU by [`run_switched`], over a
/// `FooterCache` of its own. It is what the device's opt entry gives, for the same knobs.
#[cfg_attr(feature = "rust-only", allow(dead_code))] // callers: the device cells and tests
pub(crate) async fn switched_on_the_cpu(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    switches: OptimizerKnobs,
) -> SwitchedRun {
    let what = format!("{dataset}/{query} at {} on the cpu", mode.name);
    let (ctx, tree, mut log) = plan_variant_at(dataset, sf, query, mode, switches, None).await;
    let (run, observer) = run_switched(&ctx, tree, &what, &mut log, switches, &FooterCache::new());
    SwitchedRun {
        tree: run.tree,
        report: run.report,
        batches: run.batches,
        log,
        observer,
    }
}

/// The filter in flight over `tree`, its loads numbered as the written plan numbers them. A
/// footer that does not read fails the case here, before the run.
pub(crate) fn in_flight_of(tree: &dyn GpuNode, footers: &FooterCache, what: &str) -> InFlight {
    let index = PlanIndex::build(tree).unwrap_or_else(|e| panic!("{what}: {e}"));
    InFlight::new(tree, footers, LoaderOrdinals::written(&index))
        .unwrap_or_else(|e| panic!("{what}: {e}"))
}

/// A hook that runs `inner` and then records into `log` the facts `observe` draws from the
/// emitting node's index, the lane and the batch's rows.
pub(crate) fn logging_hook<'a, B: Backend<Batch: 'a>>(
    log: &'a mut DecisionLog,
    mut inner: Option<OutputHook<'a, B>>,
    mut observe: impl FnMut(usize, usize, usize) -> Vec<Fact> + 'a,
) -> OutputHook<'a, B> {
    Box::new(move |node, lane, batch| {
        if let Some(inner) = inner.as_mut() {
            inner(node, lane, batch)?;
        }
        for fact in observe(node, lane, batch.num_rows()) {
            log.record(fact);
        }
        Ok(())
    })
}

/// The run with `observer` watching it, or with none, whose counts must then be zero.
fn run_hooked(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    hook: Option<OutputHook<'_, CpuBackend>>,
    observer: Option<&mut InFlight>,
) -> CpuRun {
    let observed = observer.is_some();
    let observer = observer.map(|o| o as &mut dyn RunObserver<CpuBackend>);
    let report = run_observed::<CpuBackend>(tree.as_ref(), &ctx.task_ctx(), None, hook, observer)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let batches = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    assert_eq!(report.in_flight_bytes, 0, "{what} ended holding batches");
    assert_eq!(
        report.holds, report.releases,
        "{what} held {} batches and released {}",
        report.holds, report.releases
    );
    if !observed {
        observed_nothing(&report).unwrap_or_else(|said| panic!("{what}: {said}"));
    }
    CpuRun {
        tree,
        report,
        batches,
    }
}

/// `Err` where `report` counts an event, a prune or a dropped row group. A run with no observer
/// counts none, so a count that is not zero is one that turned itself on.
pub(crate) fn observed_nothing(report: &RunReport) -> Result<(), String> {
    match report.observed == ObserverCounts::default() {
        true => Ok(()),
        false => Err(format!(
            "the run observed its builds: {:?}",
            report.observed
        )),
    }
}

/// The answer against plain DataFusion at `target_partitions = 1`, asked whichever of the
/// four ways this query's declaration names. Runs on every case, regenerating or not: a
/// wrong answer must not reach a golden, and this is the check that stops it — for the three
/// that compare. `Disabled` compares nothing and stops nothing, so for a query
/// declaring it the answer is held by the line's DuckDB oracle, which
/// `a_line_asking_datafusion_nothing_compares_its_answer_with_duckdb`
/// (`tests/test_cpu_corpus.rs`) holds to one that compares.
pub(crate) async fn assert_answer(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    oracle: &str,
    batches: &[RecordBatch],
) {
    let what = format!("{dataset}/{query} at {}", mode.name);
    match cpu_oracle_mode(oracle) {
        // Nothing to compare against: the query's answer is held by a test naming its own
        // oracle, not by this session.
        CpuOracle::Disabled => {}
        CpuOracle::Subset => assert_subset_of_unlimited(dataset, sf, query, batches, &what).await,
        CpuOracle::SortExact => {
            let expected = oracle_digest(dataset, sf, query, &what).await;
            let actual = result_text::digest_of(batches);
            if expected != actual {
                // The rows are fetched only to say HOW they differ, which is the one path
                // with any use for them.
                let rows = oracle_rows(dataset, sf, query, &what).await;
                panic!(
                    "result for {what} differs from oracle ({} rows against {})\n{}",
                    actual.rows(),
                    expected.rows(),
                    result_text::first_difference(&rows, batches)
                );
            }
        }
        // The tolerance arm indexes the rows and cannot work from a digest, so its oracle is
        // run per mode. `shuffle-stddev` is what declares it: the Welford merge reassociates
        // its sums and drifts a few ULP from a single-partition pass.
        oracle => {
            let expected = oracle_rows(dataset, sf, query, &what).await;
            assert_results_match(&expected, batches, oracle.rel_tol(), &what);
        }
    }
}

/// The oracle's answer as its digest, once per query rather than once per (query, mode).
/// Five modes are held to one answer, so running it five times is four runs of the most
/// expensive thing this tier does.
///
/// The DIGEST is what is held, not the answer: eight bytes a row, so a hundred queries cost
/// what one large one would have. Holding the rows would put `anti-join`'s 240 MB back in
/// memory, which is what this comparator was rewritten to stop doing.
async fn oracle_digest(dataset: &str, sf: &str, query: &str, what: &str) -> ResultDigest {
    static DIGESTS: OnceLock<Mutex<HashMap<String, ResultDigest>>> = OnceLock::new();
    let digests = DIGESTS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{dataset}/{sf}/{query}");
    if let Some(held) = digests.lock().expect("the oracle cache").get(&key) {
        return held.clone();
    }
    let digest = result_text::digest_of(&oracle_rows(dataset, sf, query, what).await);
    digests
        .lock()
        .expect("the oracle cache")
        .insert(key, digest.clone());
    digest
}

async fn oracle_rows(dataset: &str, sf: &str, query: &str, what: &str) -> Vec<RecordBatch> {
    let ctx = session_for(dataset, sf, 1).await;
    oracle_answer(&ctx, &query_text(dataset, query), what).await
}

/// What an unordered `LIMIT` does determine, asked of the same session: how many rows come
/// back, and that each was in the unlimited answer.
///
/// Neither question collects that answer. The count is a `count(*)` over the same body, and
/// the containment streams the body past a map of the rows that came back — six million
/// rows for `scan-limit`, which collected would be an OOM on a 15 GiB host rather than a
/// slow test.
async fn assert_subset_of_unlimited(
    dataset: &str,
    sf: &str,
    query: &str,
    batches: &[RecordBatch],
    what: &str,
) {
    let (body, skip, fetch) = without_its_limit(&query_text(dataset, query), what);
    let ctx = session_for(dataset, sf, 1).await;
    let available = count_of(&ctx, &body, what).await;
    assert_eq!(
        total_rows(batches) as u64,
        wanted_rows(available, skip, fetch),
        "{what}: an unordered limit does not fix which rows, but it fixes how many"
    );
    assert_contained_in(&ctx, &body, batches, what).await;
}

/// `max(0, min(n, |unlimited| - m))` for `LIMIT n OFFSET m`: an offset past the end returns
/// nothing, and a limit past what is left returns what is left.
pub(crate) fn wanted_rows(available: u64, skip: u64, fetch: Option<u64>) -> u64 {
    let after_skip = available.saturating_sub(skip);
    match fetch {
        Some(n) => n.min(after_skip),
        None => after_skip,
    }
}

/// Every returned row was in the unlimited answer, counted as a MULTISET: set membership
/// passes a run that returned one row twice where the oracle holds it once, which a limit
/// over a join can produce. The unlimited side is streamed and never held.
async fn assert_contained_in(
    ctx: &SessionContext,
    body: &str,
    batches: &[RecordBatch],
    what: &str,
) {
    use futures::StreamExt;

    let mut owed = owed_rows(batches);
    let mut held_at_all: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut stream = ctx
        .sql(body)
        .await
        .unwrap_or_else(|e| panic!("{what}: the oracle does not plan the unlimited body: {e}"))
        .execute_stream()
        .await
        .unwrap_or_else(|e| panic!("{what}: the oracle does not run the unlimited body: {e}"));
    while !owed.is_empty() {
        let Some(batch) = stream.next().await else {
            break;
        };
        let batch = batch.unwrap_or_else(|e| panic!("{what}: the oracle stream failed: {e}"));
        take_rows(&mut owed, std::slice::from_ref(&batch), &mut held_at_all);
    }
    // The two failures are different bugs and the second is the likelier: a row the
    // unlimited answer does not hold at all is a wrong row, where one held too few times is
    // a duplicated one.
    let absent: Vec<&String> = owed
        .keys()
        .filter(|row| !held_at_all.contains(*row))
        .collect();
    assert!(
        owed.is_empty(),
        "{what}: {} row(s) the unlimited answer does not account for. {} of them are not in \
         it at all, the first being:\n{}",
        owed.values().sum::<usize>(),
        absent.len(),
        absent
            .first()
            .copied()
            .unwrap_or_else(|| owed.keys().next().expect("a row"))
    );
}

/// The rows a run returned, counted — what the containment check owes the oracle.
pub(crate) fn owed_rows(batches: &[RecordBatch]) -> HashMap<String, usize> {
    let mut owed: HashMap<String, usize> = HashMap::new();
    for row in rows_of(batches) {
        *owed.entry(row).or_insert(0) += 1;
    }
    owed
}

/// Strike off what this slice of the unlimited answer accounts for, and record which owed
/// rows it holds at all — the two failures a leftover can mean are told apart by that.
pub(crate) fn take_rows(
    owed: &mut HashMap<String, usize>,
    batches: &[RecordBatch],
    held_at_all: &mut std::collections::HashSet<String>,
) {
    for row in rows_of(batches) {
        if let Some(count) = owed.get_mut(&row) {
            held_at_all.insert(row.clone());
            *count -= 1;
            if *count == 0 {
                owed.remove(&row);
            }
        }
    }
}

async fn count_of(ctx: &SessionContext, body: &str, what: &str) -> u64 {
    let counted = oracle_answer(ctx, &format!("SELECT count(*) FROM ({body})"), what).await;
    let column = counted
        .first()
        .expect("a count returns a row")
        .column(0)
        .as_any()
        .downcast_ref::<datafusion::arrow::array::Int64Array>()
        .expect("count(*) is Int64");
    column.value(0) as u64
}

/// The rows a comparison sees: unpadded, one string per row. NOT the golden's rendering —
/// padding is a function of the whole answer, so the ten rows a limit returned and the
/// millions the oracle streams past them would render the same row differently and nothing
/// would ever be struck off. Its header and borders are not rows either.
fn rows_of(batches: &[RecordBatch]) -> Vec<String> {
    result_text::rendered_rows(batches)
}

/// The query without its trailing `LIMIT n [OFFSET m]`, and the interval it carried. The
/// last `limit` in the text, since a query can hold an inner one; anything else after it
/// panics rather than being trimmed, so a query declaring this oracle without an unordered
/// limit fails loudly instead of being compared against itself.
pub(crate) fn without_its_limit(sql: &str, what: &str) -> (String, u64, Option<u64>) {
    let body = sql.trim().trim_end_matches(';');
    let at = body
        .to_ascii_lowercase()
        .rfind("limit")
        .unwrap_or_else(|| panic!("{what}: declared data_fusion_subset and has no limit"));
    let mut words = body[at..].split_whitespace();
    let bad = || -> ! {
        panic!(
            "{what}: declared data_fusion_subset and its tail is not `LIMIT n [OFFSET m]`: {}",
            &body[at..]
        )
    };
    if !words
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("limit"))
    {
        bad();
    }
    let fetch: u64 = words
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| bad());
    let skip = match words.next() {
        None => 0,
        Some(word) if word.eq_ignore_ascii_case("offset") => words
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| bad()),
        Some(_) => bad(),
    };
    if words.next().is_some() {
        bad();
    }
    (body[..at].to_string(), skip, Some(fetch))
}

/// DataFusion's answer, with its columns even where it has no rows. Its sort answers zero
/// rows with no batch at all, where the engine answers one batch of zero rows under the
/// declared columns, and both comparisons read the columns off the first batch.
pub(crate) async fn oracle_answer(ctx: &SessionContext, sql: &str, what: &str) -> Vec<RecordBatch> {
    let frame = ctx
        .sql(sql)
        .await
        .unwrap_or_else(|e| panic!("{what}: the oracle does not plan it: {e}"));
    let schema = Arc::clone(frame.schema().inner());
    let batches = frame
        .collect()
        .await
        .unwrap_or_else(|e| panic!("{what}: the oracle does not run it: {e}"));
    match batches.is_empty() {
        true => vec![RecordBatch::new_empty(schema)],
        false => batches,
    }
}

pub(crate) async fn session_for(
    dataset: &str,
    sf: &str,
    target_partitions: usize,
) -> SessionContext {
    crate::register_tables_for(
        crate::build_session_state(target_partitions),
        &data_dir_for(dataset, sf),
    )
    .await
    .expect("register the tables")
}

pub(crate) fn query_text(dataset: &str, query: &str) -> String {
    let path = queries_dir_for(dataset).join(format!("{query}.sql"));
    std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("query file not found: {}", path.display()))
}

/// The whole of a cpu corpus case: plan, run, answer, and the three goldens. `mode` is the
/// macro's ident spelling, decoded here rather than at the call site.
///
/// The oracle comparison comes first and runs whether or not this is a regenerating run —
/// a wrong answer must never reach a golden, and freezing one is the only way this tier
/// could record something no later run would question. `duckdb_oracle` and `gpu_oracle` are
/// the line's spellings, which decide the row order the result section is written in
/// ([`line_row_order`]).
pub(crate) async fn cpu_case(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    cpu_oracle: &str,
    duckdb_oracle: &str,
    gpu_oracle: &str,
) {
    let mode = mode_named(mode);
    let order = line_row_order(duckdb_oracle, gpu_oracle);
    let what = format!("{dataset}/{query} at {}", mode.name);
    let run = run_cpu(dataset, sf, query, mode).await;
    assert_answer(dataset, sf, query, mode, cpu_oracle, &run.batches).await;

    let column = cpu_column(mode);
    let cpu_text = render_run(run.tree.as_ref(), &run.report);
    corpus_golden::assert_or_merge(
        &corpus_golden::cpu_golden(dataset, sf, mode.name),
        dataset,
        sf,
        &[&column],
        query,
        &cpu_text,
    );
    // Derived from the text just written rather than from the report it came from, so the
    // cost is a function of the golden exactly as `test_cost_model` re-derives it.
    let cost = CostModel::load().cost_text_from_cpu(&cpu_text, &what);
    corpus_golden::assert_or_merge(
        &corpus_golden::cost_golden(dataset, sf, mode.name),
        dataset,
        sf,
        &[&column],
        query,
        &cost,
    );
    if authoritative_mode(dataset, sf, query).is_some_and(|author| author.name == mode.name) {
        assert_result_section(dataset, sf, query, mode, order, &run.batches);
    }
}

/// The whole of a cpu case under a variant other than written: planned with its switches, run,
/// its answer held to the written answer by the answer rule, then its three goldens — the run,
/// its cost and the optimizer's log — in the sections the written `.cpu.txt` has. Where `filters`
/// is the one switch on, its facts are held to stage F's, ahead of any golden.
///
/// Under `PCK_OPT_KNOBS` it is a dark run instead (`dark.rs`). It runs those switches and reads
/// no `opt` golden. The cost is held by the bytes rule, and the log must name the switches. Each
/// cell writes its costs to standard error. `duckdb_oracle` and `gpu_oracle` are the line's
/// spellings.
pub(crate) async fn cpu_variant_case(
    variant: &str,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    duckdb_oracle: &str,
    gpu_oracle: &str,
) {
    let variant = variant_named(variant);
    let mode = mode_named(mode);
    let what = format!("{dataset}/{query} at {} under {}", mode.name, variant.name);
    let dark = dark_switches(
        std::env::var(OPT_KNOBS_ENV).ok().as_deref(),
        corpus_golden::regeneration(),
    )
    .unwrap_or_else(|said| panic!("{what}: {said}"));
    let switches = dark.unwrap_or(variant.knobs);
    let catalog = committed_catalog(dataset, sf);
    assert!(
        catalog.listed().is_empty(),
        "{what}: the committed sidecar lists {:?}",
        catalog.listed()
    );
    let footers = FooterCache::new();
    let statistics = PlanStatistics {
        catalog,
        footers: &footers,
    };
    let (ctx, tree, mut log) =
        plan_variant_at(dataset, sf, query, mode, switches, Some(statistics)).await;
    let (run, _) = run_switched(&ctx, tree, &what, &mut log, switches, &footers);

    let written = written_answer(dataset, sf, query, duckdb_oracle, gpu_oracle).await;
    let order = answer_rule_order(dataset, sf, query).await;
    variant_answer_matches(&written, gpu_oracle, &order, &run.batches).unwrap_or_else(|said| {
        panic!("{what}: the answer differs from the written plan's — {said}")
    });

    let cpu_text = render_run(run.tree.as_ref(), &run.report);
    let cost = CostModel::load().cost_text_from_cpu(&cpu_text, &what);
    let log = log.text();
    if switches == FILTERS_ALONE {
        super::stage_f::parity(dataset, mode.name, query, &log)
            .unwrap_or_else(|said| panic!("{what}: parity with stage F — {said}"));
    }
    if dark.is_some() {
        rules_name_the_switches(&log, switches).unwrap_or_else(|said| panic!("{what}: {said}"));
        let committed =
            corpus_golden::section_of(&corpus_golden::cost_golden(dataset, sf, mode.name), query);
        dark_record(dataset, mode.name, query, &cost, &committed)
            .unwrap_or_else(|said| panic!("{what}: {said}"));
        bytes_within(&cost, &committed).unwrap_or_else(|said| panic!("{what}: {said}"));
        return;
    }
    let column = cpu_column(mode);
    for (kind, body) in [("cpu", &cpu_text), ("cost", &cost), ("decisions", &log)] {
        corpus_golden::assert_or_merge(
            &corpus_golden::variant_golden(dataset, sf, mode.name, variant.name, kind),
            dataset,
            sf,
            &[&column],
            query,
            body,
        );
    }
}

/// The dataset's committed exact sidecar opened against its data, once per test binary and
/// shared by its threads.
fn committed_catalog(dataset: &str, sf: &str) -> &'static StatisticsCatalog {
    static CATALOGS: OnceLock<Mutex<HashMap<String, &'static StatisticsCatalog>>> = OnceLock::new();
    let name = format!("{dataset}.sf{sf}");
    let mut catalogs = CATALOGS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    catalogs.entry(name.clone()).or_insert_with(|| {
        let sidecar = testdata_root().join(format!("stats/{name}.json"));
        let catalog = StatisticsCatalog::open(&sidecar, &data_dir_for(dataset, sf))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        Box::leak(Box::new(catalog))
    })
}

/// The written answer an opt answer is held to: the committed result section, or, under a
/// regeneration, the section the author cell rewrites in this same run, made again here from
/// the written plan at the author mode.
async fn written_answer(
    dataset: &str,
    sf: &str,
    query: &str,
    duckdb_oracle: &str,
    gpu_oracle: &str,
) -> String {
    if corpus_golden::regeneration() == Regeneration::No {
        return corpus_golden::section_of(&corpus_golden::result_golden(dataset, sf), query);
    }
    let author = authoritative_mode(dataset, sf, query)
        .unwrap_or_else(|| panic!("{dataset}/{query}: an opt cell with no written author"));
    let run = run_cpu(dataset, sf, query, author).await;
    let order = line_row_order(duckdb_oracle, gpu_oracle);
    result_section_body(&run.batches, author, order)
}

/// An answer against a written result section by the answer rule: its rows under `order` and
/// the line's `golden(…)` class, or, for a section over the cap, by fingerprint.
pub(crate) fn variant_answer_matches(
    section: &str,
    gpu_oracle: &str,
    order: &AnswerOrder,
    batches: &[RecordBatch],
) -> Result<(), String> {
    let body: String = section
        .lines()
        .filter(|line| !line.starts_with("mode="))
        .map(|line| format!("{line}\n"))
        .collect();
    if fingerprint::is_fingerprint(&body) {
        let ours = fingerprint::fingerprint_of(batches);
        return fingerprint::compare_over_cap(&ours, &body, DUCKDB_FLOAT_TOLERANCE);
    }
    match gpu_result_mode(gpu_oracle) {
        GpuResultMode::Golden { approx_std, .. } => {
            let answer = result_text::batches_to_str(batches, RowOrder::NoSort);
            device_answer::rows_meet(body.trim_end(), answer.trim_end(), order, class(approx_std))
        }
        GpuResultMode::LiveCpu => Err(
            "live_cpu names no class, and its written section holds rows rather than a \
             fingerprint"
                .to_string(),
        ),
    }
}

/// The one row order a line's result sections are written in, on the cpu and on the device:
/// the DuckDB half's where it compares rows, else the golden half's — a `duckdb_none` line is
/// still held to its section by the device — else `Sort`.
pub(crate) fn line_row_order(duckdb_oracle: &str, gpu_oracle: &str) -> RowOrder {
    match DuckdbOracle::parse(duckdb_oracle) {
        DuckdbOracle::Compare { order, .. } => order,
        DuckdbOracle::Fingerprint | DuckdbOracle::None => {
            golden_row_order(gpu_oracle).unwrap_or(RowOrder::Sort)
        }
    }
}

/// The `cpu_` column this mode's cells live in.
fn cpu_column(mode: &Mode) -> String {
    format!("cpu_{}", mode.ident())
}

/// Which mode authors `.result.txt`: the last mode the query DECLARES, in the fixed
/// sequence of five. Its authority is a property of the declaration and not of what
/// happened to run, which is what keeps the one golden with no mode in its key well defined
/// under a filtered regeneration — a run without the authority leaves the section alone.
pub(crate) fn authoritative_mode(dataset: &str, sf: &str, query: &str) -> Option<&'static Mode> {
    let rows = registry::load_csv();
    let row = rows.iter().find(|row| {
        row.dataset == dataset && row.sf == sf && registry::stem(&row.query) == query
    })?;
    MODES.iter().rev().find(|mode| {
        row.states
            .get(&cpu_column(mode))
            .is_some_and(|state| state == "enabled" || state == "skip")
    })
}

/// An answer as a result section holds it: the rendered table, its rows in `order`, or the
/// fingerprint an answer over the cap leaves, with `true` for the second. The caller puts the
/// `mode=` line where its own file wants it.
///
/// Sized before it is built, and the cells alone are a lower bound on the table: an answer
/// far above the cap is never rendered into one string, sorted and then discarded for being
/// too large. Under the bound it is rendered once and measured exactly, so the cap still
/// means the same bytes it always did. The fingerprint reads the cells and never the padded
/// table, so it costs the cells either way.
pub(crate) fn rendered_or_fingerprint(batches: &[RecordBatch], order: RowOrder) -> (String, bool) {
    if result_text::exceeds_rendered_size(batches, RESULT_GOLDEN_MAX_BYTES) {
        return (fingerprint::fingerprint_of(batches), true);
    }
    let rendered = result_text::batches_to_str(batches, order);
    match rendered.len() >= RESULT_GOLDEN_MAX_BYTES {
        true => (fingerprint::fingerprint_of(batches), true),
        false => (format!("{rendered}\n"), false),
    }
}

/// The one entry this query has, and the mode that wrote it. A result at or above the cap
/// keeps its section and holds its fingerprint rather than being deleted: absent and
/// not-applicable read alike, and only one of them is a regression.
///
/// Either stand-in for the rows keeps FIRST position and `mode=` follows it: several readers
/// take a section's first line as "does this hold rows", so a mode line ahead of the
/// fingerprint would let a `golden(…)` declaration pass against a section with nothing to
/// compare.
fn assert_result_section(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    order: RowOrder,
    batches: &[RecordBatch],
) {
    let path = corpus_golden::result_golden(dataset, sf);
    if corpus_golden::regeneration() != Regeneration::No {
        let columns: Vec<String> = MODES.iter().map(cpu_column).collect();
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        corpus_golden::merge_declared(
            &path,
            dataset,
            sf,
            &columns,
            query,
            &result_section_body(batches, mode, order),
        );
        return;
    }
    // Verified through the comparison the negative tests drive, so what they prove failing
    // on a wrong answer is the code this case runs.
    result_matches(
        &corpus_golden::section_of(&path, query),
        mode,
        order,
        batches,
    )
    .unwrap_or_else(|said| panic!("{}: `{query}`'s result moved — {said}", path.display()));
}

/// A result section as this tier writes it: the mode that wrote it, and the rows in `order` —
/// or the fingerprint an answer over the cap leaves, with the author after it.
pub(crate) fn result_section_body(batches: &[RecordBatch], mode: &Mode, order: RowOrder) -> String {
    match rendered_or_fingerprint(batches, order) {
        (fingerprint, true) => format!("{fingerprint}mode={}\n", mode.name),
        (rendered, false) => format!("mode={}\n{rendered}", mode.name),
    }
}

/// The answer against a committed result section, text for text in `order` — under `no_sort`
/// a row out of place is a moved section. `Err(what moved)` rather than a panic, so a doctored
/// section can show the comparison failing without a file to doctor.
pub(crate) fn result_matches(
    section: &str,
    mode: &Mode,
    order: RowOrder,
    batches: &[RecordBatch],
) -> Result<(), String> {
    let body = result_section_body(batches, mode, order);
    match section == body {
        true => Ok(()),
        false => Err(super::line_difference(section, &body)),
    }
}

/// What a corpus case's answer is compared against: `data_fusion(sort, exact|approx)`,
/// `data_fusion_subset` or `data_fusion_disabled`. `sort` is the only order: the oracle runs live
/// at one partition, and an order it happens to produce is no answer.
///
/// Three variants run the same oracle — plain DataFusion at `target_partitions = 1` — and what
/// differs is what is asked of it: the whole answer, the whole answer to a tolerance, or the
/// count and the containment where the SQL determines no more than those, which is why it is an
/// argument rather than a second kind of case. The fourth asks nothing of it, because for that
/// query DataFusion is wrong, and the line's DuckDB oracle holds the answer instead.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum CpuOracle {
    /// Exact sorted-string equality. The default.
    SortExact,
    /// 1e-12 relative tolerance on Float64 columns. Only for queries whose sole
    /// divergence from the oracle is float summation reassociation: a run at more than one
    /// lane sums in a different association order than DataFusion's single-lane pass,
    /// drifting ~1 ULP. The cost golden stays exact either way — a ULP does not change a
    /// float's byte width — so this loosens the result compare and nothing else.
    SortApprox,
    /// The count and the containment, for a query whose SQL does not determine which
    /// rows come back — an unordered `LIMIT n OFFSET m`. What it does determine is asked
    /// of the same session: the count is `max(0, min(n, |unlimited| - m))` and the rows
    /// are a sub-MULTISET of the unlimited answer, compared as a multiset because set
    /// membership passes a run that returned one row twice where the oracle has it once.
    Subset,
    /// No compare at all: for a query DataFusion 45 answers wrong or refuses, so there is no
    /// oracle to ask. What holds the answer instead is the line's DuckDB oracle, which must
    /// compare (`a_line_asking_datafusion_nothing_compares_its_answer_with_duckdb`,
    /// `tests/test_cpu_corpus.rs`) — the cells still check the plan, the run and the goldens,
    /// and the answer is DuckDB's to check.
    Disabled,
}

impl CpuOracle {
    /// The four, with the keyword each is written as below. One table:
    /// `every_oracle_variant_is_named_by_some_line` (`corpus/tests.rs`) holds it to the
    /// lines, so a variant nothing uses is deleted rather than kept, and `cpu_oracle_mode`
    /// decodes a keyword through it rather than spelling the set a second time.
    pub(crate) const ALL: [CpuOracle; 4] = [
        CpuOracle::SortExact,
        CpuOracle::SortApprox,
        CpuOracle::Subset,
        CpuOracle::Disabled,
    ];

    /// The keyword a `corpus_query!` line writes for this oracle.
    pub(crate) fn keyword(self) -> &'static str {
        match self {
            CpuOracle::SortExact => "data_fusion(sort, exact)",
            CpuOracle::SortApprox => "data_fusion(sort, approx)",
            CpuOracle::Subset => "data_fusion_subset",
            CpuOracle::Disabled => "data_fusion_disabled",
        }
    }

    /// The `rel_tol` handed to the result compare. `None` = exact.
    pub(crate) fn rel_tol(self) -> Option<f64> {
        match self {
            CpuOracle::SortExact | CpuOracle::Subset | CpuOracle::Disabled => None,
            CpuOracle::SortApprox => Some(1e-12),
        }
    }
}

/// Map a `corpus_query!` oracle spelling to its [`CpuOracle`], through `stringify!`'s spacing.
/// An unknown spelling panics naming the accepted set rather than falling through to the
/// exact compare, which would make a typo read as the strictest oracle and pass. Decoded
/// through [`CpuOracle::ALL`], so the accepted set and the list the `ALL` test holds are one.
pub(crate) fn cpu_oracle_mode(keyword: &str) -> CpuOracle {
    CpuOracle::ALL
        .into_iter()
        .find(|oracle| tight(oracle.keyword()) == tight(keyword))
        .unwrap_or_else(|| {
            let known: Vec<&str> = CpuOracle::ALL.iter().map(|o| o.keyword()).collect();
            panic!(
                "cpu result test: unknown oracle keyword '{keyword}' (expected {})",
                known.join("|")
            )
        })
}

/// What fixes the order of the query's answer, read off DataFusion's plan of it at one partition
/// as the order hazard reads it ([`order_hazard::answer_order_of`]), and held per query as
/// [`output_kinds`] is. An sf40 line's is planned at sf1, as its kinds are.
pub(crate) async fn answer_rule_order(dataset: &str, sf: &str, query: &str) -> AnswerOrder {
    static ORDERS: OnceLock<Mutex<HashMap<String, AnswerOrder>>> = OnceLock::new();
    let held = ORDERS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{dataset}/{sf}/{query}");
    if let Some(order) = held.lock().expect("the order cache").get(&key) {
        return order.clone();
    }
    let ctx = session_for(dataset, sf, 1).await;
    let plan = physical_plan(&ctx, dataset, query, &key).await;
    let order = order_hazard::answer_order_of(&plan);
    held.lock()
        .expect("the order cache")
        .insert(key, order.clone());
    order
}

/// `got` against `want` under [`answer_rule_order`], each cell by the class the query's line
/// declares for the device: within the tolerance under `approx_std`, else exact.
pub(crate) async fn answers_meet(
    dataset: &str,
    sf: &str,
    query: &str,
    want: &[RecordBatch],
    got: &[RecordBatch],
) -> Result<(), String> {
    let cells = device_answer::declared_class(dataset, sf, query)?;
    let order = answer_rule_order(dataset, sf, query).await;
    let want = result_text::batches_to_str(want, RowOrder::NoSort);
    let got = result_text::batches_to_str(got, RowOrder::NoSort);
    device_answer::rows_meet(want.trim_end(), got.trim_end(), &order, cells)
}

/// Our DECLARED output type per column, as the DuckDB comparison's cell kinds.
///
/// The LOGICAL plan alone — no physical plan, no mode, no run — so a query no mode can
/// execute still yields the classes its committed section is compared under, and a case that
/// only reads two files stays as cheap as reading them. Held per query: six cases share one
/// query's schema and registering the tables is the whole cost.
pub(crate) async fn output_kinds(dataset: &str, sf: &str, query: &str) -> Vec<CellKind> {
    static KINDS: OnceLock<Mutex<HashMap<String, Vec<CellKind>>>> = OnceLock::new();
    let held = KINDS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = format!("{dataset}/{sf}/{query}");
    if let Some(kinds) = held.lock().expect("the schema cache").get(&key) {
        return kinds.clone();
    }
    let ctx = session_for(dataset, sf, 1).await;
    let kinds: Vec<CellKind> = ctx
        .sql(&query_text(dataset, query))
        .await
        .unwrap_or_else(|e| panic!("{key}: the query does not plan: {e}"))
        .schema()
        .fields()
        .iter()
        .map(|field| match field.data_type() {
            DataType::Float16 | DataType::Float32 | DataType::Float64 => CellKind::Float,
            DataType::Decimal128(_, scale) | DataType::Decimal256(_, scale) => {
                CellKind::Decimal(*scale)
            }
            _ => CellKind::Exact,
        })
        .collect();
    held.lock()
        .expect("the schema cache")
        .insert(key, kinds.clone());
    kinds
}
