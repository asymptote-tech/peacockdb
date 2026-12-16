//! What a build's key holds, read through a backend's `KeyReader`: the cases both backends
//! answer, and the CPU's answers. A key is read lane by lane and the lanes merged, as an
//! observer reads a build at its `BuildDone`. [`ReadEvery`] is that observer. The counts of
//! builds over the written plans are `llm-wiki/artifacts/key-stats/builds.tsv`.

use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{ArrayRef, Int64Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};

use crate::executor::{
    AbiCalls, Backend, BuildDone, CpuBackend, CpuBatch, KeyReader, KeySummary, ObserverAnswer,
    PlanIndex, RunError, RunObserver, merge_key_summaries, run_observed,
};
use crate::plan::{GpuNode, NodeRef, as_node_ref};
use crate::test_support::{MODES, Mode, load_csv, mode_named, plan_at};

use super::synthetic::{cut_to_distinct, key_stats};

/// A hash join's build key column whose type has a summary: the join by its pre-order index,
/// the column by its ordinal in the build side's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildKey {
    pub(crate) join: usize,
    pub(crate) column: usize,
    pub(crate) name: String,
    pub(crate) data_type: DataType,
}

/// Every hash join's build key column of `tree` whose type has a summary, in join order, then
/// key order: the builds a reader reads. A key that appears twice in one join is read once.
pub(crate) fn build_keys(tree: &dyn GpuNode) -> Result<Vec<BuildKey>, String> {
    let index = PlanIndex::build(tree).map_err(|e| e.to_string())?;
    let mut keys: Vec<BuildKey> = Vec::new();
    for (at, indexed) in index.nodes.iter().enumerate() {
        let NodeRef::Join(join) = as_node_ref(indexed.node) else {
            continue;
        };
        let build = indexed.node.children()[0];
        let schema = build
            .kind()
            .schema()
            .ok_or_else(|| format!("join {at}: its build side declares no schema"))?;
        for (column, _) in &join.keys {
            let field = schema.fields.field(*column as usize);
            let key = BuildKey {
                join: at,
                column: *column as usize,
                name: field.name().clone(),
                data_type: field.data_type().clone(),
            };
            if crate::executor::key_type_has_summary(&key.data_type) && !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    Ok(keys)
}

/// One build key read at its `BuildDone`, its lanes merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeyRead {
    pub(crate) key: BuildKey,
    pub(crate) summary: KeySummary,
}

/// Reads every key of `keys` at its join's `BuildDone` through `B`'s `KeyReader`, hands back
/// the calls the readings made, lane by lane, and decides nothing.
pub(crate) struct ReadEvery<B: KeyReader> {
    keys: Vec<BuildKey>,
    /// Reads a column past every batch, so each reading fails.
    planted: bool,
    pub(crate) reads: Vec<KeyRead>,
    backend: PhantomData<B>,
}

impl<B: KeyReader> ReadEvery<B> {
    pub(crate) fn new(keys: Vec<BuildKey>) -> Self {
        Self {
            keys,
            planted: false,
            reads: Vec::new(),
            backend: PhantomData,
        }
    }

    /// An observer whose every reading names a column no batch has.
    pub(crate) fn failing(keys: Vec<BuildKey>) -> Self {
        Self {
            planted: true,
            ..Self::new(keys)
        }
    }
}

impl<B: KeyReader> RunObserver<B> for ReadEvery<B> {
    fn build_done(
        &mut self,
        event: &BuildDone<'_, B>,
        _ctx: &B::Context,
    ) -> Result<ObserverAnswer, String> {
        let mut calls = vec![AbiCalls::default(); event.lanes.len()];
        for key in self.keys.iter().filter(|key| key.join == event.join) {
            let column = match self.planted {
                true => u32::MAX as usize,
                false => key.column,
            };
            let mut parts = Vec::new();
            for (lane, slot) in event.lanes.iter().enumerate() {
                let Some(batch) = slot.batch else {
                    continue;
                };
                let (part, made) = B::read_key(batch, column, &key.data_type)
                    .map_err(|e| format!("key {} on lane {lane}: {e}", key.name))?;
                if let Some(made) = made.recorded() {
                    if calls[lane].recorded().is_none() {
                        calls[lane] = AbiCalls::armed(true);
                    }
                    made.iter().for_each(|call| calls[lane].record(*call));
                }
                parts.push(part.ok_or_else(|| {
                    format!("key {}: no summary of a {}", key.name, key.data_type)
                })?);
            }
            self.reads.push(KeyRead {
                key: key.clone(),
                summary: merge_key_summaries(&key.data_type, &parts),
            });
        }
        Ok(ObserverAnswer {
            decisions: Vec::new(),
            calls,
        })
    }
}

/// The counts, compiled in: a staged binary runs where the checkout is not.
const COUNTS: &str = include_str!("../../../llm-wiki/artifacts/key-stats/builds.tsv");

/// The artifact under `llm-wiki/artifacts/`, for its rewrite.
const COUNTS_PATH: &str = "key-stats/builds.tsv";

const COUNTS_HEADER: &str = "dataset\tmode\tqueries\tbuilds\tkeys";

/// What one dataset at one mode holds over its corpus queries at sf1, on the written plan: the
/// queries, the hash joins with a key a reader reads, and those keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) queries: usize,
    pub(crate) builds: usize,
    pub(crate) keys: usize,
}

