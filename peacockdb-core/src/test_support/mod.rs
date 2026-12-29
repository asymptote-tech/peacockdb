//! The shared test harness: the testdata root, the planning modes, the golden-text reader,
//! the link-time registry, the result comparators, the corpus goldens and the corpus case.
//!
//! Behind the `test-support` feature, which the crate's dev-dependency on itself turns on —
//! so `cargo test` sees this module and `cargo build` cannot name it. Two audiences are what
//! make it a component rather than a file under `tests/`: the crate's unit tests say
//! `crate::test_support::…`, the binaries `peacockdb_core::test_support::…`, and a copy on
//! each side of that boundary is the drift #49 is about. Its API is declared here like any
//! component's, so everything below is private with `pub(crate)` items, a type that crosses
//! out is declared in this file, and no `pub` signature here names an engine type.

mod answer_rule;
// The prefill's pure half: the harness that calls it is not in a rust-only build, its tests are.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
mod benchmark_prefill;
mod benchmark_report;
mod benchmark_section;
mod benchmark_tree;
// `run_section`, the trailer's writer, serves the benchmark harness, which a rust-only build
// does not compile; its test runs in every shape.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
mod benchmark_trailer;
mod committed;
mod corpus;
#[cfg(not(feature = "rust-only"))]
mod corpus_benchmark;
mod corpus_golden;
#[cfg(not(feature = "rust-only"))]
mod corpus_gpu;
mod corpus_runs;
mod cost_model;
mod dark;
// The device corpus tier is its only caller outside its own tests, and a rust-only build
// does not compile that tier — the comparison lives here precisely so the rung that cannot
// run a device can still show it failing.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
mod device_answer;
mod device_cases;
mod device_schema;
mod duckdb_oracle;
mod duckdb_results;
mod estimates;
mod fingerprint;
mod golden_text;
#[cfg(not(feature = "rust-only"))]
mod gpu_session;
mod missing_null_count;
#[cfg(not(feature = "rust-only"))]
mod node_timing;
mod order_hazard;
// The runtime's reads serve the harness alone; the slug and the five fields serve every shape.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
mod provenance;
mod record;
mod registry;
mod result_text;
mod schema_validation;
mod sirius_results;
#[macro_use]
mod stage_f;
mod stage_o;
mod testdata;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::{DataType, Schema as ArrowSchema};
use datafusion::execution::context::SessionContext;

use crate::executor::{CpuBackend, OutputHook, PlanIndex};
#[cfg(not(feature = "rust-only"))]
use crate::executor::{GpuBackend, GpuBatch, RunObserver, RunReport};
use crate::plan::GpuNode;
use crate::planner::{BatchSizing, OptimizerKnobs, PlanKnobs, SMALL_TABLE_BYTES};

// --- where the testdata is ---------------------------------------------------
//   data    = <root>/<dataset>.sf<sf>/        (parquet)
//   queries = <root>/<dataset>-queries/<query>.sql
//   goldens = <root>/goldens/<dataset>.sf<sf>/<mode>-<tier>.{cpu,cost,result}.txt,
//             one section per query, plus <mode>.plans.txt for the plan tier.

/// The one testdata root. Everything that reads the tree derives its path from here, in the
/// crate and in the binaries alike, which is what stops a second spelling of the rule.
pub fn testdata_root() -> PathBuf {
    testdata::root()
}

/// Replaces a source file under `peacockdb-core/` with `text`, for an `UPDATE_CANONICAL`
/// rewrite of a compiled-in list. Write-only: no path into the checkout is handed out.
pub fn rewrite_source_file(rel: &str, text: &str) {
    testdata::rewrite_source_file(rel, text)
}

/// Replaces an artifact under `llm-wiki/artifacts/` with `text`, for an `UPDATE_CANONICAL`
/// rewrite of a compiled-in artifact. Write-only, as [`rewrite_source_file`]. Kept for
/// `tests/key_stats.rs`, which writes `key-stats/builds.tsv`.
#[cfg(test)]
pub(crate) fn rewrite_artifact(rel: &str, text: &str) {
    testdata::rewrite_artifact(rel, text)
}

pub fn data_dir_for(dataset: &str, sf: &str) -> PathBuf {
    testdata_root().join(format!("{dataset}.sf{sf}"))
}

pub fn queries_dir_for(dataset: &str) -> PathBuf {
    testdata_root().join(format!("{dataset}-queries"))
}

/// The table of the file [`write_missing_null_count_file`] writes.
pub const MISSING_NULL_COUNT_TABLE: &str = missing_null_count::TABLE;

/// Writes a parquet file into `dir` whose column chunks carry statistics and no NULL count,
/// and whose `k` holds NULLs in two of its four row groups; returns its path.
pub fn write_missing_null_count_file(dir: &Path) -> PathBuf {
    missing_null_count::write(dir)
}

/// Per row group, per column chunk of the parquet at `path`, read off its footer's thrift:
/// whether the chunk has statistics, and whether they record a NULL count.
pub fn footer_chunk_statistics(path: &Path) -> Vec<Vec<(bool, bool)>> {
    missing_null_count::chunk_statistics(path)
}

pub fn golden_dir_for(dataset: &str, sf: &str) -> PathBuf {
    testdata_root().join(format!("goldens/{dataset}.sf{sf}"))
}

/// The small fixture the crate's own unit tests plan against.
pub fn testdata_minimal_dir() -> PathBuf {
    testdata_root().join("tpch.minimal")
}

// --- the budget a run is given ------------------------------------------------

/// Resident-memory budget tier handed to `GpuMemoryBudgetRule`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryLimit {
    /// 100 MiB — sits in the gap between the corpus' top query (tpcds q78 ≈ 135.5
    /// MB) and the next one down, so the OOM tests get a real boundary to cross.
    Micro,
    /// 2 GiB.
    Mini,
    /// 12 GiB.
    Standard,
    /// 70 GiB.
    Full,
}

impl MemoryLimit {
    pub const fn bytes(self) -> usize {
        match self {
            MemoryLimit::Micro => 100 * 1024 * 1024,
            MemoryLimit::Mini => 2 * 1024 * 1024 * 1024,
            MemoryLimit::Standard => 12 * 1024 * 1024 * 1024,
            MemoryLimit::Full => 70 * 1024 * 1024 * 1024,
        }
    }

    /// Label component of a device string.
    pub const fn label(self) -> &'static str {
        match self {
            MemoryLimit::Micro => "micro",
            MemoryLimit::Mini => "mini",
            MemoryLimit::Standard => "standard",
            MemoryLimit::Full => "full",
        }
    }

    pub fn from_label(s: &str) -> Option<Self> {
        match s {
            "micro" => Some(MemoryLimit::Micro),
            "mini" => Some(MemoryLimit::Mini),
            "standard" => Some(MemoryLimit::Standard),
            "full" => Some(MemoryLimit::Full),
            _ => None,
        }
    }
}

/// The budget a device run is given, and the one `TIER` plans against: a run under a budget
/// the plan was not priced for measures a plan nobody wrote down.
pub const GPU_BUDGET: usize = MemoryLimit::Mini.bytes();

// --- the five planning modes --------------------------------------------------
// One table, because four tiers plan the same five shapes: the plan goldens, the end-to-end
// tier and the two corpus binaries. A second copy checked against this one is not the same
// thing — an agreement test is opt-in per copy, so the next tier that spells the modes out
// needs someone to remember to write one, and nothing reddens if they do not.

/// The tier every mode is planned at. The plan goldens are written here, so a failure
/// anywhere reads against a committed plan rather than a shape nothing records. The
/// execution goldens carry its label in their names, so the budget and the filename cannot
/// name different tiers.
pub const TIER: MemoryLimit = MemoryLimit::Mini;
pub const BUDGET: u64 = TIER.bytes() as u64;

/// One planning mode: what the goldens call it, and the two knobs that make it distinct.
pub struct Mode {
    /// The golden's spelling, `tp4-sized`.
    pub name: &'static str,
    pub target_partitions: usize,
    pub(crate) sizing: BatchSizing,
}

impl Mode {
    /// The macro's spelling of the same mode, `tp4_sized` — one derivation rather than
    /// a second field, so the two cannot disagree.
    pub fn ident(&self) -> String {
        self.name.replace('-', "_")
    }

    pub(crate) fn knobs(&self) -> PlanKnobs {
        PlanKnobs {
            target_partitions: self.target_partitions,
            sizing: self.sizing,
            budget: BUDGET,
            small_table_bytes: SMALL_TABLE_BYTES,
        }
    }

    /// [`Mode::knobs`] with the one knob a dataset moves. Every corpus call site that knows
    /// its dataset uses this; `knobs()` stays for the callers that have none.
    pub(crate) fn knobs_for(&self, dataset: &str) -> PlanKnobs {
        PlanKnobs {
            small_table_bytes: small_table_bytes_for(dataset),
            ..self.knobs()
        }
    }
}

/// A knob set a corpus cell is run under, by name: its cases are `<kind>_<variant>_<ds>_<q>_<mode>`
/// and its goldens `<mode>-<tier>.<variant>.*.txt`, beside the written cell's, which keep their
/// names. `written` is every optimizer switch off, the plan every comparison is against;
/// `opt` is the opt cells' switches, and an enabling task turns its rule on there.
pub struct Variant {
    pub name: &'static str,
    pub(crate) knobs: OptimizerKnobs,
}

const OFF: OptimizerKnobs = OptimizerKnobs {
    filters: false,
    order: false,
    probe_first: false,
    replan: false,
};

/// The switches stage F ran: filters in flight and no other rule.
pub(crate) const FILTERS_ALONE: OptimizerKnobs = OptimizerKnobs {
    filters: true,
    ..OFF
};

/// The switches stage O ran: the join order and no other rule.
pub(crate) const ORDER_ALONE: OptimizerKnobs = OptimizerKnobs { order: true, ..OFF };

/// The written plan's name, which no case name or file name spells.
pub const WRITTEN: &str = "written";

/// Every variant the corpus knows. An opt cell exists exactly where its written cell is
/// enabled, so the registry gains no column for it.
pub const VARIANTS: [Variant; 2] = [
    Variant {
        name: WRITTEN,
        knobs: OFF,
    },
    Variant {
        name: "opt",
        knobs: OptimizerKnobs {
            filters: true,
            ..OFF
        },
    },
];

/// The variant a case names. Exhaustive: an unknown name panics naming the set.
pub fn variant_named(name: &str) -> &'static Variant {
    VARIANTS
        .iter()
        .find(|variant| variant.name == name)
        .unwrap_or_else(|| {
            let known: Vec<&str> = VARIANTS.iter().map(|variant| variant.name).collect();
            panic!("unknown variant '{name}' (expected one of {known:?})")
        })
}

/// The datasets the corpus covers, each at the one scale factor its goldens are written for.
///
/// The one list: every dataset loop in `plan_goldens.rs`, `test_corpus_goldens.rs` and
/// `test_cost_model.rs` reads this, so a fourth dataset arrives in one edit rather than in a
/// dozen a reader has to find — and a loop someone forgot cannot quietly cover two datasets
/// while its neighbours cover three.
pub const CORPUS_DATASETS: &[(&str, &str)] = &[("tpch", "1"), ("tpcds", "1"), ("pbench", "1")];

