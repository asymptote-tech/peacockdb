//! Planning a query: DataFusion's physical plan in, a node tree and its memory model out.
//!
//! One translation, then the sizes, because the halves define each other — a batch size needs
//! the tree it flows through, and the tree's mapping needs a batch size. The translation
//! assumes one number per source and is priced; its loaders are then mapped again at the real
//! ones. The shape does not move.
//!
//! `translator` and `memory_estimation` are subcomponents, so only this component may reach
//! them; the entry points below are what a test elsewhere, or a prototype, drives instead.
mod join_sort_barrier;
mod memory_estimation;
mod not_in;
mod null_count_format;
mod nullability;
mod parquet_nulls;
mod pipeline;
mod translator;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use datafusion::datasource::file_format::parquet::ParquetFormat;
use datafusion::parquet::file::metadata::ParquetMetaData;
use datafusion::physical_plan::ExecutionPlan;

use crate::optimizer::{DecisionLog, LoaderOrdinals, Ordered};
use crate::plan::{GpuNode, PlanError, ScanMetadata};
use crate::stats::{FooterCache, Samples, StatisticsCatalog};

// Only the two `#[cfg(test)]` entry points below name these.
#[cfg(test)]
use crate::plan::{Batching, Expr};
#[cfg(test)]
use datafusion::arrow::datatypes::Schema as ArrowSchema;
#[cfg(test)]
use datafusion::physical_plan::PhysicalExpr;

/// A source reading less than this stops being worth splitting: it has nothing to gain
/// from lanes and would pay a shuffle for them.
///
/// From the sf1 measurement at full projection: the largest table that must stay on one
/// lane is tpcds date_dim at 4,006,445 bytes, the smallest that must not is tpcds
/// web_returns at 8,041,397, and tpch supplier at 1,532,237 sets the floor. 5 MiB sits in
/// that gap nearer the lower end, so date_dim would have to grow 31% to cross it and
/// web_returns shrink 35%. It reads the projected bytes of the surviving row groups, so a
/// narrow scan of a big table falls below it — the rule working, not a value to retune.
pub const SMALL_TABLE_BYTES: u64 = 5 * 1024 * 1024;

/// The planner inputs a mode fixes: how many lanes to aim for, whether a lane holds more
/// than one batch, the budget the estimator divides, and the byte count below which a
/// source stops being worth splitting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanKnobs {
    pub target_partitions: usize,
    pub sizing: BatchSizing,
    /// Read only by [`BatchSizing::Budgeted`]; the other two forms reproduce a plan from
    /// the data alone.
    pub budget: u64,
    pub small_table_bytes: u64,
}

/// The optimizer's switches, every one off by default, which plans the written tree. `pub(crate)`
/// until the CLI is given its flags; `crate::optimizer` reads them by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct OptimizerKnobs {
    pub(crate) filters: bool,
    pub(crate) order: bool,
    pub(crate) probe_first: bool,
    pub(crate) replan: bool,
}

/// What the optimizer reads beside the plan: a dataset's statistics, the footers its scans read,
/// decoded once for the owner's lifetime, and its string columns' samples, without which a `LIKE`
/// is a default. `order` reads them through `optimizer::Estimator`. The filter in flight reads
/// the cache itself when it is made.
#[derive(Clone, Copy)]
pub(crate) struct PlanStatistics<'a> {
    pub(crate) catalog: &'a StatisticsCatalog,
    pub(crate) footers: &'a FooterCache,
    pub(crate) samples: Option<&'a Samples>,
}

/// What a mode asks of the partitioner. The planner's half of [`Batching`]: `Budgeted` has
/// no number until the estimator solves for one, which is why it is a separate word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchSizing {
    OneBatchPerLane,
    OneBatchPerRowGroup,
    Budgeted,
}