impl Counts {
    pub(crate) fn add(&mut self, keys: &[BuildKey]) {
        let mut joins: Vec<usize> = keys.iter().map(|key| key.join).collect();
        joins.dedup();
        self.queries += 1;
        self.builds += joins.len();
        self.keys += keys.len();
    }
}

/// Every line of `text` after its header, by dataset and mode name.
fn parsed_counts(text: &str) -> Vec<((String, String), Counts)> {
    text.lines()
        .skip(1)
        .map(|line| {
            let fields: Vec<&str> = line.split('\t').collect();
            let number = |at: usize| -> usize {
                fields
                    .get(at)
                    .and_then(|n| n.parse().ok())
                    .unwrap_or_else(|| panic!("{COUNTS_PATH}: {line}"))
            };
            let counts = Counts {
                queries: number(2),
                builds: number(3),
                keys: number(4),
            };
            ((fields[0].to_string(), fields[1].to_string()), counts)
        })
        .collect()
}

/// The counts the artifact holds for `dataset` at `mode`. Each pair has one line.
pub(crate) fn recorded_counts(dataset: &str, mode: &Mode) -> Counts {
    let lines: Vec<Counts> = parsed_counts(COUNTS)
        .into_iter()
        .filter(|((d, m), _)| d == dataset && m == mode.name)
        .map(|(_, counts)| counts)
        .collect();
    match lines.as_slice() {
        [counts] => *counts,
        _ => panic!(
            "{COUNTS_PATH}: {} lines for {dataset} at {}; UPDATE_CANONICAL=1 on the CPU cases \
             writes it",
            lines.len(),
            mode.name
        ),
    }
}

/// Writes the line of `dataset` at `mode` into the artifact. The other lines are the compiled-in
/// ones, or the ones this process wrote, in the order of the datasets and [`MODES`].
fn record_counts(dataset: &str, mode: &Mode, counts: Counts) {
    static WRITTEN: Mutex<Vec<((String, String), Counts)>> = Mutex::new(Vec::new());
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if written.is_empty() {
        *written = parsed_counts(COUNTS);
    }
    written.retain(|((d, m), _)| !(d == dataset && m == mode.name));
    written.push(((dataset.to_string(), mode.name.to_string()), counts));
    let rank = |(d, m): &(String, String)| -> (usize, usize) {
        (
            KEY_STATS_DATASETS
                .iter()
                .position(|known| known == d)
                .unwrap_or(usize::MAX),
            MODES
                .iter()
                .position(|known| known.name == m)
                .unwrap_or(usize::MAX),
        )
    };
    written.sort_by_key(|(at, _)| rank(at));
    let body: String = written
        .iter()
        .map(|((d, m), c)| format!("{d}\t{m}\t{}\t{}\t{}\n", c.queries, c.builds, c.keys))
        .collect();
    crate::test_support::rewrite_artifact(COUNTS_PATH, &format!("{COUNTS_HEADER}\n{body}"));
}

/// The datasets whose builds are counted, at sf1.
pub(crate) const KEY_STATS_DATASETS: [&str; 2] = ["tpch", "tpcds"];