/// The byte count below which a source stops being worth splitting, per dataset.
///
/// pbench's five tables are all under the 5 MB threshold, which would plan every pbench scan
/// as one lane — and pbench exists to show the multi-lane shapes the two benchmarks cannot
/// reach: a four-lane `fact`, and one-row-group tables that leave three lanes empty. tpch and
/// tpcds keep the threshold, so none of their plan goldens moves.
pub(crate) fn small_table_bytes_for(dataset: &str) -> u64 {
    match dataset {
        "pbench" => 0,
        _ => SMALL_TABLE_BYTES,
    }
}

/// The five, in the fixed sequence the widget and the `.result.txt` authority both read:
/// the last enabled one wins in each. One lane and one batch is the degenerate end,
/// row-group granularity is the finest the mapping expresses, and the sized mode is the
/// only one a budget moves.
pub const MODES: [Mode; 5] = [
    Mode {
        name: "tp1-single",
        target_partitions: 1,
        sizing: BatchSizing::OneBatchPerLane,
    },
    Mode {
        name: "tp1-rowgroup",
        target_partitions: 1,
        sizing: BatchSizing::OneBatchPerRowGroup,
    },
    Mode {
        name: "tp4-single",
        target_partitions: 4,
        sizing: BatchSizing::OneBatchPerLane,
    },
    Mode {
        name: "tp4-rowgroup",
        target_partitions: 4,
        sizing: BatchSizing::OneBatchPerRowGroup,
    },
    Mode {
        name: "tp4-sized",
        target_partitions: 4,
        sizing: BatchSizing::Budgeted,
    },
];

/// The mode a macro's ident names. Exhaustive over the table: an unlisted ident panics
/// naming the set, rather than being routed to whichever mode a prefix reached first.
pub fn mode_named(ident: &str) -> &'static Mode {
    MODES
        .iter()
        .find(|mode| mode.ident() == ident)
        .unwrap_or_else(|| {
            let known: Vec<String> = MODES.iter().map(Mode::ident).collect();
            panic!("unknown mode '{ident}' (expected one of {known:?})")
        })
}

// --- the golden text format ---------------------------------------------------

/// A node line: its name, its depth in the tree, and every field it carries.
///
/// Indentation is the tree, two spaces per level, so `depth` is what a caller pairs a node
/// with its parent by. Fields keep file order and are borrowed from the line.
pub struct NodeLine<'a> {
    pub name: &'a str,
    pub depth: usize,
    pub fields: Vec<(&'a str, &'a str)>,
}

impl<'a> NodeLine<'a> {
    pub fn field(&self, key: &str) -> Option<&'a str> {
        self.fields
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| *value)
    }

    /// The field as a count. `None` when the field is absent; panics when it is present and
    /// not a number, since that is a renderer defect rather than a line of another kind.
    pub fn count(&self, key: &str) -> Option<u64> {
        self.field(key).map(|value| {
            value.parse().unwrap_or_else(|e| {
                panic!("{}: field `{key}={value}` is not a count: {e}", self.name)
            })
        })
    }
}

/// A node as an execution golden records it: its line, and the per-batch record beneath.
///
/// `in_rows` is nested by child and then by that child's lane; `batch_rows` and
/// `batch_bytes` by this node's lane and then by batch. `abandoned` is per lane and
/// present only where a run left something behind, and `rows_skipped` is a total.
pub struct RunNode<'a> {
    pub line: NodeLine<'a>,
    pub in_rows: Vec<Vec<u64>>,
    pub batch_rows: Vec<Vec<u64>>,
    pub batch_bytes: Vec<Vec<u64>>,
    pub abandoned: Vec<u64>,
    pub rows_skipped: u64,
    /// A load's mapping as it ran, where it differs from the `partition_groups` its line keeps.
    pub executed_groups: Option<Vec<Vec<Vec<u32>>>>,
    /// Indices into the same vector. Depth is the tree, so the parent of a node is the
    /// nearest one above it at one less.
    pub children: Vec<usize>,
}

/// Parse one line of a golden as a node line, or `None` for a line of any other kind.
pub fn parse_node_line(line: &str) -> Option<NodeLine<'_>> {
    golden_text::parse_node_line(line)
}

/// The `== <query>` sections of a golden, in file order.
pub fn ordered_sections(text: &str) -> Vec<(String, String)> {
    golden_text::ordered_sections(text)
}

/// The node lines of a `.cpu.txt` section without `output_rows` and `output_bytes`. The plan
/// fixes the rest of a node line, so two runs of one plan have these lines equal.
pub fn planned_node_lines(section: &str) -> Vec<String> {
    golden_text::planned_node_lines(section)
}

/// Every section where the two texts disagree, one line per section.
pub fn section_differences(canonical: &str, actual: &str) -> Vec<String> {
    golden_text::section_differences(canonical, actual)
}

/// The first line two texts differ on, with a window around the differing column.
pub fn line_difference(expected: &str, actual: &str) -> String {
    golden_text::line_difference(expected, actual)
}

/// `[[[0,1],[2]],[]]`, a mapping as the run and benchmark texts print one: lanes, then
/// batches, then row groups.
pub fn nested_groups(text: &str) -> Vec<Vec<Vec<u32>>> {
    golden_text::nested_groups(text)
}

/// One `.cpu.txt` section: the early-exit marker and every node under it, in file order.
pub fn parse_run_section(body: &str) -> (String, Vec<RunNode<'_>>) {
    golden_text::parse_run_section(body)
}

/// A node as a `.benchmark.txt` section records it: its line, and the line beneath.
///
/// `time_us` is by driving lane and call; `batch_rows` and `batch_bytes` by output lane and
/// batch, as `RunNode`'s, and `None` where the section carries none, as the `h200/` tree's.
pub struct BenchNode<'a> {
    pub line: NodeLine<'a>,
    pub time_us: Vec<Vec<u64>>,
    pub total_us: u64,
    pub batch_rows: Option<Vec<Vec<u64>>>,
    pub batch_bytes: Option<Vec<Vec<u64>>>,
    /// As `RunNode`'s.
    pub executed_groups: Option<Vec<Vec<Vec<u32>>>>,
    /// Indices into the same vector, as `RunNode`'s.
    pub children: Vec<usize>,
}

/// A timed `.benchmark.txt` section: the tree in file order (pre-order, `nodes[0]` the root)
/// and the `--- run ---` trailer's lines in order, each split at its first `=`.
pub struct BenchSection<'a> {
    pub nodes: Vec<BenchNode<'a>>,
    pub trailer: Vec<(&'a str, &'a str)>,
}

impl<'a> BenchSection<'a> {
    /// The trailer's value for `key`. Every line is read: a key held twice is two runs'
    /// trailers in one section, and panics.
    pub fn field(&self, key: &str) -> Option<&'a str> {
        self.trailer
            .iter()
            .filter(|(name, _)| *name == key)
            .map(|(_, value)| *value)
            .reduce(|_, _| panic!("the trailer holds `{key}` twice"))
    }

    /// The field as a count; panics when it is present and not a number, as `NodeLine::count`.
    pub fn count(&self, key: &str) -> Option<u64> {
        self.field(key).map(|value| {
            value
                .parse()
                .unwrap_or_else(|e| panic!("trailer `{key}={value}` is not a count: {e}"))
        })
    }

    /// Every node's `total_us` added: what the trailer's `device_us` must be.
    pub fn tree_device_us(&self) -> u64 {
        self.nodes.iter().map(|node| node.total_us).sum()
    }

    /// The `GpuLoadParquet` nodes' `total_us` added: what `load_us` must be, and the load of a
    /// section written before the trailer carried it.
    pub fn tree_load_us(&self) -> u64 {
        self.nodes
            .iter()
            .filter(|node| node.line.name == crate::plan_text::LOAD_NODE)
            .map(|node| node.total_us)
            .sum()
    }
}

/// One `.benchmark.txt` section, or `None` for a marker (`SKIPPED`) or a failed case's record
/// (`FAILED`). Panics on a line the format does not allow, naming it.
pub fn parse_benchmark_section(body: &str) -> Option<BenchSection<'_>> {
    benchmark_tree::parse_benchmark_section(body)
}

// --- the link-time registry ----------------------------------------------------

/// One test-macro invocation, submitted at the invocation site.
///
/// `kind` + `device` determine the CSV column; keeping them separate rather than baking the
/// column name into each macro means the mapping lives in exactly one place.
#[derive(Debug)]
pub struct RegistryEntry {
    /// "cpu" | "gpu" — which engine ran the case.
    pub kind: &'static str,
    /// The [`Variant`] the case runs: `written` for the cell the registry's column describes,
    /// another name for its twin under that variant's knobs.
    pub variant: &'static str,
    pub dataset: &'static str,
    pub sf: &'static str,
    /// Underscore form, as written in the macro (`shuffle_stddev`, `q12`).
    pub query: &'static str,
    /// The mode's ident, as `Mode::ident` spells it (`tp4_sized`).
    pub device: &'static str,
    /// "enabled" | "skip"
    pub state: &'static str,
}

inventory::collect!(RegistryEntry);

/// One `corpus_query!` line as declared, whatever it expanded to. Separate from
/// [`RegistryEntry`], which is per enabled (query, mode): this is per QUERY, and it is
/// submitted by the `none` arm too, so a declaration with no cases is still readable.
///
/// What reads it is the pairing between the oracles, which is a property of the line
/// rather than of a run, and the DuckDB comparison the line's first oracle names. In the
/// crate's test binary, `device_answer::declared_class` reads the device's class off it.
#[derive(Debug)]
pub struct CorpusDeclaration {
    pub dataset: &'static str,
    pub sf: &'static str,
    pub query: &'static str,
    /// The keyword as written, `stringify!`'s spacing and all — [`DuckdbOracle::parse`]
    /// decodes it, so a line carrying arguments stays one string here.
    pub duckdb_oracle: &'static str,
    pub cpu_oracle: &'static str,
    pub gpu_oracle: &'static str,
    /// The line's last argument, as written: `schema_validation_enabled|disabled`.
    pub schema_validation: &'static str,
}

inventory::collect!(CorpusDeclaration);

/// A parsed CSV row.
#[derive(Debug, Clone)]
pub struct CsvRow {
    pub dataset: String,
    pub sf: String,
    pub query: String,
    /// column -> state
    pub states: BTreeMap<String, String>,
    /// "ok" | "fail" — whether create_physical_plan succeeds for this query.
    pub plan_status: String,
    pub features: Vec<String>,
    pub tickets: Vec<String>,
    /// What each side's result section holds: `result`, `fingerprint`, `cpu|duckdb|gpu` where
    /// the sides differ, or `na` for a query with no line. Held to the goldens by
    /// `the_registry_stored_column_matches_the_goldens_in_both_directions`.
    pub stored: String,
    /// The `corpus_query!` line's three oracles, each its full spelling, and its schema
    /// validation (`enabled|disabled`), copied here so the widget can show them; all four `na`
    /// for a query with no line.
    pub duckdb_oracle: String,
    pub cpu_oracle: String,
    pub gpu_oracle: String,
    pub schema_validation: String,
}

/// The spelling everything but the CSV uses. The CSV's query column is a Rust identifier —
/// the macro takes it as one — so a query is `scan_limit` there and `scan-limit` in every
/// golden section, query file and case name. The two are compared in enough places that a
/// hyphenated query matching no row reads as absent rather than as wrong: `authoritative_mode`
/// returned None for the whole of T19's first batch and nothing went red. This is the one
/// conversion, called at every point the two names meet.
pub fn stem(query: &str) -> String {
    registry::stem(query)
}

/// Parse the committed registry CSV.
pub fn load_csv() -> Vec<CsvRow> {
    registry::load_csv()
}