/// What a golden's `--- memory ---` section renders: a figure per node in canonical
/// post-order, and the batch size each source was given.
#[derive(Debug, Clone, PartialEq)]
pub struct MemoryModel {
    pub(crate) budget: u64,
    /// Σ over the accumulators — held whatever the batch size, so it is spent first.
    pub(crate) accumulator_bytes: u64,
    /// The part of it that cannot be an overestimate — a build side is its input's rows,
    /// where an aggregate's state rests on a cardinality estimate. Only this part can
    /// refuse a plan.
    pub(crate) certain_accumulator_bytes: u64,
    /// What each source may spend, before its own amplification and size narrow it.
    pub(crate) share_per_source: u64,
    /// `estimated_max_resident_size` per node, indexed by post-order sequence.
    pub(crate) resident: Vec<u64>,
    /// One per source, in post-order sequence — which is the order translation reaches
    /// them, and the order the remap of the loaders takes them in.
    pub(crate) sources: Vec<SourceEstimate>,
}

/// What the walk from one source found, and what it was given for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SourceEstimate {
    pub(crate) seq: usize,
    /// The largest a batch from this source gets on its way to the accumulator that ends
    /// the walk, counting the lanes live at that point.
    pub(crate) amplification: f64,
    pub(crate) target_batch_bytes: u64,
}

/// A batch size below this is not worth deriving: the mapping is quantized to whole row
/// groups anyway, so the model would be pretending to a precision the plan cannot use.
pub(crate) const MIN_TARGET_BATCH_BYTES: u64 = 1 << 20;

/// The written plan: [`plan_optimized`] with every optimizer switch off.
pub fn plan(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
) -> Result<(Box<dyn GpuNode>, MemoryModel), PlanError> {
    plan_optimized(root, knobs, OptimizerKnobs::default(), None)
        .map(|(tree, model, _log, _ordinals)| (tree, model))
}

/// The plan with the optimizer's `switches`, and the log of what it decided. Switches that
/// cannot go together are refused here, before anything is planned, and never fall back.
/// `statistics` is what `order` reads; without them `order` falls back to the written tree. The
/// fourth item is the carried ordinals where the optimizer's tree runs, `None` where the written
/// tree runs.
pub(crate) fn plan_optimized(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    statistics: Option<PlanStatistics<'_>>,
) -> Result<
    (
        Box<dyn GpuNode>,
        MemoryModel,
        DecisionLog,
        Option<LoaderOrdinals>,
    ),
    PlanError,
> {
    crate::optimizer::check_knobs(switches).and_then(|()| {
        plan_with(root, knobs, switches, |written, switches, log| {
            crate::optimizer::optimize(written, switches, knobs.target_partitions, statistics, log)
        })
    })
}

/// [`plan_optimized`] through `optimize` in the optimizer's place, unchecked: the seam a test
/// plants an optimizer that errs, or returns a tree that is refused or dearer, through.
pub(crate) fn plan_with<F>(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
) -> Result<
    (
        Box<dyn GpuNode>,
        MemoryModel,
        DecisionLog,
        Option<LoaderOrdinals>,
    ),
    PlanError,
>
where
    F: FnOnce(&dyn GpuNode, OptimizerKnobs, &mut DecisionLog) -> Result<Option<Ordered>, PlanError>,
{
    pipeline::plan(root, knobs, switches, optimize)
}

pub(crate) fn estimate(root: &dyn GpuNode, budget: u64) -> Result<MemoryModel, PlanError> {
    estimate_roots(&[root], budget)
}

/// [`estimate`] without the budget's refusal: the seed of an order is sized by it, since the
/// ordered tree may fit where the seed does not. A remainder the certain bytes exhaust is 0, so
/// each source's target is the least. Where the tree fits, the two give one model.
pub(crate) fn estimate_unrefused(
    root: &dyn GpuNode,
    budget: u64,
) -> Result<MemoryModel, PlanError> {
    memory_estimation::estimate_unrefused(root, budget)
}