/// The corpus queries of `dataset` at sf1 whose CPU cell is on at `mode`, in the registry's
/// order. The registry holds a query by its macro ident, `anti_join` for `anti-join.sql`.
pub(crate) fn corpus_queries(dataset: &str, mode: &Mode) -> Vec<String> {
    let column = format!("cpu_{}", mode.ident());
    load_csv()
        .into_iter()
        .filter(|row| row.dataset == dataset && row.sf == "1")
        .filter(|row| row.states.get(&column).map(String::as_str) == Some("enabled"))
        .map(|row| row.query.replace('_', "-"))
        .collect()
}

/// `query` of `dataset` at sf1 run on the CPU with [`ReadEvery`]: its build keys, and what
/// the observer read.
pub(crate) async fn read_on_the_cpu(
    dataset: &str,
    query: &str,
    mode: &Mode,
) -> (Vec<BuildKey>, Vec<KeyRead>) {
    let what = format!("{dataset}/{query} at {}", mode.name);
    let (ctx, tree) = plan_at(dataset, "1", query, mode).await;
    let keys = build_keys(tree.as_ref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let mut observer = ReadEvery::<CpuBackend>::new(keys.clone());
    run_observed::<CpuBackend>(
        tree.as_ref(),
        &ctx.task_ctx(),
        None,
        None,
        Some(&mut observer),
    )
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    (keys, observer.reads)
}

/// Each build key once, in the order `keys` lists them.
pub(crate) fn in_key_order(keys: &[BuildKey], mut reads: Vec<KeyRead>) -> Vec<KeyRead> {
    reads.sort_by_key(|read| {
        keys.iter()
            .position(|key| *key == read.key)
            .unwrap_or(usize::MAX)
    });
    reads
}

/// The summary of `column` over `lanes`, a lane of `None` holding no batch: each lane read
/// by `B`, then merged. `None` where the key's type has none, on every lane alike.
pub(crate) fn read_lanes<B: KeyReader>(
    lanes: &[Option<B::Batch>],
    column: usize,
    declared: &DataType,
) -> Result<Option<KeySummary>, String> {
    let mut parts = Vec::new();
    for batch in lanes.iter().flatten() {
        match B::read_key(batch, column, declared)?.0 {
            Some(part) => parts.push(part),
            None => return Ok(None),
        }
    }
    let summarized = crate::executor::key_type_has_summary(declared);
    Ok(summarized.then(|| merge_key_summaries(declared, &parts)))
}

/// `batch` as four lanes: the first quarter, an empty batch, nothing, and the rest.
pub(crate) fn four_lanes(batch: &RecordBatch) -> Vec<Option<RecordBatch>> {
    let quarter = batch.num_rows() / 4;
    vec![
        Some(batch.slice(0, quarter)),
        Some(batch.slice(quarter, 0)),
        None,
        Some(batch.slice(quarter, batch.num_rows() - quarter)),
    ]
}

/// The batches the type cases read: the key-stats batch as it is, where most keys hold more
/// than 50 values, and cut to 45, where every key's list is kept.
pub(crate) fn type_batches() -> Vec<(&'static str, RecordBatch)> {
    let whole = key_stats(400, 11);
    let cut = cut_to_distinct(&whole, 45);
    vec![("as is", whole), ("cut to 45", cut)]
}

/// One column of `Int64` keys over lanes, and the summary its lanes hold.
pub(crate) struct EdgeCase {
    pub(crate) name: &'static str,
    pub(crate) lanes: Vec<Option<RecordBatch>>,
    pub(crate) expected: KeySummary,
}

fn keys(values: &[Option<i64>]) -> RecordBatch {
    let schema = Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int64,
        true,
    )]));
    let column: ArrayRef = Arc::new(Int64Array::from(values.to_vec()));
    RecordBatch::try_new(schema, vec![column]).expect("one column")
}

fn listed(values: Vec<i128>, null: bool) -> KeySummary {
    KeySummary {
        data_type: DataType::Int64,
        min: values.first().copied(),
        max: values.last().copied(),
        values: Some(values),
        null,
    }
}