/// Assert this binary's inventory agrees with the CSV, in BOTH directions, for the columns
/// it owns. `inventory` collects per linked binary, so no single test can see them all.
pub fn assert_registry_matches_csv(owned_columns: &[&str]) {
    registry::assert_registry_matches_csv(owned_columns)
}

// --- comparing an answer --------------------------------------------------------

/// An answer as what a comparison needs of it: its schema, and its rows' digests sorted.
/// Eight bytes a row, which is what makes it safe to hold — an answer held whole is the
/// thing the comparators exist to stop materializing.
#[derive(PartialEq, Eq, Clone)]
pub struct ResultDigest {
    schema: u64,
    rows: Vec<u64>,
}

impl ResultDigest {
    pub fn rows(&self) -> usize {
        self.rows.len()
    }
}

pub fn total_rows(batches: &[RecordBatch]) -> usize {
    batches.iter().map(|b| b.num_rows()).sum()
}

/// Every row rendered, one string each, in batch order.
pub fn rendered_rows(batches: &[RecordBatch]) -> Vec<String> {
    result_text::rendered_rows(batches)
}

pub fn digest_of(batches: &[RecordBatch]) -> ResultDigest {
    result_text::digest_of(batches)
}

/// Whether the two answers are the same multiset of rows under the same schema.
pub fn results_agree(expected: &[RecordBatch], actual: &[RecordBatch]) -> bool {
    result_text::results_agree(expected, actual)
}

/// What a failure prints: the first row the two disagree on, with a few either side.
pub fn first_difference(expected: &[RecordBatch], actual: &[RecordBatch]) -> String {
    result_text::first_difference(expected, actual)
}

/// The answer rendered as a table with its data rows sorted, so two runs that emit the
/// same rows in different orders compare equal.
pub fn batches_to_sorted_str(batches: &[RecordBatch]) -> String {
    result_text::batches_to_sorted_str(batches)
}

/// DataFusion's answer to `sql`, with its columns where it answers zero rows. Its only caller
/// is the end-to-end tier, so a `test-support` build without `test` sees it as dead.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn oracle_answer(
    ctx: &datafusion::execution::context::SessionContext,
    sql: &str,
    what: &str,
) -> Vec<RecordBatch> {
    corpus::oracle_answer(ctx, sql, what).await
}

/// A lower bound on the rendered size, stopping the moment it passes `cap`.
pub fn exceeds_rendered_size(batches: &[RecordBatch], cap: usize) -> bool {
    result_text::exceeds_rendered_size(batches, cap)
}

/// Order-independent result comparison with an OPTIONAL relative tolerance on
/// `Float64` columns.
///
/// - `rel_tol = None`: exact sorted-string equality (the default).
/// - `rel_tol = Some(tol)`: rows are grouped by their NON-float columns
///   (formatted) and every `Float64` cell must agree within `tol` relative error.
///   Used only where the sole divergence from the DataFusion oracle is float
///   summation reassociation across lanes (~1 ULP), which a run at more than one lane
///   incurs and exact-string compare cannot tolerate.
pub fn assert_results_match(
    expected: &[RecordBatch],
    actual: &[RecordBatch],
    rel_tol: Option<f64>,
    query: &str,
) {
    result_text::assert_results_match(expected, actual, rel_tol, query)
}

// --- the DuckDB oracle ----------------------------------------------------------

/// Whether both answers' rows are sorted before they are compared. Written first in every
/// `duckdb(…)` and `golden(…)` spelling; `data_fusion(…)` accepts `sort` only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowOrder {
    /// Both sides sorted, then paired: the query's answer has no order to check.
    Sort,
    /// In the engine's order: the query's plan ends in a sort, so its key sequence is held row
    /// by row and the rows tied on those keys as a multiset ([`AnswerOrder`], #306).
    NoSort,
}

/// What fixes the order of an answer's rows, read off DataFusion's plan of the query at one
/// partition: the answer rule an opt answer meets the written one by
/// (`optimizer-port-design.md`, section 1), and the keys a `no_sort` comparison pairs by (#306).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnswerOrder {
    /// No sort and no cut ends the plan: the rows are a multiset.
    Unordered,
    /// A sort ends the plan and each key is an output column, by position: the keys' sequence
    /// row for row, the rows tied on them as a multiset. `skip` and `fetch` are the cut's, and a
    /// run the cut can split is held by its keys and its count.
    Keyed {
        keys: Vec<usize>,
        skip: usize,
        fetch: Option<usize>,
    },
    /// A sort ends the plan and a key is no output column: row for row.
    Sequence,
    /// A fetch with no sort below it: its count, or a multiset where the answer is shorter than
    /// `fetch` and nothing is skipped.
    UnorderedLimit { skip: usize, fetch: usize },
}

/// How a `duckdb(…)` line compares a cell, its second argument.
#[derive(Clone, Debug, PartialEq)]
pub enum Values {
    /// Every cell equal as rendered.
    Exact,
    /// A decimal cell within one unit in our last rendered place, a float cell within
    /// [`DUCKDB_FLOAT_TOLERANCE`] relative, every other cell exactly.
    Approx,
    /// The named columns within `tolerance`, relative to the larger magnitude, whatever our
    /// cell's type; every other column as [`Values::Approx`]. For a known numeric divergence,
    /// so it takes no ticket.
    Rel {
        tolerance: f64,
        columns: Vec<String>,
    },
}

/// What a `corpus_query!` line asks of DuckDB's answer, written first among its oracles.
///
/// It compares the line's section of `duckdb-result.txt` with the same query's section of
/// `mini.result.txt` (the cpu) or `gpu-result.txt` (the device) BY COLUMN POSITION: the two
/// engines name their output columns differently and a name is not an answer. `rel` and
/// `date` name the columns they apply to, as our result header prints them.
#[derive(Clone, Debug, PartialEq)]
pub enum DuckdbOracle {
    /// `duckdb(<order>, <values>[, date("<column>", …)][, gpu: fingerprint])`. A `dates`
    /// column's DuckDB cell is compared by its date part: DuckDB answers `date ± interval` as
    /// a timestamp where DataFusion answers a date. `gpu_fingerprint` is read by the device
    /// case alone: its section is over the cap and compared by fingerprint, while the cpu's
    /// is compared under the rest of the spelling.
    Compare {
        order: RowOrder,
        values: Values,
        dates: Vec<String>,
        gpu_fingerprint: bool,
    },
    /// `duckdb_fingerprint`: both sides are over the cap and hold a fingerprint.
    Fingerprint,
    /// `duckdb_none`: nothing to compare, one of the two does not answer this query.
    None,
}

impl DuckdbOracle {
    /// Every facet some corpus line must name, so one nothing uses is deleted rather than
    /// carried (`every_duckdb_oracle_is_named_by_some_line`).
    pub const FACETS: [&'static str; 9] = [
        "sort",
        "no_sort",
        "exact",
        "approx",
        "rel",
        "date",
        "fingerprint",
        "none",
        "gpu_fingerprint",
    ];

    /// The spelling as a line writes it. Exhaustive: an unknown spelling panics naming the
    /// grammar, rather than falling through to whichever comparison is laxest.
    pub fn parse(spelled: &str) -> Self {
        duckdb_oracle::parse(spelled)
    }

    /// The order a `Compare` line asks for; `Sort` for the two that compare no rows.
    pub fn row_order(&self) -> RowOrder {
        match self {
            Self::Compare { order, .. } => *order,
            Self::Fingerprint | Self::None => RowOrder::Sort,
        }
    }

    /// The [`Self::FACETS`] this spelling names, plus `date` and `gpu_fingerprint` where it
    /// has them.
    pub fn facets(&self) -> Vec<&'static str> {
        match self {
            Self::Compare {
                order,
                values,
                dates,
                gpu_fingerprint,
            } => {
                let mut facets = vec![
                    match order {
                        RowOrder::Sort => "sort",
                        RowOrder::NoSort => "no_sort",
                    },
                    match values {
                        Values::Exact => "exact",
                        Values::Approx => "approx",
                        Values::Rel { .. } => "rel",
                    },
                ];
                if !dates.is_empty() {
                    facets.push("date");
                }
                if *gpu_fingerprint {
                    facets.push("gpu_fingerprint");
                }
                facets
            }
            Self::Fingerprint => vec!["fingerprint"],
            Self::None => vec!["none"],
        }
    }
}

/// A spelling with its whitespace removed outside double quotes: how every comparison of an
/// oracle spelling — a line's `stringify!` against the registry's copy — is made.
pub fn tight(spelled: &str) -> String {
    duckdb_oracle::tight(spelled)
}

/// What a result section holds instead of its rows when the rendering reached the cap:
/// `rows=`, a line per column, and a hash. Both writers produce it — this harness and
/// `testdata/duckdb_result.py` — byte for byte, so the two can be compared.
pub fn fingerprint_of(batches: &[RecordBatch]) -> String {
    fingerprint::fingerprint_of(batches)
}

/// The same fingerprint over a RENDERED table, for the side that stayed under the cap while
/// the other crossed it. `approximate[i]` says whether column `i` leaves the hash, since a
/// rendering no longer carries the declared types that decide it.
pub fn fingerprint_of_rendered(table: &str, approximate: &[bool]) -> String {
    fingerprint::fingerprint_of_rendered(table, approximate)
}

/// Two over-cap sections compared, where at least one holds a fingerprint. The fingerprinted
/// side declares the column classes and the rendered side is fingerprinted under them.
pub fn compare_over_cap(ours: &str, duckdb: &str, tol: f64) -> Result<(), String> {
    fingerprint::compare_over_cap(ours, duckdb, tol)
}

pub fn is_fingerprint(section: &str) -> bool {
    fingerprint::is_fingerprint(section)
}

/// Whether this section holds the query's rows, as against standing in for them — the
/// `skipped:` marker, or the fingerprint an answer over the cap leaves.
pub fn section_holds_rows(section: &str) -> bool {
    fingerprint::section_holds_rows(section)
}

/// The row count, each column's `nonnull` and class, the approximate triples within `tol`
/// relative, and the hash exactly. A mismatch names the column.
pub fn compare_fingerprints(ours: &str, duckdb: &str, tol: f64) -> Result<(), String> {
    fingerprint::compare_fingerprints(ours, duckdb, tol)
}

/// What a cell's tolerance is read from: our DECLARED output type for that column.
///
/// The rendering alone cannot say it. Ours truncates a decimal at its scale and DuckDB
/// answers a double, so the two agree only to our last place — an absolute gap, where a
/// float's is relative — and nothing in the two strings distinguishes the cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CellKind {
    /// Compared as text: an integer, a string, a date, a boolean, a timestamp.
    Exact,
    Float,
    /// A decimal of this declared scale.
    Decimal(i8),
}

/// Two rendered sections held to what a line's oracle asks of them, BY COLUMN POSITION —
/// the two engines name an aggregate's output differently and a name is not an answer.
pub fn compare_sections(
    oracle: &DuckdbOracle,
    ours: &str,
    duckdb: &str,
    kinds: &[CellKind],
    order: &AnswerOrder,
) -> Result<(), String> {
    duckdb_oracle::compare_sections(oracle, ours, duckdb, kinds, order)
}

/// The cpu's committed answer against DuckDB's, under the oracle the line names. One case
/// per `corpus_query!` line, rust-only: two files read and compared, no run.
pub async fn duckdb_case(dataset: &str, sf: &str, query: &str, oracle: &str) {
    duckdb_oracle::duckdb_case(dataset, sf, query, oracle).await
}