/// The memory model over several roots, indexed by `PlanDag`'s post-order: a shared source is
/// one node, charged one batch per lane once, and a node every root reads is counted once in
/// `accumulator_bytes` and in the shares.
pub(crate) fn estimate_roots(
    roots: &[&dyn GpuNode],
    budget: u64,
) -> Result<MemoryModel, PlanError> {
    memory_estimation::estimate_roots(roots, budget)
}

/// The row groups `keep` names in the parquet file at `path`, with their rows and their bytes
/// over the file ordinals `projected`, and whether each projected column can hold a NULL in
/// them. The translator's metadata pass, for a scan the prototypes rebuild.
#[allow(dead_code)] // callers: prototypes::fuser and its tests, both outside a release build
pub(crate) fn row_group_metadata(
    path: &str,
    projected: &[usize],
    keep: Option<&[u32]>,
) -> Result<ScanMetadata, PlanError> {
    translator::row_group_metadata(path, projected, keep)
}

/// The footer of the parquet at `path`, and per row group and column chunk its NULL count,
/// `None` where it records none: the reader the statistics' footer cache decodes through.
pub(crate) fn footer_null_counts(
    path: &str,
) -> Result<(ParquetMetaData, Vec<Vec<Option<u64>>>), PlanError> {
    parquet_nulls::footer_null_counts(path)
}

/// DataFusion's `NOT IN` is two-valued and so wrong wherever a key can be NULL (#80). This
/// rule rewrites it where the rewrite is exact and refuses it where it is not; `not_in.rs`
/// implements `OptimizerRule` for it and `build_session_state` registers it ahead of
/// `decorrelate_predicate_subquery`.
#[derive(Debug)]
pub(crate) struct NullAwareNotIn;

/// DataFusion 45's `EnforceSorting` pushes a sort, with its `fetch`, below a join that keeps
/// its probe order: a top-N then cuts the probe before it is matched, and a device join keeps
/// no order (#322). This rule puts an identity projection above each such join, which the
/// pushdown does not cross and `ProjectionPushdown` removes; `join_sort_barrier.rs` implements
/// `PhysicalOptimizerRule` for it and `build_session_state` registers it ahead of
/// `EnforceSorting`.
#[derive(Debug)]
pub(crate) struct JoinSortBarrier;

/// Parquet's `FileFormat`, but for the file statistics' NULL counts: parquet 54.2.1 reads a
/// count the footer does not record as zero (#323), which lets `AggregateStatistics` answer
/// `count(c)` as the row count. `null_count_format.rs` implements `FileFormat` for it, and
/// `read_table` lists every table through it.
#[derive(Debug)]
pub(crate) struct NullCountParquet(pub(crate) ParquetFormat);

/// A DataFusion physical plan as a node tree, without the pipeline around it: no
/// validation and no memory model.
///
/// `#[cfg(test)]` because only tests want a tree without the pipeline: `plan_text/tests.rs`
/// and `planner/memory_estimation/tests.rs`. They are the reason this exists rather than
/// `Translator` being reachable: a subcomponent is the parent's alone, and a test in
/// `plan_text` is not the parent.
#[cfg(test)]
pub(crate) fn translate(
    target_partitions: usize,
    batching: Batching,
    plan: &Arc<dyn ExecutionPlan>,
) -> Result<Box<dyn GpuNode>, PlanError> {
    translator::Translator::new(target_partitions, batching).translate(plan)
}

/// One DataFusion physical expression in this engine's own vocabulary. `#[cfg(test)]` for
/// the same reason as [`translate`]: its one caller is
/// `executor/cpu_backend/expr_physical/tests.rs`, a test in another component.
#[cfg(test)]
pub(crate) fn translate_expr(
    expr: &Arc<dyn PhysicalExpr>,
    input_schema: &ArrowSchema,
) -> Result<Expr, PlanError> {
    translator::translate_expr(expr, input_schema)
}