/// The edges both backends hold: 50 values, 51, 50 and a NULL, all NULL, one row, and every
/// lane empty.
pub(crate) fn edge_cases() -> Vec<EdgeCase> {
    let fifty: Vec<Option<i64>> = (0..50).map(|v| Some(v * 7 - 100)).collect();
    let fifty_one: Vec<Option<i64>> = (0..51).map(|v| Some(v * 7 - 100)).collect();
    let mut with_null = fifty.clone();
    with_null.insert(25, None);
    let fifty_listed: Vec<i128> = (0..50).map(|v| v * 7 - 100).collect();
    vec![
        EdgeCase {
            name: "50 values over two lanes",
            lanes: vec![Some(keys(&fifty[..20])), Some(keys(&fifty[20..]))],
            expected: listed(fifty_listed.clone(), false),
        },
        EdgeCase {
            name: "51 values over two lanes",
            lanes: vec![Some(keys(&fifty_one[..30])), Some(keys(&fifty_one[30..]))],
            expected: KeySummary {
                values: None,
                ..listed(vec![-100, 250], false)
            },
        },
        EdgeCase {
            name: "50 values and a NULL",
            lanes: vec![Some(keys(&with_null))],
            expected: listed(fifty_listed, true),
        },
        EdgeCase {
            name: "all NULL",
            lanes: vec![Some(keys(&[None, None])), Some(keys(&[None]))],
            expected: listed(vec![], true),
        },
        EdgeCase {
            name: "one row",
            lanes: vec![None, Some(keys(&[Some(i64::MIN)]))],
            expected: listed(vec![i64::MIN as i128], false),
        },
        EdgeCase {
            name: "every lane empty",
            lanes: vec![Some(keys(&[])), None, Some(keys(&[])), None],
            expected: KeySummary::empty(DataType::Int64),
        },
    ]
}

fn on_cpu(lanes: &[Option<RecordBatch>]) -> Vec<Option<<CpuBackend as Backend>::Batch>> {
    lanes
        .iter()
        .map(|lane| lane.clone().map(CpuBatch::new))
        .collect()
}

#[test]
fn each_type_is_read_on_the_cpu_where_the_gate_reads_it_and_alike_over_four_lanes() {
    for (cut, batch) in type_batches() {
        let schema = batch.schema();
        let one = on_cpu(&[Some(batch.clone())]);
        let four = on_cpu(&four_lanes(&batch));
        for (column, field) in schema.fields().iter().enumerate() {
            let declared = field.data_type();
            let what = format!("{} ({declared}), {cut}", field.name());
            let summary = read_lanes::<CpuBackend>(&one, column, declared)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            let lanes = read_lanes::<CpuBackend>(&four, column, declared)
                .unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(summary, lanes, "{what}: one lane against four");
            if !crate::executor::key_type_has_summary(declared) {
                assert_eq!(summary, None, "{what} has no summary");
                continue;
            }
            let summary = summary.unwrap_or_else(|| panic!("{what} has a summary"));
            assert_eq!(&summary.data_type, declared, "{what}");
            assert_eq!(summary.null, field.name() != "id", "{what}: a NULL");
            match cut {
                "as is" => assert_eq!(summary.values, None, "{what}: past 50 values"),
                _ => {
                    let values = summary.values.as_ref().unwrap_or_else(|| panic!("{what}"));
                    assert!(
                        !values.is_empty() && values.len() <= 45,
                        "{what}: {values:?}"
                    );
                    assert_eq!(values.first().copied(), summary.min, "{what}");
                    assert_eq!(values.last().copied(), summary.max, "{what}");
                }
            }
        }
    }
}

/// The two widths the conversion is for: a `UInt64` above `i64::MAX` and a `Decimal128(38, 4)`
/// past `i64`, each in a kept list.
#[test]
fn the_cut_lists_of_a_wide_unsigned_and_a_wide_decimal_are_past_i64() {
    let (_, cut) = type_batches().remove(1);
    for name in ["u64", "dec38"] {
        let (column, field) = cut
            .schema()
            .column_with_name(name)
            .map(|(at, f)| (at, f.clone()))
            .expect("a key-stats column");
        let summary =
            read_lanes::<CpuBackend>(&on_cpu(&[Some(cut.clone())]), column, field.data_type())
                .expect("reads")
                .expect("a summary");
        let values = summary.values.expect("a kept list");
        assert!(
            values.iter().any(|v| v.unsigned_abs() > i64::MAX as u128),
            "{name}: {values:?}"
        );
    }
}

#[test]
fn the_edges_on_the_cpu() {
    for case in edge_cases() {
        let summary = read_lanes::<CpuBackend>(&on_cpu(&case.lanes), 0, &DataType::Int64)
            .unwrap_or_else(|e| panic!("{}: {e}", case.name));
        assert_eq!(summary, Some(case.expected), "{}", case.name);
    }
}