/// The DEVICE's recorded answer at one mode against DuckDB's. One case per enabled device
/// cell, so a mode-dependent device answer meets DuckDB rather than only the last mode's.
pub async fn duckdb_gpu_case(dataset: &str, sf: &str, query: &str, mode: &str, oracle: &str) {
    duckdb_oracle::duckdb_gpu_case(dataset, sf, query, mode, oracle).await
}

/// A recorded answer held to DuckDB's under its line's oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerVerdict {
    /// The two agree, or the line says `duckdb_none` and a side does not answer.
    Meets,
    /// Both answer, and the oracle's comparison says how they differ.
    Differs(String),
    /// A side has no answer the line expects: no recorded section or file, a file another cuDF
    /// recorded, or DuckDB's `failed:`. The text says how to record the missing one.
    Unanswered(String),
    /// DuckDB has no section for the query at all, so there is nothing to hold the answer to.
    /// Only [`sf40_sirius_verdict`] says it: the H100 list's `skipped` rows were never run on
    /// DuckDB, and Sirius runs them.
    NoReference,
}

/// The H100's sf40 answer to `query` (a case list's ident) at `tp1_single`, recorded in
/// `goldens/<dataset>.sf40/gpu-result.txt`, against DuckDB's sf40 answer beside it, under the
/// oracle of the sf1 registry row the benchmark's cell comes from.
pub async fn sf40_answer_verdict(dataset: &str, query: &str) -> AnswerVerdict {
    duckdb_oracle::sf40_verdict(dataset, query, duckdb_oracle::Sf40Answer::Device).await
}

/// Sirius's sf40 answer to `query`, recorded in `goldens/<dataset>.sf40/sirius-result.txt`,
/// against DuckDB's sf40 answer beside it, under the same oracle and comparison as
/// [`sf40_answer_verdict`]. [`AnswerVerdict::NoReference`] where DuckDB has no section for it.
pub async fn sf40_sirius_verdict(dataset: &str, query: &str) -> AnswerVerdict {
    duckdb_oracle::sf40_verdict(dataset, query, duckdb_oracle::Sf40Answer::Sirius).await
}

/// Whether `query`'s plan, at one partition, ends in a sort — under any limit or projection —
/// or why it has no plan. Such a line says `no_sort`.
pub async fn ends_in_sort(dataset: &str, sf: &str, query: &str) -> Result<bool, String> {
    order_hazard::ends_in_sort(dataset, sf, query).await
}

/// The row order a `golden(…)` gpu oracle spells, or `None` for `live_cpu`, which compares
/// against a live cpu run and has no order of its own.
pub fn golden_row_order(gpu_oracle: &str) -> Option<RowOrder> {
    device_answer::golden_row_order(gpu_oracle)
}

/// What a line's spelled row order must be, given whether its plan ends in a sort: `no_sort`
/// exactly when it does.
pub fn line_order_is_right(order: RowOrder, ends_in_sort: bool) -> Result<(), String> {
    order_hazard::line_order_is_right(order, ends_in_sort)
}

/// A line with a device cell, refused if its answer rests on an order a device join does not
/// keep: a limit with no sort above a hash or nested-loop join, or a sorted cut between tied
/// rows that differ. One case per such line, rust-only, so the refusal precedes any device run.
pub async fn device_order_case(dataset: &str, sf: &str, query: &str) {
    order_hazard::device_order_case(dataset, sf, query).await
}

/// A `gpu-result` file's `cudf=` provenance line against the path it was read as: the committed
/// file holds cuDF 25.02's answers and `gpu-result-<v>.txt` holds v's.
pub fn gpu_result_cudf_matches_path(text: &str, version: Option<&str>) -> Result<(), String> {
    corpus_golden::gpu_result_cudf_matches_path(text, version)
}

/// Every enabled device cell against the sections a `gpu-result` file holds, in both
/// directions. `text` is `None` where the file does not exist, which is a failure only where
/// some cell is enabled.
pub fn gpu_result_coverage(
    path: &Path,
    enabled: &BTreeSet<(String, String)>,
    text: Option<&str>,
) -> Result<(), String> {
    duckdb_oracle::gpu_result_coverage(path, enabled, text)
}

/// `golden(…, approx_std)`'s tolerance (`device_answer.rs`), for FLOAT cells only. A decimal cell
/// gets one unit in its declared scale's last place instead: measured cpu-vs-DuckDB decimal
/// differences reach 1.2e-5 relative on tpch q1, so a relative bound cannot serve both.
pub const DUCKDB_FLOAT_TOLERANCE: f64 = 1e-11;

// --- the corpus goldens ---------------------------------------------------------

/// What a section says when it holds no content. One prefix for every such reason, so a
/// reader scanning a file sees the same word wherever a section is not a run.
pub const SKIPPED: &str = "skipped: ";

/// The cuDF the COMMITTED `gpu-result.txt` holds the answers of. Recorded on nebius-gpu's
/// L40S, shad-gpu being down; the stamp carries the cuDF and not the card. One version per
/// file: any other cuDF records `gpu-result-<version>.txt` beside it, which
/// `testdata/.gitignore` lists. The writer and every reader check a file against this one
/// line, so moving the committed file to another cuDF is one edit.
pub(crate) const COMMITTED_CUDF_VERSION: &str = "25.02";

/// Whether this run writes goldens, and how much of the file it owns when it does.
///
/// `UPDATE_CANONICAL`'s contract is a whole file, which a corpus file cannot honour from
/// one case: the sections belong to different cases and a filtered run has only some of
/// them. So the whole-file form is what a full run means, and `PCK_UPDATE_SECTIONS` is the
/// filtered one — the same merge, without the pruning that a whole-file rewrite implies.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Regeneration {
    /// Verify. The default, and what CI always does.
    No,
    /// Merge this section and prune sections no declaration accounts for.
    Whole,
    /// Merge this section and leave every other byte of the file alone.
    Sections,
}

/// `<mode>-<tier>.cpu.txt` — the per-node tree of every query that ran at this mode.
pub fn cpu_golden(dataset: &str, sf: &str, mode: &str) -> PathBuf {
    corpus_golden::cpu_golden(dataset, sf, mode)
}

/// `<mode>-<tier>.cost.txt`, derived per section from the `.cpu.txt` beside it.
pub fn cost_golden(dataset: &str, sf: &str, mode: &str) -> PathBuf {
    corpus_golden::cost_golden(dataset, sf, mode)
}

/// `<mode>-<tier>.<variant>.<kind>.txt`, a variant's `cpu`, `cost` or `decisions` golden beside
/// the written ones; the written plan's own `cpu` and `cost` for `written`.
pub fn variant_golden(dataset: &str, sf: &str, mode: &str, variant: &str, kind: &str) -> PathBuf {
    corpus_golden::variant_golden(dataset, sf, mode, variant, kind)
}

/// `gpu-result.<variant>.txt`, the device answers a variant would record; no cell records one.
pub fn variant_gpu_result_golden(dataset: &str, sf: &str, variant: &str) -> PathBuf {
    corpus_golden::variant_gpu_result_golden(dataset, sf, None, variant)
}

/// `<tier>.result.txt` — one entry per query, keyed by the query alone.
pub fn result_golden(dataset: &str, sf: &str) -> PathBuf {
    corpus_golden::result_golden(dataset, sf)
}

/// `duckdb-result.txt` — DuckDB's answer to every query of this dataset, one section each.
pub fn duckdb_golden(dataset: &str, sf: &str) -> PathBuf {
    corpus_golden::duckdb_golden(dataset, sf)
}

/// `sirius-result.txt` — Sirius's answer to each query it ran, in `duckdb-result.txt`'s format.
pub fn sirius_result_golden(dataset: &str, sf: &str) -> PathBuf {
    corpus_golden::sirius_result_golden(dataset, sf)
}

/// `gpu-result.txt` — the device's own answers, one section per (query, mode). `version`
/// names a cuDF other than the committed one, whose file is gitignored beside it.
pub fn gpu_result_golden(dataset: &str, sf: &str, version: Option<&str>) -> PathBuf {
    corpus_golden::gpu_result_golden(dataset, sf, version)
}

/// The registry's `stored` cell for one corpus query, as the three result goldens say it:
/// `result` or `fingerprint` where every side with a section agrees, else `cpu|duckdb|gpu`.
pub fn stored_of(dataset: &str, sf: &str, query: &str) -> String {
    corpus_golden::stored_of(dataset, sf, query)
}

/// A registry `stored` cell against [`stored_of`]'s, or `None` where they agree; the
/// mismatch names the first side whose part differs.
pub fn stored_mismatch(dataset: &str, query: &str, got: &str, want: &str) -> Option<String> {
    registry::stored_mismatch(dataset, query, got, want)
}

/// A line's `gpu: fingerprint` against its registry `stored` cell, or `None` where the line
/// does not declare it or the cell's gpu part is `fingerprint`.
pub fn gpu_fingerprint_mismatch(
    dataset: &str,
    query: &str,
    duckdb_oracle: &str,
    stored: &str,
) -> Option<String> {
    registry::gpu_fingerprint_mismatch(dataset, query, duckdb_oracle, stored)
}

/// What `PCK_WRITE_GPU_RESULT` asks of a device run.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum GpuRecording {
    /// Record nothing. The variable is unset, or empty — the gate script exports it on every
    /// cycle, so empty is how a cycle that is not recording says so.
    No,
    /// `gpu-result.txt`, the committed cuDF 25.02 file.
    Committed,
    /// `gpu-result-<version>.txt` beside it, which `testdata/.gitignore` lists.
    Versioned(String),
}

/// [`GpuRecording`] read off the process environment.
pub fn gpu_recording() -> GpuRecording {
    device_answer::gpu_recording()
}

/// Read this query's section, or panic naming what a reader has to do next.
pub fn section_of(path: &Path, query: &str) -> String {
    corpus_golden::section_of(path, query)
}

/// Verify one section and never write, whatever the run was asked to regenerate.
pub fn assert_section(path: &Path, query: &str, body: &str) {
    corpus_golden::assert_section(path, query, body)
}

/// Merge one section into the file under an advisory lock, and publish by rename.
pub fn merge_section(
    path: &Path,
    declared: &[(String, Option<String>)],
    query: &str,
    body: &str,
    mode: Regeneration,
) {
    corpus_golden::merge_section(path, declared, query, body, mode)
}

/// The file as it will be written: every declared query in declaration order, this one's
/// section replaced, and each of the others kept as it stands.
pub fn merged_text(
    text: &str,
    declared: &[(String, Option<String>)],
    query: &str,
    body: &str,
    mode: Regeneration,
) -> String {
    corpus_golden::merged_text(text, declared, query, body, mode)
}

// --- the cost model -------------------------------------------------------------

/// One cost category: where its bytes come from and how they are weighted.
pub struct Category {
    pub name: String,
    pub multiplier: f64,
    /// Gpu node types binned into this category (empty = placeholder category).
    pub nodes: Vec<String>,
}

/// The parsed `cost_model.conf`, in file (= `.cost.txt` line) order.
pub struct CostModel {
    pub categories: Vec<Category>,
}

impl CostModel {
    /// Load + parse `cost_model.conf` from under the testdata root.
    pub fn load() -> CostModel {
        cost_model::load()
    }

    /// Derive the `.cost.txt` body from a `.cpu.txt` body; `ctx` names the case in a panic.
    pub fn cost_text_from_cpu(&self, cpu_text: &str, ctx: &str) -> String {
        cost_model::cost_text_from_cpu(self, cpu_text, ctx)
    }

    /// The same derivation over a `.cpu.txt` holding every query in `== <query>` sections.
    pub fn cost_text_from_sections(&self, cpu_text: &str, ctx: &str) -> String {
        cost_model::cost_text_from_sections(self, cpu_text, ctx)
    }
}

// --- the cardinality estimate ---------------------------------------------------

/// Which of a dataset's committed sidecars an estimate reads: `<dataset>.json`, counted exactly,
/// or `<dataset>.hll.json`, counted by HyperLogLog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    Exact,
    Estimated,
}

/// One query of a bench at one mode, estimated.
pub enum EstimatedPlan {
    /// DataFusion or the planner refused it; the reason.
    Refused(String),
    /// It planned, and the estimate failed; the reason.
    Unestimated(String),
    Estimated(EstimatedTree),
}

/// A planned tree's estimate as stage F prints it.
pub struct EstimatedTree {
    /// One per node in preorder: `node <i> <Kind> rows=<n> width=<n> ndv=<n,…|-> null_ppm=<n,…|->`.
    pub lines: Vec<String>,
    /// Each node's number of default marks, in the same order.
    pub marks: Vec<usize>,
    /// Each node's place in a post-order walk, children left to right, in the same order: what
    /// `Kind@<n>` in a reference's `differences.txt` names.
    pub posts: Vec<usize>,
    /// C_out: every join's whole rows times its width, to whole bytes, summed.
    pub join_bytes: u64,
    /// Every figure, the width among them, that is not finite or is negative; an NDV over its
    /// node's rows; a NULL share outside [0, 1].
    pub problems: Vec<String>,
    /// The time the estimate took.
    pub micros: u128,
    /// One block per join cluster, as stage F's `.ordered.txt` prints it, less the `asked` line;
    /// stage O's whole, from [`ordered_plans`].
    pub clusters: String,
    /// Stage O's `guard <verdict> written=<n> ordered=<n>` line, from [`ordered_plans`] alone.
    pub guard: Option<String>,
    /// The plan text of the tree that runs where it is not the written tree, from
    /// [`ordered_plans`] alone.
    pub plan: Option<String>,
}

/// Every query of `dataset` at `sf`, in name order, planned at the mode `mode` names, any of the
/// five (`tp1-single` to `tp4-sized`), with every optimizer switch off, and estimated over the
/// committed `counts` sidecar, its footers and, with `samples`, its committed samples.
pub async fn estimated_plans(
    dataset: &str,
    sf: &str,
    mode: &str,
    counts: Counts,
    samples: bool,
) -> Vec<(String, EstimatedPlan)> {
    estimates::estimated_plans(dataset, sf, mode, counts, samples).await
}

/// Every query of `dataset` at `sf`, in name order, planned at the mode `mode` names with the
/// order alone over the committed `counts` sidecar, its footers and its samples, and rendered as
/// stage O prints it: the cluster blocks, the guard, the node lines of the tree that runs and its
/// plan text where it is not the written tree.
pub async fn ordered_plans(
    dataset: &str,
    sf: &str,
    mode: &str,
    counts: Counts,
) -> Vec<(String, EstimatedPlan)> {
    estimates::ordered_plans(dataset, sf, mode, counts).await
}

// --- what the device holds at a handle ---------------------------------------------
// A cuDF column is a `type_id` and, for a decimal, a scale: no precision, no timezone, no
// nullability. Reading a handle through this projection is what lets a case hold the device
// to a declaration without the export's relabelling in between.

/// `cudf::type_id`, for the types the wire admits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeId {
    Empty,
    Bool8,
    Int8,
    Int16,
    Int32,
    Int64,
    UInt8,
    UInt16,
    UInt32,
    UInt64,
    Float32,
    Float64,
    TimestampDays,
    TimestampSeconds,
    TimestampMilliseconds,
    TimestampMicroseconds,
    TimestampNanoseconds,
    String,
    Decimal128,
}

/// `cudf::data_type`: the id, and the scale a decimal carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceType {
    pub id: TypeId,
    pub scale: Option<i32>,
}

/// A table's columns as the device holds them, in position, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSchema(pub Vec<(String, DeviceType)>);

/// cuDF's interop mapping for an arrow type; a type with no cuDF image panics naming it.
pub fn device_type_of(arrow: &DataType) -> DeviceType {
    device_schema::device_type_of(arrow)
}

pub fn device_schema_of(declared: &ArrowSchema) -> DeviceSchema {
    device_schema::device_schema_of(declared)
}

/// Every column where the device holds something other than the declaration's projection,
/// by position, name and type, in the sink's spelling — or `None`.
pub fn device_divergence(declared: &ArrowSchema, actual: &DeviceSchema) -> Option<String> {
    device_schema::device_divergence(declared, actual)
}

// The two reads below name a raw executor and a `GpuBatch`, so they stay `pub(crate)`. The
// raw read's callers are the device rung — test code under `gpu` — so every other shape
// sees it as dead; the batch read is what the validator below composes.

/// What the device holds at a raw handle of `executor`'s session, rows left where they are.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
pub(crate) fn schema_at(
    executor: *mut peacockdb_ffi::raw::PeacockExecutor,
    handle: u64,
) -> DeviceSchema {
    device_schema::schema_at(executor, handle)
}

/// The same for a batch, which carries its executor and handle.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn schema_of(batch: &GpuBatch) -> DeviceSchema {
    device_schema::schema_at(batch.executor(), batch.handle())
}

// --- a fused plan on the device --------------------------------------------------
// The device half of the fused tests: one tree in a session of its own, and several roots as
// one plan in one session. They name a plan node, so they stay `pub(crate)`; their callers
// are the device rung, so every other shape sees them as dead.

/// `tree`'s answer on the device, run alone through a session over it.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
pub(crate) fn answer_on_the_device(
    tree: &dyn GpuNode,
    join_scratch: u64,
    what: &str,
) -> Vec<RecordBatch> {
    gpu_session::answer_alone(tree, join_scratch, what)
}

/// `tree` run on the device, watched by `observer` where one is given, through a session over
/// it: its report and the regions the device recorded. Node timing is the caller's to turn on.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
pub(crate) fn measured_on_the_device(
    tree: &dyn GpuNode,
    join_scratch: u64,
    observer: Option<&mut dyn RunObserver<GpuBackend>>,
    what: &str,
) -> (RunReport, Vec<crate::executor::Region>) {
    gpu_session::measured_alone(tree, join_scratch, observer, what)
}

/// `tree` run on the device watched by `observer`, through a session over it: its report, which
/// a measured run fills with each scan call's row groups.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
pub(crate) fn observed_on_the_device(
    tree: &dyn GpuNode,
    join_scratch: u64,
    observer: &mut dyn RunObserver<GpuBackend>,
    what: &str,
) -> RunReport {
    gpu_session::observed_alone(tree, join_scratch, observer, what)
}

/// Each root's answer on the device, in root order, the roots run as one plan through one
/// session over all of them.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
pub(crate) fn answers_of_roots_on_the_device(
    roots: &[&dyn GpuNode],
    join_scratch: u64,
    what: &str,
) -> Vec<Vec<RecordBatch>> {
    gpu_session::answers_of_roots(roots, join_scratch, what)
}

// --- the schema validator ---------------------------------------------------------
// A driver output hook holding every batch a node emits to that node's declared schema, in
// the sink's spelling. Both flavours name an engine type, so they stay `pub(crate)`: the
// device corpus installs the gpu one, the end-to-end tier the cpu one.

#[cfg(not(feature = "rust-only"))]
pub(crate) fn gpu_schema_validator<'a>(index: &'a PlanIndex<'a>) -> OutputHook<'a, GpuBackend> {
    schema_validation::gpu_schema_validator(index)
}

/// Its only caller is the end-to-end tier, so a `test-support` build without `test` sees
/// it as dead.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn cpu_schema_validator<'a>(index: &'a PlanIndex<'a>) -> OutputHook<'a, CpuBackend> {
    schema_validation::cpu_schema_validator(index)
}

/// The declaration that switches the hook on, decoded per mode. The device corpus is its
/// only caller, so it carries that caller's gate; the decoder's own tests reach it directly.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn is_validated_at(declared: &str, mode: &Mode, what: &str) -> bool {
    schema_validation::is_validated_at(declared, mode, what)
}

// --- a corpus case ----------------------------------------------------------------
// What the two corpus binaries call, and all they call: dataset, scale factor, query, the
// mode's macro spelling and the oracle keyword, as strings. The plan, the run report and
// the backend stay behind these bodies, which is what keeps the harness a facade and not a
// rename — `no_test_support_signature_names_a_component_type` holds it there.

/// The whole of a cpu corpus case: plan, run, answer, and the three goldens. `mode` is the
/// macro's ident spelling, decoded here rather than at the call site; `duckdb_oracle` and
/// `gpu_oracle` the line's spellings, which decide the row order the result section is written
/// in: the DuckDB half's where it compares, else the golden's, else sorted.
pub async fn cpu_case(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    cpu_oracle: &str,
    duckdb_oracle: &str,
    gpu_oracle: &str,
) {
    corpus::cpu_case(
        dataset,
        sf,
        query,
        mode,
        cpu_oracle,
        duckdb_oracle,
        gpu_oracle,
    )
    .await
}

/// The cpu case of `variant`, one other than written: planned with its switches, its answer held
/// to the written answer by the answer rule, and its three goldens. Under `PCK_OPT_KNOBS` a dark
/// run instead, which writes nothing and holds the cost to the written one.
pub async fn cpu_variant_case(
    variant: &str,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    duckdb_oracle: &str,
    gpu_oracle: &str,
) {
    corpus::cpu_variant_case(variant, dataset, sf, query, mode, duckdb_oracle, gpu_oracle).await
}

/// The whole of a device corpus case under `variant`: plan, run on the device — every batch held
/// to its node's declared schema where `validation` says `schema_validation_enabled` — then the
/// read-only assertions: the variant's log, the mode's `.cpu.txt` section of the variant, and the
/// result the declaration names. A written cell's recorded answer keeps the row order
/// `duckdb_oracle` asks for; another variant records none.
#[cfg(not(feature = "rust-only"))]
pub async fn gpu_case(
    variant: &str,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    gpu_oracle: &str,
    duckdb_oracle: &str,
    validation: &str,
) {
    corpus_gpu::gpu_case(
        variant,
        dataset,
        sf,
        query,
        mode,
        gpu_oracle,
        duckdb_oracle,
        validation,
    )
    .await
}

/// A query planned with some knobs and run on one backend, the filter in flight watching where
/// the knobs turn `filters` on. The device's opt entry and its CPU counterpart give one.
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))] // readers: the device tests
pub(crate) struct SwitchedRun {
    pub(crate) tree: Box<dyn GpuNode>,
    pub(crate) report: crate::executor::RunReport,
    pub(crate) batches: Vec<RecordBatch>,
    /// The decision log, the observer's facts in it.
    pub(crate) log: crate::optimizer::DecisionLog,
    pub(crate) observer: Option<crate::optimizer::InFlight>,
}

/// `query` planned at `mode` with `switches` and run on the CPU, over a `FooterCache` of its
/// own.
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))] // callers: the device tests
pub(crate) async fn switched_on_the_cpu(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    switches: OptimizerKnobs,
) -> SwitchedRun {
    corpus_runs::switched_on_the_cpu(dataset, sf, query, mode, switches).await
}