#[test]
fn a_column_past_the_batch_is_an_error_on_the_cpu() {
    let batch = CpuBatch::new(keys(&[Some(1)]));
    let error = CpuBackend::read_key(&batch, 1, &DataType::Int64).expect_err("one column");
    assert!(error.contains("column 1"), "{error}");
}

/// The counts of `dataset` at `mode` over the written plans of its corpus queries, with no run:
/// the artifact's. Under `UPDATE_CANONICAL` the counts are written to the artifact instead.
async fn the_builds_are_the_artifacts_counts(dataset: &str, mode: &str) {
    let mode = mode_named(mode);
    let mut counts = Counts {
        queries: 0,
        builds: 0,
        keys: 0,
    };
    for query in corpus_queries(dataset, mode) {
        let what = format!("{dataset}/{query} at {}", mode.name);
        let (_, tree) = plan_at(dataset, "1", &query, mode).await;
        counts.add(&build_keys(tree.as_ref()).unwrap_or_else(|e| panic!("{what}: {e}")));
    }
    assert!(counts.keys > 0, "{dataset} at {}: no build key", mode.name);
    if std::env::var_os("UPDATE_CANONICAL").is_some() {
        // The compiled-in counts are the ones this run replaces.
        record_counts(dataset, mode, counts);
        return;
    }
    assert_eq!(
        counts,
        recorded_counts(dataset, mode),
        "{dataset} at {}: the artifact's counts",
        mode.name
    );
}

macro_rules! the_builds_are_the_artifacts_counts {
    ($($dataset:ident: $($mode:ident),+;)+) => {
        $($(
            paste::paste! {
                #[tokio::test]
                async fn [<the_builds_of_ $dataset _at_ $mode _are_the_artifacts_counts>]() {
                    the_builds_are_the_artifacts_counts(stringify!($dataset), stringify!($mode))
                        .await;
                }
            }
        )+)+
    };
}

the_builds_are_the_artifacts_counts! {
    tpch: tp1_single, tp1_rowgroup, tp4_single, tp4_rowgroup, tp4_sized;
    tpcds: tp1_single, tp1_rowgroup, tp4_single, tp4_rowgroup, tp4_sized;
}

/// `query` of `dataset` at sf1 run on the CPU with [`ReadEvery`]: each build key of the written
/// plan is read once.
async fn every_build_is_read_once_on_the_cpu(dataset: &str, query: &str, mode: &str) {
    let mode = mode_named(mode);
    let (keys, reads) = read_on_the_cpu(dataset, query, mode).await;
    assert!(!keys.is_empty(), "{dataset}/{query} has a build key");
    let read: Vec<BuildKey> = in_key_order(&keys, reads)
        .into_iter()
        .map(|read| read.key)
        .collect();
    assert_eq!(read, keys, "{dataset}/{query} at {}", mode.name);
}

#[tokio::test]
async fn every_build_of_tpcds_q13_at_tp4_single_is_read_once_on_the_cpu() {
    every_build_is_read_once_on_the_cpu("tpcds", "q13", "tp4_single").await;
}

#[tokio::test]
async fn every_build_of_tpch_q5_at_tp4_sized_is_read_once_on_the_cpu() {
    every_build_is_read_once_on_the_cpu("tpch", "q5", "tp4_sized").await;
}

#[tokio::test]
async fn a_failed_reading_on_the_cpu_fails_the_run_naming_the_join() {
    let mode = mode_named("tp4_single");
    let (ctx, tree) = plan_at("tpcds", "1", "q13", mode).await;
    let keys = build_keys(tree.as_ref()).expect("a plan");
    assert!(!keys.is_empty(), "q13 has a build key");
    let joins: Vec<String> = keys
        .iter()
        .map(|key| format!("GpuHashJoin {}:", key.join))
        .collect();
    let mut observer = ReadEvery::<CpuBackend>::failing(keys);
    match run_observed::<CpuBackend>(
        tree.as_ref(),
        &ctx.task_ctx(),
        None,
        None,
        Some(&mut observer),
    ) {
        Err(RunError::CallFailed(said)) => {
            assert!(joins.iter().any(|join| said.contains(join)), "{said}");
            assert!(said.contains("the run observer failed"), "{said}");
            assert!(said.contains("column"), "{said}");
        }
        other => panic!("expected the run to fail at a join, got {other:?}"),
    }
}