/// `Err` naming the `fallback` fact where `log` holds one: the optimizer refused its plan, and
/// the written tree ran in its place.
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))] // callers: the device tests
pub(crate) fn no_fallback(log: &str) -> Result<(), String> {
    corpus::no_fallback(log)
}

/// `query` planned at `mode` with `switches` and run on the device by the device's opt entry,
/// which the device opt cell also calls. Where `switches` turn `filters` on, the filter in flight
/// runs over a `FooterCache` of its own.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))] // callers: the device tests
pub(crate) async fn switched_on_the_device(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    switches: OptimizerKnobs,
) -> SwitchedRun {
    let what = format!("{dataset}/{query} at {} on a device", mode.name);
    corpus_gpu::run_on_the_device(dataset, sf, query, mode, switches, false, &what).await
}

/// Stage F's committed texts of one dataset at one mode: the prototype's written plan run with
/// filters in flight and no other rule (`scripts/exec_model/testdata/reference/<dataset>/F/`).
#[derive(Clone, Copy)]
pub struct StageF<'a> {
    /// `<mode>.survivors.txt`.
    pub survivors: &'a str,
    /// `<mode>.costs.txt`.
    pub costs: &'a str,
    /// `differences.txt`, one for the five modes.
    pub differences: &'a str,
}

/// Stage F at `mode`, or `None` for pbench, which it did not run.
pub fn stage_f(dataset: &str, mode: &str) -> Option<StageF<'static>> {
    stage_f::reference(dataset, mode)
}

/// What an `.opt.cost.txt` text has apart from stage F at `mode`, one line each. `written` is the
/// `.cost.txt` text beside it, whose costs stage F planned at.
pub fn costs_off_stage_f(
    mode: &str,
    opt: &str,
    written: &str,
    stage_f: &StageF<'_>,
) -> Vec<String> {
    stage_f::costs_off_stage_f(mode, opt, written, stage_f)
}

/// `Err` where the filters that fired, or the prunes, sum over an `.opt.decisions.txt` text to
/// less than over stage F's `costs` text.
pub fn fired_below_stage_f(decisions: &str, costs: &str) -> Result<(), String> {
    stage_f::fired_below_stage_f(decisions, costs)
}

/// Which mode authors `.result.txt`: the last mode the query declares, in the fixed
/// sequence of five.
pub fn authoritative_mode(dataset: &str, sf: &str, query: &str) -> Option<&'static Mode> {
    corpus::authoritative_mode(dataset, sf, query)
}

/// The row order a corpus line's result sections are written in, from its DuckDB and device
/// oracles as the registry copies them. Kept for `prototypes/fuser/tests/end_to_end.rs`, which
/// holds a fused batch's answers to the result goldens as the CPU corpus tier does.
#[cfg(test)]
pub(crate) fn line_row_order(duckdb_oracle: &str, gpu_oracle: &str) -> RowOrder {
    corpus::line_row_order(duckdb_oracle, gpu_oracle)
}

/// An answer against a committed result section, under the mode that wrote it, in `order`.
/// Kept for `prototypes/fuser/tests/end_to_end.rs`, for the same comparison.
#[cfg(test)]
pub(crate) fn result_matches(
    section: &str,
    mode: &Mode,
    order: RowOrder,
    batches: &[RecordBatch],
) -> Result<(), String> {
    corpus::result_matches(section, mode, order, batches)
}

/// Two answers of `query` held to each other by the answer rule (`optimizer-port-design.md`,
/// section 1), each cell by the class its line declares for the device. Its callers are
/// `tests::end_to_end::prune`, `tests::gpu_tests::prune_cases` and
/// `tests::gpu_tests::filters_cases`, so a `test-support` build without `test` sees it as dead.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) async fn answers_meet(
    dataset: &str,
    sf: &str,
    query: &str,
    want: &[RecordBatch],
    got: &[RecordBatch],
) -> Result<(), String> {
    corpus::answers_meet(dataset, sf, query, want, got).await
}

/// `max(0, min(n, |unlimited| - m))` for `LIMIT n OFFSET m`.
pub fn wanted_rows(available: u64, skip: u64, fetch: Option<u64>) -> u64 {
    corpus::wanted_rows(available, skip, fetch)
}

/// The rows a run returned, counted — what the containment check owes the oracle.
pub fn owed_rows(batches: &[RecordBatch]) -> HashMap<String, usize> {
    corpus::owed_rows(batches)
}

/// Strike off what this slice of the unlimited answer accounts for, and record which owed
/// rows it holds at all.
pub fn take_rows(
    owed: &mut HashMap<String, usize>,
    batches: &[RecordBatch],
    held_at_all: &mut HashSet<String>,
) {
    corpus::take_rows(owed, batches, held_at_all)
}

/// The query without its trailing `LIMIT n [OFFSET m]`, and the interval it carried.
pub fn without_its_limit(sql: &str, what: &str) -> (String, u64, Option<u64>) {
    corpus::without_its_limit(sql, what)
}

// --- the benchmark harness -----------------------------------------------------------
// What `peacock_gpu_benchmarks` calls: its case list's declaration, the file a mode's
// results go to, and the case itself — dataset, scale factor, query and the mode's macro
// spelling, as strings. The plan, the run and the measurement stay behind the body.

/// One benchmark declaration, submitted where it is written.
///
/// Separate from `RegistryEntry`, which is keyed to a column of the coverage CSV: the
/// benchmark list is its own on purpose, because the sf worth timing and the sf worth
/// checking differ. What this answers is narrower — which queries a (dataset, mode) file
/// is supposed to hold a section for.
pub struct BenchmarkCase {
    pub dataset: &'static str,
    pub sf: &'static str,
    /// Underscore form, as written in the macro (`q6`).
    pub query: &'static str,
    /// Underscore form, as written in the macro (`tp1_single`), or `NOT_TIMED`.
    pub mode: &'static str,
}

inventory::collect!(BenchmarkCase);

/// The `mode` a declaration carries when it names no mode at all — a query written down
/// and deliberately not timed. A record rather than an omission, so it reaches every file
/// of its dataset as a marker instead of being absent for an unstated reason.
pub const NOT_TIMED: &str = "none";

/// The sections a `(dataset, sf, mode)` file is declared to hold: the queries timed at
/// this mode, and a marker for each one declared and timed at none.
#[cfg(not(feature = "rust-only"))]
pub fn declared_for(dataset: &str, sf: &str, mode: &str) -> Vec<(String, Option<String>)> {
    corpus_benchmark::declared_for(dataset, sf, mode)
}

/// `testdata/benchmark-results/<device>/<dataset>.sf<sf>/<mode>.benchmark.txt` — one file
/// per (device, dataset, mode), holding a section per query it timed. `device` is a
/// [`device_slug`]. A variant other than written has `<mode>.<variant>.benchmark.txt` beside it.
#[cfg(not(feature = "rust-only"))]
pub fn results_file(device: &str, dataset: &str, sf: &str, mode: &str, variant: &str) -> PathBuf {
    corpus_benchmark::results_file(device, dataset, sf, mode, variant)
}

/// What the tree's loads read, compressed, and emitted in one run, the benchmark's `[load-bytes]`
/// line. It names engine types, so it stays `pub(crate)`; a rust-only build calls it from tests
/// alone.
#[cfg_attr(all(feature = "rust-only", not(test)), allow(dead_code))]
pub(crate) fn load_bytes(
    tree: &dyn crate::plan::GpuNode,
    report: &crate::executor::RunReport,
    what: &str,
) -> (u64, u64) {
    benchmark_trailer::load_bytes(tree, report, what)
}

// --- the per-device case lists -------------------------------------------------

/// The first line of every `<device>/cases.csv`. A row splits at its first five commas, and
/// the note is the rest of the line, commas and all: no quoting, a reason is one line.
pub const DEVICE_CASES_HEADER: &str = "dataset,sf,query,modes,status,note";

/// What became of a case on its device, spelled `ok`, `skipped`, `wrong` in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseStatus {
    Ok,
    Skipped,
    Wrong,
}

/// One row of a device's case list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCase {
    pub dataset: String,
    pub sf: String,
    /// The main list's ident, `_` kept (`aggregate_groupby`).
    pub query: String,
    /// Mode idents in the file's order, `|`-joined there; empty iff `Skipped`.
    pub modes: Vec<String>,
    pub status: CaseStatus,
    /// `Skipped`: the reason; `Wrong`: the ticket, `#NN`; `Ok`: empty.
    pub note: String,
}

/// `testdata/benchmark-results/<device>/cases.csv`, the list `device`'s tree is held to.
pub fn device_cases_path(device: &str) -> PathBuf {
    device_cases::path(device)
}

/// The rows of a device case list. Panics naming the line number and its text on a list the
/// format refuses.
pub fn parse_device_cases(text: &str) -> Vec<DeviceCase> {
    device_cases::parse(text)
}

/// The header and one row per case, each line ending in `\n`; `parse_device_cases` reads it
/// back as `cases`.
pub fn render_device_cases(cases: &[DeviceCase]) -> String {
    device_cases::render(cases)
}

/// Replaces `device`'s `cases.csv` with `text`, staged and renamed, for an `UPDATE_CANONICAL`
/// rewrite.
pub fn write_device_cases(device: &str, text: &str) {
    testdata::rewrite(&device_cases::path(device), text)
}

/// What a device's tree holds for a case in one mode's file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measured {
    Timed,
    /// The failed section's reason, the text after `reason=`.
    Failed(String),
}

/// The sf40 rows a device's tree makes of `candidates`, `(dataset, query, main-list modes)` in
/// main-list order, at those of `modes` each carries. `files(dataset, mode)` is that file's
/// sections by name as the file spells it, `None` without a file; `wrong` is `(dataset, query)` →
/// `#NN`, the list's `wrong` rows as it stands, since the tree knows no tickets. `Err` names a
/// section the tree owes and lacks, or a mark on a query not measured. Rules: build-test.md,
/// "Corpus benchmarks".
pub fn device_lines(
    candidates: &[(String, String, Vec<String>)],
    modes: &[&str],
    files: &dyn Fn(&str, &str) -> Option<BTreeMap<String, Measured>>,
    wrong: &BTreeMap<(String, String), String>,
) -> Result<Vec<DeviceCase>, String> {
    device_cases::lines(candidates, modes, files, wrong)
}

// --- DuckDB's results -------------------------------------------------------------

/// What became of a query in DuckDB's timing pass, spelled `ok`, `failed` in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DuckdbStatus {
    Ok,
    Failed,
}

/// One row of a `duckdb.tsv`: a query's timing on DuckDB's own storage.
#[derive(Debug, Clone, PartialEq)]
pub struct DuckdbRow {
    /// The main list's ident, `_` kept (`aggregate_groupby`).
    pub query: String,
    /// The second-smallest wall time; `None` when failed (`-`).
    pub ms_2nd_min: Option<f64>,
    /// Every timed run, in order; empty when failed.
    pub runs_ms: Vec<f64>,
    /// The on-disk size of the columns the query reads; `None` where DuckDB gave no sizes.
    pub workset_bytes: Option<u64>,
    /// Read from the block device during the reported run; `None` when failed.
    pub disk_read_bytes: Option<u64>,
    /// `yes`, `partial` or `NO`, as written; `-` when failed.
    pub warm: String,
    pub status: DuckdbStatus,
}

/// A `duckdb.tsv`: its `# ` line's `key=value` words in order (duckdb, threads, host, cpu,
/// cores, memory_gib, db, resident_pct), then its rows in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct DuckdbResults {
    pub preamble: Vec<(String, String)>,
    pub rows: Vec<DuckdbRow>,
}

/// `benchmarks/duckdb_minimal.sh --results`' file. Panics naming the line on a missing preamble
/// or column line, a row short of seven fields, a value its column refuses, an unknown status,
/// and a query listed twice.
pub fn parse_duckdb_results(text: &str) -> DuckdbResults {
    duckdb_results::parse(text)
}

// --- Sirius's results -------------------------------------------------------------

/// What became of a query on Sirius, spelled `ok`, `wrong`, `unverified`, `failed`, `skipped` in
/// the file. The first three carry a time; `unverified` is a timed answer DuckDB has none to
/// check against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SiriusStatus {
    Ok,
    Wrong,
    Unverified,
    Failed,
    Skipped,
}

/// One row of a `sirius.tsv`: a query's timing on Sirius from pinned parquet.
#[derive(Debug, Clone, PartialEq)]
pub struct SiriusRow {
    /// The query's stem (`aggregate-groupby`).
    pub query: String,
    /// The second-smallest wall time; `None` when failed or skipped (`-`).
    pub ms_2nd_min: Option<f64>,
    /// Every timed run, in order; empty when failed or skipped.
    pub runs_ms: Vec<f64>,
    /// The second-smallest execution window; `None` when failed or skipped (`-`).
    pub run_ms_2nd_min: Option<f64>,
    /// Every timed run's execution window, in order; empty when failed or skipped.
    pub run_runs_ms: Vec<f64>,
    pub status: SiriusStatus,
    /// Why the row is not `ok`, free text; empty when there is nothing to say (`-`).
    pub note: String,
}

/// A `sirius.tsv`: its `# ` line's `key=value` words (sirius, duckdb, libcudf, cuda, driver,
/// device, host, in that order), then its rows in file order.
#[derive(Debug, Clone, PartialEq)]
pub struct SiriusResults {
    pub preamble: Vec<(String, String)>,
    pub rows: Vec<SiriusRow>,
}

/// The file the Sirius runner writes. Panics naming the line on a preamble that is missing or not
/// the seven keys in order, a wrong column line, a row not of seven fields, a timed status without
/// its time or its run times, a failed or skipped row with a time or a run time, a run count unlike
/// the wall's, an unknown status, and a query listed twice.
pub fn parse_sirius_results(text: &str) -> SiriusResults {
    sirius_results::parse(text)
}

/// The text `parse_sirius_results` reads back to `results`: an `UPDATE_CANONICAL` rewrite of the
/// statuses goes through it.
pub fn write_sirius_results(results: &SiriusResults) -> String {
    sirius_results::write(results)
}

/// `testdata/benchmark-results/<device>/<dataset>.sf<sf>/sirius.tsv`.
pub fn sirius_results_path(device: &str, dataset: &str, sf: &str) -> PathBuf {
    sirius_results::path(device, dataset, sf)
}

/// Replaces a `sirius.tsv` with `text`, staged and renamed, for an `UPDATE_CANONICAL` rewrite.
pub fn replace_sirius_results(device: &str, dataset: &str, sf: &str, text: &str) {
    testdata::rewrite(&sirius_results::path(device, dataset, sf), text)
}

/// The status a row's answer sets: `failed` and `skipped` keep theirs (their `verdict` is
/// `None`); a timed row is `ok` where its answer meets DuckDB's, `wrong` where it differs, and
/// `unverified` where DuckDB has none. `Err` where a timed row's answer or DuckDB's is missing,
/// saying how to record it.
pub fn sirius_status_for(
    recorded: SiriusStatus,
    verdict: Option<AnswerVerdict>,
) -> Result<SiriusStatus, String> {
    sirius_results::status_for(recorded, verdict)
}

// --- the benchmark report page ---------------------------------------------------

/// `ticket_widget.py`'s `DEFAULT_REPO`: the page links each section on GitHub, as `report.html`
/// links its goldens.
pub const REPORT_REPO: &str = "asymptote-tech/peacockdb";

/// A table later tasks add below the page's per-dataset ones (query-fuser's fused batches).
pub struct ReportTable {
    /// The `<h2>`'s anchor.
    pub id: String,
    pub heading: String,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<ReportCell>>,
}

/// One cell of a `ReportTable`; `class` is `off`, `skip` or `na`, the page's colours.
pub struct ReportCell {
    pub text: String,
    pub href: Option<String>,
    pub class: Option<&'static str>,
}

/// `testdata/benchmark-report.html`.
pub fn benchmark_report_path() -> PathBuf {
    benchmark_report::path()
}

/// Replaces the page with `text`, staged and renamed, for an `UPDATE_CANONICAL` rewrite.
pub fn write_benchmark_report(text: &str) {
    testdata::rewrite(&benchmark_report::path(), text)
}

/// The page for the device trees under `root`, a `benchmark-results/` directory. `order` is the
/// main case list's (dataset, query) pairs in file order; `extra` follows the datasets' tables.
pub fn render_benchmark_report(
    root: &Path,
    order: &[(String, String)],
    extra: &[ReportTable],
) -> String {
    benchmark_report::render(root, order, extra)
}

/// `testdata/benchmarks.csv`.
pub fn benchmarks_csv_path() -> PathBuf {
    benchmark_report::csv_path()
}

/// Replaces `benchmarks.csv` with `text`, staged and renamed, for an `UPDATE_CANONICAL` rewrite.
pub fn write_benchmarks_csv(text: &str) {
    testdata::rewrite(&benchmark_report::csv_path(), text)
}

/// Every result of the trees under `root` the page shows but the fused batches, one CSV row each
/// in the page's order (`order` as [`render_benchmark_report`] takes it), under the header
/// `dataset,sf,query,engine,device,mode,load_ms,exec_ms,device_ms,run_ms,wall_ms,peak_gib,status`.
pub fn render_benchmarks_csv(root: &Path, order: &[(String, String)]) -> String {
    benchmark_report::render_csv(root, order)
}

/// `https://github.com/{REPORT_REPO}/blob/master/testdata/{rel}#L{line}`.
pub fn section_href(rel: &str, line: usize) -> String {
    benchmark_report::section_href(rel, line)
}

/// A time cell of the page: microseconds as milliseconds, one decimal. For the fused tables,
/// which `prototypes` builds.
pub(crate) fn report_ms(us: u64) -> String {
    benchmark_report::ms(us)
}

/// A peak cell of the page: bytes as GiB, two decimals.
pub(crate) fn report_gib(bytes: u64) -> String {
    benchmark_report::gib(bytes)
}

/// What became of one benchmark case in its mode's file.
#[derive(Debug, PartialEq, Eq)]
pub enum CaseOutcome {
    /// The run resumes and the file held the case's section, measured under this run's
    /// provenance; nothing ran.
    Held,
    /// Measured, and its section written.
    Measured,
    /// The case, or what ran before its section, panicked with this reason, one line, and its
    /// section records it.
    Failed(String),
}

/// How a failed case's section opens: `status=failed reason=<one line>`, then the run's five
/// provenance lines. A rerun runs the case again.
pub const FAILED: &str = "status=failed reason=";

/// Env var that makes a run resume: `1` keeps every section this run's device, driver, CUDA,
/// cuDF and host measured. Unset or `0` measures every case, whatever its file holds.
pub const RESUME_ENV: &str = "PEACOCK_BENCH_RESUME";

/// Env var bounding one benchmark case, in whole seconds; unset means no bound. A case still
/// running past it is recorded `status=failed reason=timeout: the case ran past <N> s` and the
/// process exits 1, so a resumed rerun skips the case (one process per case: `bench-each.sh`).
pub const CASE_TIMEOUT_ENV: &str = "PEACOCK_BENCH_CASE_TIMEOUT_S";

/// Whether a benchmark run keeps the sections it already measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resume {
    /// Every case measured: a rebuilt binary on the same host is a new measurement, and the
    /// five provenance lines cannot tell it from the last one.
    No,
    /// A section whose trailer ends with this run's five is kept and its case not run: the
    /// rest of a run that was cut short, with the same binary.
    KeepMeasured,
}

impl Resume {
    /// Exhaustive on purpose: any other value is refused naming the two, rather than read as
    /// either — a typo that resumed would keep old numbers, one that did not would re-time hours.
    pub fn from_env() -> Self {
        let Some(value) = std::env::var_os(RESUME_ENV) else {
            return Resume::No;
        };
        match value.to_str() {
            Some("0") => Resume::No,
            Some("1") => Resume::KeepMeasured,
            _ => panic!(
                "{RESUME_ENV}={} is neither `1`, which keeps the sections this run measured, \
                 nor `0`, which measures every case",
                value.to_string_lossy()
            ),
        }
    }
}

/// One case into `path`'s section for `query`. Under [`Resume::KeepMeasured`] a section
/// measured under `provenance` is kept and `case` not run. Otherwise `case` runs,
/// `before_section` takes what it returned beside its body (the record's rows), and the body is
/// merged in; a panic in either is recorded as [`FAILED`] instead.
pub async fn measure_into<T>(
    path: &Path,
    declared: &[(String, Option<String>)],
    query: &str,
    provenance: &Provenance,
    resume: Resume,
    case: impl Future<Output = (String, T)>,
    before_section: impl FnOnce(T),
) -> CaseOutcome {
    benchmark_section::measure_into(
        path,
        declared,
        query,
        provenance,
        resume,
        case,
        before_section,
    )
    .await
}

/// Refuse a run whose dataset is not there, before any case: every case of it would otherwise
/// fail at plan time and write one refusal into each of its sections.
pub fn assert_dataset_present(dataset: &str, sf: &str, what: &str) {
    benchmark_section::assert_dataset_present(dataset, sf, what)
}

/// Time `query` at `mode` on the device: the tree's section and the record's rows.
#[cfg(not(feature = "rust-only"))]
pub async fn benchmark_case(dataset: &str, sf: &str, query: &str, mode: &str) {
    corpus_benchmark::benchmark_case(dataset, sf, query, mode).await
}

// --- the benchmark's parts, for the fused benchmark -----------------------------------
// `prototypes`' fused benchmark measures several roots as one plan under the same pool, cache,
// protocol and trailer as a corpus case. It reaches the harness through these; each names an
// engine type or serves one that does, so they stay `pub(crate)`.

/// What the chosen run cost, as the trailer reports it.
pub(crate) struct RunTotals {
    pub(crate) run_us: u64,
    pub(crate) device_us: u64,
    /// The tree's `GpuLoadParquet` totals, a part of `device_us`.
    pub(crate) load_us: u64,
    pub(crate) peak_bytes: u64,
}

/// The `--- run ---` trailer: the chosen run's totals, every run's time, the allocator, the
/// pinned cache at the end, the prefill and the five.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn run_section(
    totals: &RunTotals,
    spread: &[u64],
    allocator: &str,
    end: &crate::executor::PinnedCache,
    prefill: &crate::executor::PrefillStats,
    provenance: &Provenance,
) -> String {
    benchmark_trailer::run_section(totals, spread, allocator, end, prefill, provenance)
}

/// The benchmark's rmm pool, installed once per process: what the run may hold.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn install_bench_pool() -> crate::executor::RmmPool {
    corpus_benchmark::install_bench_pool()
}

/// Refuse to measure over rmm's default resource or in a debug build.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn assert_fit_to_measure(what: &str) {
    corpus_benchmark::assert_fit_to_measure(what)
}

/// `query` planned at `mode` over `dataset` at `sf`: the session and the tree.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) async fn plan_at(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
) -> (SessionContext, Box<dyn GpuNode>) {
    corpus::plan_at(dataset, sf, query, mode).await
}

/// `files` made resident in the pinned host cache through a session over `roots`.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn prefill_for_roots(
    roots: &[&dyn GpuNode],
    join_scratch: u64,
    files: &[PathBuf],
    what: &str,
) -> Result<crate::executor::PrefillStats, crate::executor::PrefillError> {
    gpu_session::prefill_for_roots(roots, join_scratch, files, what)
}

/// One timed run of `roots` under `cap` in a session of its own, and the device's regions.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn run_roots_timed(
    roots: &[&dyn GpuNode],
    join_scratch: u64,
    cap: std::num::NonZeroUsize,
    what: &str,
) -> Result<(crate::executor::FusedRun, Vec<crate::executor::Region>), crate::executor::RunError> {
    gpu_session::run_roots_timed(roots, join_scratch, cap, what)
}

/// Whether the rounds between two snapshots of the pinned cache read pinned buffers only.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn rounds_were_pinned(
    before: &crate::executor::PinnedCache,
    after: &crate::executor::PinnedCache,
) -> Result<(), String> {
    benchmark_prefill::rounds_were_pinned(before, after)
}

/// One run's record rows, `nodes` as `nodes_as_recorded` gives them.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn record_rows(
    nodes: &[(&str, usize)],
    report: &crate::executor::RunReport,
    measured: &crate::executor::Measurements,
    meta: &RunMeta<'_>,
    run_index: usize,
) -> Vec<String> {
    record::record_rows(nodes, report, measured, meta, run_index)
}

/// The seqs each node's recipe publishes, by post-order: what [`rows_match_the_recipes`] holds
/// a run's rows to.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn declared_steps(recipes: &crate::wire::RecipePlan) -> BTreeMap<usize, BTreeSet<u32>> {
    record::declared_steps(recipes)
}

// --- the calibration record --------------------------------------------------------
// One row per cuDF call, `record.rs`. The binaries reach the writer, the checker and the
// heading; the row builder names the run report and stays behind them.

/// Env var naming the file rows are appended to. Unset ⇒ no record is written, which
/// is why every caller can emit unconditionally.
pub const RECORD_PATH_ENV: &str = "PEACOCK_RECORD_PATH";

/// Env var naming the Nsight pass a run is under. Unset ⇒ [`Capture::None`].
pub const CAPTURE_ENV: &str = "PEACOCK_BENCHMARK_CAPTURE";

/// Which Nsight pass this run is under — and therefore whether its microseconds may be
/// published.
///
/// A captured run is never the reported one: tracing and the memory counters each cost the
/// query several percent, so a capture writes the record and the nvtx ranges the capture
/// joins on, and leaves the `.benchmark.txt` tree alone. It is a property of how the run
/// was launched, and the case cannot see the nsys command line, so it is named here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capture {
    None,
    Trace,
    Metrics,
}

impl Capture {
    /// Exhaustive on purpose: an unnamed value panics naming the two rather than falling
    /// back to `None`, which would publish a captured run's times into the committed tree
    /// with nothing saying they were measured under counters.
    pub fn from_env() -> Self {
        let Some(value) = std::env::var_os(CAPTURE_ENV) else {
            return Capture::None;
        };
        match value.to_str() {
            Some("trace") => Capture::Trace,
            Some("metrics") => Capture::Metrics,
            other => panic!(
                "{CAPTURE_ENV}={other:?} names no Nsight pass — it is `trace` or `metrics`, \
                 and unset for a run that publishes its times"
            ),
        }
    }

    /// As the heading spells it.
    pub fn name(self) -> &'static str {
        match self {
            Capture::None => "none",
            Capture::Trace => "trace",
            Capture::Metrics => "metrics",
        }
    }
}

/// One row per cuDF call, keyed by `(dataset, sf, query, plan node, recipe step, call)`.
///
/// Six coordinates because that is what identifies a call: one plan node publishes several
/// recipe steps, and a batched run drives each once per batch per lane.
///
/// `node_seq` is the post-order position, the space recipes are addressed in; the driver
/// numbers pre-order, so a writer that forgets to translate produces a plausible number
/// from the wrong order. `lane` is the driving lane. `run_index` is the seventh: derivable
/// from where `call_index` restarts, written anyway, since two counting rules can disagree.
pub const COLUMNS: &[&str] = &[
    "dataset",
    "sf",
    "query",
    "mode",
    "node_seq",
    "node_type",
    "lane",
    "recipe_seq",
    "recipe_kind",
    "call_index",
    "run_index",
    "in_rows",
    "in_bytes",
    "out_rows",
    "out_bytes",
    "host_us",
    "device_us",
];

/// What a row cannot be recovered from: which engine produced it, over what data, and
/// under what conditions.
///
/// The last three are constant across a run and go into the file's `#` heading rather than
/// into every row — see [`record_header`]. They are still part of this struct because the
/// heading is written from it. The other two conditions, [`TIMING_MODE`] and [`BUILD`],
/// are not fields at all: the harness refuses to measure under anything else.
pub struct RunMeta<'a> {
    pub dataset: &'a str,
    pub sf: &'a str,
    pub query: &'a str,
    /// The planning mode, `tp4-sized` and the like. The same query
    /// at two modes is a different plan and a different set of calls.
    pub mode: &'a str,
    /// The [`Variant`] the plan was made under; a record heading names one other than `written`.
    pub variant: &'a str,
    pub allocator: &'a str,
    pub capture: Capture,
    pub provenance: &'a Provenance,
}

/// What a benchmark run measured on, as each result trailer and record heading states it:
/// `device=… driver=… cuda=… cudf=… host=…`, in that order. The same plan's microseconds
/// move with every one of the five, so a file that omits one cannot be compared with another.
///
/// Strings as written: `device` is the runtime's name for the card, `driver` the kernel
/// module's release (`580.95.05`), `cuda` the runtime's version (`12.9`), `cudf` the release
/// built against (`25.02.02`).
#[derive(Clone)]
pub struct Provenance {
    pub device: String,
    pub driver: String,
    pub cuda: String,
    pub cudf: String,
    pub host: String,
}

/// The directory under `benchmark-results/` a device's files lie in: its name as one stable
/// path segment, `NVIDIA H100 80GB HBM3` as `h100-80gb-hbm3`. The full name is in each file.
pub fn device_slug(name: &str) -> String {
    provenance::device_slug(name)
}

/// The five as `(key, value)`, in the one order a trailer and a record heading write them.
pub(crate) fn provenance_fields(provenance: &Provenance) -> [(&'static str, &str); 5] {
    provenance::fields(provenance)
}

/// This process's five, read as a benchmark case reads them; panics naming `what` when one
/// cannot be read.
#[cfg(not(feature = "rust-only"))]
pub fn provenance_of_this_run(what: &str) -> Provenance {
    provenance::of_this_run(what)
}

/// The cuDF release this binary was built against, `25.02.02`, as a benchmark's `cudf=` says it.
#[cfg(not(feature = "rust-only"))]
pub fn cudf_release() -> String {
    device_answer::cudf_release()
}

/// The only timing mode a record is written under: the harness sets `NodeTiming::Events`
/// before it plans. A literal because a reader cannot tell events from a host clock by
/// looking at the microseconds, and a run under anything else writes no record at all.
pub const TIMING_MODE: &str = "events";

/// How the harness that writes this was compiled, as the record and the tree both state
/// it. A literal for the same reason: the harness refuses a build with debug assertions
/// before it measures anything, so no other value can reach a written file.
pub const BUILD: &str = "release";

/// Measured executions per case: the width of the tree's `runs=[..]` spread and the number
/// of `run_index` values a case appends here. Declared here, not in the harness, because
/// the rust-only test that reads a committed file has to name the same number and cannot
/// link the harness. Must be >= 2 — the reported run is the second-smallest.
pub const MEASURED_RUNS: usize = 10;

/// The `#` preamble, written once per file. A record has to be readable without this
/// source, and every line in it is one a reader would otherwise guess wrong.
pub fn record_header(meta: &RunMeta<'_>) -> String {
    record::record_header(meta)
}

/// Why the record at `path` is not this run's to append to, if it is not: its `# run:` lines
/// differ from `meta`'s. A missing or empty file is any run's.
pub fn record_heading_mismatch(path: &Path, meta: &RunMeta<'_>) -> Option<String> {
    record::heading_mismatch(path, meta)
}

/// Append this run's rows to `$PEACOCK_RECORD_PATH`, or do nothing if it is unset.
pub fn append_records(rows: &[String], meta: &RunMeta<'_>) {
    record::append_records(rows, meta)
}

/// [`append_records`] to `path` rather than `$PEACOCK_RECORD_PATH`: the fused benchmark's record,
/// which its batches write by path.
#[cfg_attr(all(feature = "rust-only", not(test)), allow(dead_code))]
pub(crate) fn append_records_to(path: &Path, rows: &[String], meta: &RunMeta<'_>) {
    record::append_records_to(path, rows, meta)
}

/// One execution's rows against what its plan declares — every row a cell per column,
/// every row naming a step its own node publishes, a step's calls numbered `0..n` with no
/// gap. `declared` is per post-order node, the seqs its recipe publishes.
pub fn rows_match_the_recipes(
    rows: &[String],
    declared: &BTreeMap<usize, BTreeSet<u32>>,
) -> Result<(), String> {
    record::rows_match_the_recipes(rows, declared)
}

// --- the instrument's structural test ----------------------------------------------
// What `test_node_timing` calls: a query planned once, then executed on the device under
// the timing mode it named, and read back as plain figures.

/// A query planned at a mode and held for repeated device runs.
#[cfg(not(feature = "rust-only"))]
pub struct DevicePlan {
    /// The session the plan was made in, kept for as long as the plan is.
    _ctx: SessionContext,
    tree: Box<dyn GpuNode>,
    /// The mode's `join_scratch_bytes`, which every join's session chunks by.
    join_scratch: u64,
    what: String,
}

/// One execution of a [`DevicePlan`]: the wall clock end to end, the calls that reached a
/// backend executor, the calls the journal holds — zero with timing off — and what the
/// device recorded, counted and summed.
#[cfg(not(feature = "rust-only"))]
pub struct TimedRun {
    pub total_us: u64,
    pub calls: usize,
    pub journalled: usize,
    pub regions: usize,
    pub host_us: u64,
    pub device_us: u64,
}

#[cfg(not(feature = "rust-only"))]
pub async fn device_plan(dataset: &str, sf: &str, query: &str, mode: &str) -> DevicePlan {
    node_timing::device_plan(dataset, sf, query, mode).await
}

/// The per-node timing switch, `off` or `events`; process-global, as the C++ keeps it.
#[cfg(not(feature = "rust-only"))]
pub fn set_node_timing(mode: &str) {
    node_timing::set_node_timing(mode)
}

/// Install the pooled device allocator of `bytes` and report what happened — the
/// `allocator=` line a record carries. Idempotent; the process has one pool.
#[cfg(not(feature = "rust-only"))]
pub fn install_rmm_pool(bytes: u64) -> String {
    crate::executor::install_rmm_pool(bytes).to_string()
}

#[cfg(not(feature = "rust-only"))]
pub fn timed_run(plan: &DevicePlan) -> TimedRun {
    node_timing::timed_run(plan)
}
