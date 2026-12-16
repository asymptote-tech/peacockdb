//! Running a plan: the contracts a backend implements, the batch that crosses them, and the
//! driver that walks the tree calling them.
//!
//! The drivers are generic over [`Backend`], so each backend monomorphizes — no vtable, and
//! `Drop` on a GPU handle is a direct call. That is also what keeps the tier boundary
//! structural: a rust-only target instantiates the drivers only at the CPU backend.
//!
//! The API is not the same in every feature shape. [`GpuBatch`] and the GPU backend exist
//! only where cuDF is linked, so the cfg sits on the declarations rather than only on their
//! modules. The reasons are in `llm-wiki/architecture.md`, under Execution.
mod cpu_batch;
mod driver;
mod errors;
mod forwarder;
mod key_values;
#[cfg(not(feature = "rust-only"))]
mod instrument;
mod key_summary;
mod pinned_cache;
mod row_range;

mod cpu_backend;
// The device backend's callers are the device test rung and the corpus harness behind
// `test-support`; the CLI runs the CPU backend (`peacockdb/src/main.rs` says why). So a plain
// build sees it as dead, and this attribute leaves with the first production device caller.
// The same attribute sits on `GpuBatch`, `GpuBackend` and `GpuContext` below.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
mod gpu_backend;
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
mod gpu_batch;

#[cfg(test)]
mod tests;

#[cfg(all(test, not(feature = "rust-only")))]
mod ffi_tests;

use std::collections::{BTreeSet, HashMap};
use std::num::NonZeroUsize;
use std::path::PathBuf;

use datafusion::arrow::array::{Array, RecordBatch};
use datafusion::arrow::datatypes::DataType;

use crate::plan::ExecutorCategory;
use crate::plan::PlanError;
use crate::plan::{GpuLoadParquet, GpuNode, Reader, RowGroupMapping, RowInterval};
use crate::wire::{AbiSymbol, FbKind, Seq};

#[cfg(not(feature = "rust-only"))]
use peacockdb_ffi::raw::PeacockExecutor;

/// One table's worth of rows, and nothing else about it.
///
/// Ownership is by move — every executor method takes a batch by value, so reuse after
/// consumption is a compile error rather than an unknown-handle throw from C++. Neither
/// implementation is `Clone`: a second consumer of one batch asks for it by name, through
/// [`Batch::share`], so every second owner of a table is visible at its call site.
pub trait Batch {
    fn num_rows(&self) -> usize;
    fn byte_size(&self) -> usize;
    /// A second batch over the same rows, for a second consumer, copying no row: the CPU
    /// clones the arrays' `Arc`s, the device duplicates the handle over the same columns.
    /// Each is consumed or dropped on its own.
    fn share(&self) -> Result<Self, BackendError>
    where
        Self: Sized;
}

/// The CPU backend's batch, and what leaves the device at the unload.
/// Not `Clone`, deliberately — symmetry with `GpuBatch`, whose handle cannot be; a second
/// consumer takes [`Batch::share`].
#[derive(Debug)]
pub struct CpuBatch {
    batch: RecordBatch,
}

impl CpuBatch {
    pub(crate) fn new(batch: RecordBatch) -> Self {
        Self { batch }
    }

    pub fn record_batch(&self) -> &RecordBatch {
        &self.batch
    }

    pub(crate) fn into_record_batch(self) -> RecordBatch {
        self.batch
    }
}

/// A handle to a resident `cudf::table`, plus the session it belongs to.
///
/// The handle is the whole value — no box, no vtable — and `Drop` releases it, which is
/// what keeps a batch the driver abandons from leaking VRAM. A handle an FFI call
/// consumed must skip that drop: C++ erased it, and releasing it again is a use of a
/// dead handle. [`GpuBatch::consume`] is that boundary, and the only place the release
/// is skipped. The executor pointer is BORROWED, as everywhere else on this path: the
/// session outlives every batch drawn from it.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) struct GpuBatch {
    executor: *mut PeacockExecutor,
    handle: u64,
    producer: Seq,
    num_rows: usize,
    byte_size: usize,
}

#[cfg(not(feature = "rust-only"))]
impl GpuBatch {
    /// `producer` is the seq of the call this handle came out of — the same thing C++
    /// records at every registry insert, and the only way a slice or an export can name
    /// the node whose output it handled.
    pub(crate) fn new(
        executor: *mut PeacockExecutor,
        handle: u64,
        producer: Seq,
        num_rows: usize,
        byte_size: usize,
    ) -> Self {
        Self {
            executor,
            handle,
            producer,
            num_rows,
            byte_size,
        }
    }

    pub(crate) fn handle(&self) -> u64 {
        self.handle
    }

    /// The seq of the call that produced this handle. A slice propagates it: the trimmed
    /// rows are still that node's output, which is what C++ charges the region to.
    pub(crate) fn producer(&self) -> Seq {
        self.producer
    }

    /// The session the handle belongs to, for a call that reads the handle and keeps it:
    /// the harness's schema read, so a plain build sees it as dead.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    pub(crate) fn executor(&self) -> *mut PeacockExecutor {
        self.executor
    }

    /// Hand the handle to an FFI call that consumes it — a slice, or an executor call
    /// taking it as an input. The batch is gone by move, and its release is skipped
    /// because C++ has erased the registry entry: releasing again would be a use of a
    /// dead handle. Every other way out of a `GpuBatch` runs `Drop`.
    pub(crate) fn consume(self) -> (*mut PeacockExecutor, u64) {
        gpu_batch::consume(self)
    }
}

/// Why a call failed: a message and no kind, because there is one response to all of them.
/// The driver adds the node and the lane and fails the query — a retry with a smaller batch
/// is #142's adaptive future and not this design.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackendError {
    pub(crate) message: String,
}

impl BackendError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

/// What a call gives back. Every one can fail, and a failure ends the query: the C++ side
/// resets the session and every resident table with it, so there is nothing to resume from.
pub(crate) type CallResult<T> = Result<(T, CallStats), BackendError>;

// The journal below is filled by the device backend and read by the benchmark harness and
// the driver tests; a rust-only build has only the driver stamping it, so the lint is read
// where the fillers and the readers are. The same attribute sits on the measurement types.
/// What an ABI call addressed: a plan node by its kind, or one of the two symbols whose
/// arguments are runtime row counts and that name no node at all.
///
/// The same split [`Call::target`](crate::wire::Call) makes on the wire, and for the same
/// reason: a slice and an export are handed a handle, so the plan has no seq for them and
/// [`FbKind`] has no member either. A record still has to print something for them, and
/// the symbol is what they are.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AbiTarget {
    Node(FbKind),
    Bare(AbiSymbol),
}

impl std::fmt::Display for AbiTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Node(kind) => write!(f, "{kind}"),
            Self::Bare(symbol) => write!(f, "{}", symbol.name()),
        }
    }
}

/// One ABI call an executor made, as its caller saw it.
///
/// C++ measures what a call cost. What it was handed and what it produced are priced here:
/// the call consumes its handles, so by the time the far side could measure the input the
/// registry entries are gone (#152), and C++ prices nothing. The two halves meet on
/// `(seq, call_index)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AbiCall {
    /// The node whose output this call handled. Its own for the two symbols that name a
    /// seq; for a slice and an export, the node that produced the handle — which is what
    /// C++ charges the region to, and the two must agree or the join cannot close.
    pub(crate) seq: Seq,
    pub(crate) target: AbiTarget,
    /// Which call of this seq the session had reached — the number C++ answers with, and
    /// the other half of the key the two records meet on.
    ///
    /// Zero as the backend records it and stamped by the driver, which is the one place
    /// that sees every call in the order they were made. An executor sees only its own.
    pub(crate) call_index: u64,
    pub(crate) in_rows: u64,
    pub(crate) in_bytes: u64,
    pub(crate) out_rows: u64,
    pub(crate) out_bytes: u64,
}

/// The ABI calls one executor call made, collected only while measuring.
///
/// `None` is not "made no calls" — it is "nobody was measuring", and a reader that cannot
/// tell those apart reports a silent backend as a fast one. Boxed so an unmeasured run
/// carries one null pointer rather than a vector's three words, which is the shape the C++
/// side uses for the same reason.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct AbiCalls(Option<Box<Journal>>);

/// The calls, and beside each the row groups it read: a scan's, `None` for every other
/// symbol. Beside rather than inside, so an [`AbiCall`] stays `Copy`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Journal {
    calls: Vec<AbiCall>,
    row_groups: Vec<Option<Vec<u32>>>,
}

#[cfg_attr(feature = "rust-only", allow(dead_code))]
impl AbiCalls {
    /// Armed only for a measured run: unarmed, `record` is a branch and nothing else.
    pub(crate) fn armed(measuring: bool) -> Self {
        Self(measuring.then(Box::default))
    }

    pub(crate) fn record(&mut self, call: AbiCall) {
        if let Some(journal) = &mut self.0 {
            journal.calls.push(call);
            journal.row_groups.push(None);
        }
    }

    /// [`record`](Self::record) for a scan, with the row groups it was handed.
    pub(crate) fn record_scan(&mut self, call: AbiCall, groups: &[u32]) {
        if let Some(journal) = &mut self.0 {
            journal.calls.push(call);
            journal.row_groups.push(Some(groups.to_vec()));
        }
    }

    /// `None` where the run was not measured, which is what keeps an unmeasured node from
    /// rendering as one that made no calls.
    pub(crate) fn recorded(&self) -> Option<&[AbiCall]> {
        self.0.as_deref().map(|journal| journal.calls.as_slice())
    }

    /// Per call [`recorded`](Self::recorded) holds, the row groups it read. Its reader is
    /// `tests::gpu_tests::prune_cases`, so every other build sees it as dead.
    #[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))]
    pub(crate) fn row_groups(&self) -> Option<&[Option<Vec<u32>>]> {
        self.0
            .as_deref()
            .map(|journal| journal.row_groups.as_slice())
    }

    /// For the driver alone, to stamp `call_index` — see the field.
    pub(crate) fn recorded_mut(&mut self) -> Option<&mut [AbiCall]> {
        self.0
            .as_deref_mut()
            .map(|journal| journal.calls.as_mut_slice())
    }
}

/// `scratch_bytes` is the measured transient; `None` when the run is not instrumented.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CallStats {
    pub(crate) scratch_bytes: Option<usize>,
    /// The calls this one made, for a measured run only. The driver holds the coordinates
    /// — which node, which lane, which batch — so a backend reports only what it alone
    /// knows: the seq it addressed and what it handed over.
    pub(crate) calls: AbiCalls,
}

// The executor contracts, one per node category.
//
// Every state transition emits in the same call, so there is no wrong interleaving to
// construct and output timing is a pure function of the call sequence. Every method that
// ends a protocol consumes `self`, which makes four run-time guards the prototype needed
// into compile errors: probing before `set_build`, a second `set_build`, probing after
// `finish_and_fetch`, and accumulating after `mark_done_and_fetch`. The source's consuming
// step removes a fifth — the driver's own exhaustion flag.

pub trait Executor {
    /// State held between calls.
    fn resident_bytes(&self) -> usize;

    /// Pre-call model. May consult `self`, so an accumulator includes its state. Calls
    /// with no input batch — `mark_done_and_fetch`, `finish_and_fetch` — are modeled
    /// with `n_rows = 0, n_bytes = 0`.
    fn scratch_bytes(&self, n_rows: u64, n_bytes: usize) -> usize;
}

pub trait ExecExecutor<B: Backend>: Executor {
    fn exec(&mut self, batch: B::Batch) -> CallResult<B::Batch>;
}

pub trait BatchAccumulatorExecutor<B: Backend>: Executor {
    fn accumulate_and_fetch(&mut self, batch: B::Batch) -> CallResult<Vec<B::Batch>>;
    fn mark_done_and_fetch(self) -> CallResult<Vec<B::Batch>>;
}

/// Parameterized by the BATCH rather than by the backend: an event carries a batch, and
/// binding it to a whole backend would make the type unnameable until one exists.
pub enum LaneEvent<B: Batch> {
    Batch(B),
    Done,
}

pub trait PartitionAccumulatorExecutor<B: Backend>: Executor {
    /// One call per lane event — the shape round-robin driving actually produces. The
    /// call delivering the last lane's `Done` is the emitting call.
    fn accumulate_and_fetch(
        &mut self,
        partition: usize,
        event: LaneEvent<B::Batch>,
    ) -> CallResult<Vec<B::Batch>>;
}

pub trait PartitionEmitterExecutor<B: Backend>: Executor {
    /// Exactly N outputs, some of them empty; N is a plan value, so the count is checked
    /// once inside the returned type rather than at each call site.
    fn emit(&mut self, batch: B::Batch) -> CallResult<Vec<B::Batch>>;
}

/// A typestate: build -> probe -> done, each transition consuming the last state.
pub trait JoinExecutor<B: Backend>: Executor {
    type Probing: ProbingJoin<B>;

    /// `None` is a build side that finished without a batch — a scatter that gave this
    /// lane no rows, or an upstream that emitted nothing at all (#212). It is an argument
    /// rather than a call of its own because the join answers it as it answers a batch of
    /// no rows: what the lane owes is a property of the type, and
    /// [`ProbingJoin::owes_nothing`] reports it.
    fn set_build(self, batch: Option<B::Batch>) -> CallResult<Self::Probing>;
}

pub trait ProbingJoin<B: Backend>: Executor {
    /// At most one batch per call — the one-batch rule, in the type (#220).
    fn probe_and_fetch(&mut self, batch: B::Batch) -> CallResult<Option<B::Batch>>;
    fn finish_and_fetch(self) -> CallResult<Option<B::Batch>>;

    /// A build side of no rows — no batch, or a batch of none — under Inner, Left, LeftSemi,
    /// LeftAnti, LeftMark or RightSemi: every row those emit is built from a build row, so
    /// the lane owes nothing and the driver drops its probe batches without a call. Right,
    /// Full and RightAnti owe their probe rows, padded, and answer `false` (#212).
    fn owes_nothing(&self) -> bool;
}

/// Exhaustion consumes the source, so the driver's slot IS its liveness.
pub enum SourceStep<B: Backend> {
    Batch {
        batch: B::Batch,
        stats: CallStats,
        source: B::Source,
    },
    Exhausted,
}

pub trait SourceExecutor<B: Backend>: Executor {
    fn next_batch(self) -> Result<SourceStep<B>, BackendError>;
}

/// `length: u64::MAX` means to the end. Straight through to the fetch's row range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowRange {
    pub(crate) offset: u64,
    pub(crate) length: u64,
}

impl RowRange {
    /// Every row, which is what a node with no interval above it asks for.
    pub(crate) const WHOLE: Self = Self {
        offset: 0,
        length: u64::MAX,
    };

    /// Whether this names the whole of a batch that size — in which case the call needs no
    /// range at all, and the trace should not read as a trimmed one.
    pub(crate) fn covers(&self, n_rows: u64) -> bool {
        self.offset == 0 && self.length >= n_rows
    }

    /// The rows of a batch this range actually names, as `(offset, length)`. The twin of
    /// C++'s `clamp_row_range` (`node_session.cpp`), which the export and the slice share
    /// so that the two cannot disagree — this is the same rule for the backend that never
    /// crosses the ABI. Both sides' tests read one case table,
    /// `testdata/fixtures/row-range-clamp.txt`, so a drift fails the drifting side.
    pub(crate) fn clamp(&self, n_rows: u64) -> (u64, u64) {
        row_range::clamp(self, n_rows)
    }
}

/// Unload is its own category because it is the one operator whose output is not
/// `B::Batch`: this is where data leaves the device, and the type says so. The row range
/// is a call argument because the count a root-adjacent limit derives from is cross-lane,
/// and an unload instance is per lane — only the driver holds that count.
pub trait UnloadExecutor<B: Backend>: Executor {
    fn unload(&mut self, batch: B::Batch, rows: RowRange) -> CallResult<CpuBatch>;
}

/// One impl per backend, naming a concrete type for the batch and for every executor
/// category. Backend choice is a turbofish at the entry point, not a selector consulted
/// per node.
pub trait Backend: Sized {
    /// What an executor is built from besides its node: the GPU's open session and the
    /// recipe plan its seqs address, the CPU's `TaskContext`.
    type Context;
    type Batch: Batch;
    type Source: SourceExecutor<Self>;
    type Exec: ExecExecutor<Self>;
    type BatchAcc: BatchAccumulatorExecutor<Self>;
    type PartAcc: PartitionAccumulatorExecutor<Self>;
    type Emitter: PartitionEmitterExecutor<Self>;
    type Join: JoinExecutor<Self>;
    type Unload: UnloadExecutor<Self>;

    /// A fresh instance set per call, so the driver instantiates per lane. Construction lives
    /// here rather than on the node, so a node describes what it computes, not the backends.
    ///
    /// `post_order`, the node's position in a children-first walk, is the address `RecipePlan`
    /// indexes by. `PlanIndex` computes it in the walk it already makes; a backend deriving it
    /// from pre-order would be a third walk agreeing with the other two by coincidence.
    ///
    /// `groups` is a load's lane mapping, the lane's batches each a list of row groups, and
    /// empty for every other node. The driver hands it in, not `partition_groups`, because it
    /// may replace a mapping before the load's first run.
    fn executors_for(
        ctx: &Self::Context,
        node: &dyn GpuNode,
        post_order: usize,
        lane: usize,
        groups: &[Vec<u32>],
    ) -> Result<NodeExecutors<Self>, PlanError>;
}

// What a join's build key holds, read for a filter that prunes the probe side in the same run
// (`optimizer-port-design.md`, section 3.3). Only tests call these, so `dead_code` is checked
// in a test build alone.

/// The most distinct values a [`KeySummary`] lists. One more and the summary keeps the range
/// alone, as the prototype's `IN_LIMIT` does.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) const KEY_VALUES_LIMIT: usize = 50;

/// What one key column of a join's build holds. Each value is an `i128`: a signed integer as
/// itself, an unsigned one by its declared type, a date as its days or milliseconds, a
/// timestamp as its count in its unit, a decimal as its unscaled value.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeySummary {
    /// The key's type as the plan schema declares it.
    pub(crate) data_type: DataType,
    pub(crate) min: Option<i128>,
    pub(crate) max: Option<i128>,
    /// The distinct non-NULL values, ascending; `None` above [`KEY_VALUES_LIMIT`], where a
    /// scan is pruned by the range alone. `Some` of an empty list where no row has a non-NULL
    /// key, which prunes every row group.
    pub(crate) values: Option<Vec<i128>>,
    /// Whether a NULL was seen.
    pub(crate) null: bool,
}

#[cfg_attr(not(test), allow(dead_code))]
impl KeySummary {
    /// The summary of no rows: what a build of no batch on any lane holds.
    pub(crate) fn empty(data_type: DataType) -> Self {
        Self {
            data_type,
            min: None,
            max: None,
            values: Some(Vec::new()),
            null: false,
        }
    }
}

/// Whether a key of `data_type` has a [`KeySummary`]: the integers, the dates, the timestamps
/// and `Decimal128`. A float, a string, a boolean or any other key has none, and its filter is
/// not made.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn key_type_has_summary(data_type: &DataType) -> bool {
    key_summary::has_summary(data_type)
}

/// The value at `row` of `array` read as `declared`, `None` for a NULL. An `Err` where the
/// array does not hold `declared`'s values, or `declared` has no summary.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn key_value(
    array: &dyn Array,
    row: usize,
    declared: &DataType,
) -> Result<Option<i128>, String> {
    key_summary::value(array, row, declared)
}

/// The summary of one array read as `declared`, or `None` where `declared` has no summary. An
/// `Err` where the array does not hold `declared`'s values.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn reduce_key(
    array: &dyn Array,
    declared: &DataType,
) -> Result<Option<KeySummary>, String> {
    key_summary::reduce(array, declared)
}

/// The summaries of a key's lanes as one: the reduction of the lanes' rows together. A lane
/// with no batch has no part, and no part at all is [`KeySummary::empty`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn merge_key_summaries(declared: &DataType, parts: &[KeySummary]) -> KeySummary {
    key_summary::merge(declared, parts)
}

/// A backend that reads what a join's build key holds, from the batch a lane's build slot lends
/// at its `BuildDone`. The CPU and GPU backends implement it; a test backend does not.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) trait KeyReader: Backend {
    /// The summary of `column` of `batch` read as `declared`, the plan schema's type, or
    /// `None` where that type has none; and the ABI calls the reading made. An `Err` leaves
    /// the batch as it was.
    fn read_key(
        batch: &Self::Batch,
        column: usize,
        declared: &DataType,
    ) -> Result<(Option<KeySummary>, AbiCalls), String>;
}

/// The CPU backend: every call relays to a DataFusion operator.
pub struct CpuBackend;

/// The GPU backend: every call crosses the ABI.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) struct GpuBackend;

/// What an executor on the GPU backend is built from: the open session, and the recipes whose
/// seqs address the plan that session was given.
///
/// The pointer is BORROWED, as everywhere on this path — the session outlives every
/// executor drawn from it, and the handles they hand each other.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) struct GpuContext {
    pub(crate) executor: *mut PeacockExecutor,
    pub(crate) recipes: crate::wire::RecipePlan,
}

/// Which trait drives a node, with the executor stored inline — the match compiles to a
/// jump. `ProbingJoin` is absent because it comes from `set_build`, not from the backend.
pub enum NodeExecutors<B: Backend> {
    Source(B::Source),
    Exec(B::Exec),
    BatchAccumulator(B::BatchAcc),
    PartitionAccumulator(B::PartAcc),
    PartitionEmitter(B::Emitter),
    Join(B::Join),
    Unload(B::Unload),
    /// GpuMergePartitions, GpuUnion, GpuInterleave — routing only, no backend.
    BatchForwarder(Forwarder),
    /// GpuHoldBuffer — a store the driver keeps per lane, no backend.
    HoldBuffer,
}

impl<B: Backend> NodeExecutors<B> {
    /// What the returned set drives. The driver checks it against the node's own
    /// category, so a backend wiring a node to the wrong trait fails where it was built
    /// rather than at the first call that finds the wrong method.
    pub(crate) fn category(&self) -> ExecutorCategory {
        match self {
            Self::Source(_) => ExecutorCategory::Source,
            Self::Exec(_) => ExecutorCategory::Exec,
            Self::BatchAccumulator(_) => ExecutorCategory::BatchAccumulator,
            Self::PartitionAccumulator(_) => ExecutorCategory::PartitionAccumulator,
            Self::PartitionEmitter(_) => ExecutorCategory::PartitionEmitter,
            Self::Join(_) => ExecutorCategory::Join,
            Self::Unload(_) => ExecutorCategory::Unload,
            Self::BatchForwarder(_) => ExecutorCategory::BatchForwarder,
            Self::HoldBuffer => ExecutorCategory::HoldBuffer,
        }
    }
}

/// Routes whole batches into a new lane numbering; never touches rows, never buffers.
/// No backends and no `CallStats` — routing is driver work, and a batch's bytes are
/// already accounted as driver-held in flight.
pub(crate) trait BatchForwarder {
    /// The (child index, child lane) pairs feeding output lane p, in service order.
    fn sources_of(&self, out_lane: usize) -> Vec<(usize, usize)>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Forwarder {
    /// N -> 1: lane 0 takes every lane of the one child, round-robin.
    MergePartitions { n: usize },
    /// Lane counts sum: output lane k is served by exactly one (child, lane).
    Union { lanes: Vec<(usize, usize)> },
    /// Child-major: output lane p is lane p of each child, which is why the inputs must
    /// share a hash distribution.
    Interleave { children: usize, n: usize },
}

/// One of this engine's expressions back in DataFusion's own vocabulary, which is what the
/// CPU backend hands its operators.
///
/// `#[cfg(test)]` because its only caller is `plan/tests/aggregate.rs`, and a test in
/// another component cannot reach an implementation module. Without the cfg a plain build
/// reports it dead.
#[cfg(test)]
pub(crate) fn physical_expr(
    expr: &crate::plan::Expr,
    input: &datafusion::arrow::datatypes::Schema,
    registry: &dyn datafusion::execution::FunctionRegistry,
) -> Result<std::sync::Arc<dyn datafusion::physical_plan::PhysicalExpr>, PlanError> {
    cpu_backend::physical_expr(expr, input, registry)
}

/// Whether DataFusion answers rows at this join's finish, over `build` and one `probe` batch.
///
/// `#[cfg(test)]` because its only caller is `wire/tests.rs`, which checks that answer
/// against the recipe's `AtDone` call. Two hops rather than one: `cpu_backend` declares
/// `mod join;` privately, so this module cannot name `CpuJoin` either.
#[cfg(test)]
pub(crate) fn has_finish_pass(
    node: &crate::plan::GpuHashJoin,
    build: datafusion::arrow::array::RecordBatch,
    probe: datafusion::arrow::array::RecordBatch,
    ctx: std::sync::Arc<datafusion::execution::TaskContext>,
) -> Result<bool, PlanError> {
    cpu_backend::has_finish_pass(node, build, probe, ctx)
}

/// Row `row` of `array` as `i128`, the units a key's range is compared in: a signed integer as
/// itself, an unsigned one by its declared type, a date or a timestamp of any unit and zone as its
/// count, a `Decimal128` as its unscaled value. NULL, and any other type, is none.
pub(crate) fn value_as_i128(
    array: &dyn datafusion::arrow::array::Array,
    row: usize,
) -> Option<i128> {
    key_values::as_i128(array, row)
}

/// The routing a node declares, which is a property of the node rather than of a backend —
/// every backend would compute the same thing, so it is read off the node by whoever routes.
pub(crate) fn forwarder_for(node: &dyn GpuNode) -> Forwarder {
    forwarder::forwarder_for(node)
}

/// Which check refused the call. It crosses the boundary as data because a caller may one
/// day answer the two differently — a pre-call refusal is a call that never ran, where a
/// post-call one is work already done. Today both end the query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    PreCall,
    PostCall,
}

impl When {
    /// The words the message uses. Kept beside the variant so the field and the sentence
    /// cannot drift: the field is for code and the sentence is for a person, and neither
    /// replaces the other.
    pub(crate) fn describe(&self) -> &'static str {
        match self {
            Self::PreCall => "before the call",
            Self::PostCall => "after it",
        }
    }
}

/// What can go wrong while a plan runs, as against [`PlanError`], which is what can go
/// wrong before it does. A trip is a clean query failure, and what it promises is narrow:
/// a check that sees an accounted total over budget fails the query. The peak is an
/// observation taken elsewhere and is not what is checked, so it can exceed a budget that
/// never tripped — see the Memory accounting section of the task spec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// One kind of failure with a phase, rather than two kinds: every caller that does not
    /// care about the phase — the DataFusion conversion, `Display` — keeps one arm, and a
    /// pair of variants mapping to the same thing is a pair that drifts.
    BudgetExceeded { when: When, message: String },
    /// A protocol violation no type can reach: a build side that produced zero or two
    /// batches, an `emit` returning other than N, a step after finishing.
    Protocol(String),
    /// A call failed. The session is gone with it, so the query is over.
    CallFailed(String),
    /// The backend has no executor for this node, or the set it returned drives a
    /// different category than the node is.
    Backend(PlanError),
}

/// What an executor was asked to do. An enum rather than a label: this is written once per
/// call, and a per-call format is a cost the trace does not need to impose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallKind {
    NextBatch,
    SourceExhausted,
    Exec,
    Unload,
    /// An unload of part of a batch — the interval straddles one of its ends.
    UnloadRange,
    /// A batch outside the interval, released where it stood. No call was made, which is
    /// the whole saving and the thing a test on the rows returned cannot see.
    ReleaseUnwanted,
    Accumulate,
    MarkDone,
    SetBuild,
    Probe,
    Finish,
    EndOfInput,
    Emit,
    EmitDone,
    /// One lane's batch delivered to a cross-lane accumulator.
    LaneEvent,
    /// One lane's end delivered to a cross-lane accumulator.
    LaneDone,
    Forward,
    ForwardDone,
    /// A held buffer took a batch into its store and emitted nothing. What it emits once the
    /// hold lifts is a `Forward`, and its end a `ForwardDone`.
    Keep,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TraceEvent {
    pub(crate) step: u32,
    pub(crate) node: u32,
    pub(crate) lane: u32,
    pub(crate) call: CallKind,
    pub(crate) outputs: u32,
}

/// A call whose modelled scratch came in under what it measured. Expected — a join's model
/// rests on a cardinality estimate — so it is recorded with its magnitude rather than
/// asserted away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Underestimate {
    pub(crate) node: u32,
    pub(crate) lane: u32,
    pub(crate) modelled: usize,
    pub(crate) measured: usize,
}

/// One batch a node emitted. The driver reads both figures already — the rows for a limit
/// interval, the bytes for the accountant — and kept only totals until the corpus goldens
/// needed the sizes themselves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct EmittedBatch {
    pub(crate) rows: u64,
    pub(crate) bytes: usize,
}

// Written for the goldens and the driver tests; the CLI reads `batches`, the harness and the
// renderer some of the rest, and eight fields only a test module, so the lint is read there.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub struct RunReport {
    /// The answer. Never empty: a query whose sink received no batch answers one of zero rows
    /// under the sink's input schema. A [`FusedRun`]'s report leaves it empty, its `answers`
    /// carrying one per root. That batch is the driver's, so it appears in neither
    /// `emitted` nor the accounting totals, and `batches.len()` no longer relates to the
    /// unload's calls.
    pub batches: Vec<CpuBatch>,
    pub(crate) peak_bytes: usize,
    /// Zero at the end of any correct run: a batch was held and never released otherwise.
    pub(crate) in_flight_bytes: usize,
    pub(crate) steps: usize,
    /// Batches held and batches released. Equal at the end of every run, on both the
    /// drained path and the early-exit one.
    pub(crate) holds: usize,
    pub(crate) releases: usize,
    pub(crate) trace: Vec<TraceEvent>,
    pub(crate) underestimates: Vec<Underestimate>,
    /// How many calls reported a measured transient rather than `None`. What makes an
    /// empty `underestimates` mean the model held: a backend measuring nothing produces
    /// the same empty list, and the two are indistinguishable without this.
    pub(crate) measured_calls: usize,
    /// Per node, rows released without an unload call — the saving a limit buys, made
    /// visible, since the rows returned look the same either way.
    pub(crate) rows_skipped: Vec<u64>,
    /// Per node, the most batches its queues held at once.
    pub(crate) peak_queued: Vec<usize>,
    /// Per node, its output lane count — what `peak_queued` is bounded by.
    pub(crate) lanes_of: Vec<usize>,
    /// Per node, per output lane, the batches it emitted in order.
    pub(crate) emitted: Vec<Vec<Vec<EmittedBatch>>>,
    /// Per node, per driving lane, the ABI calls each of that lane's backend calls made,
    /// in order: one entry per call that reached an executor and none for a step the
    /// driver answered itself. A backend that reports nothing leaves every entry
    /// unmeasured rather than empty — the distinction `AbiCalls` carries.
    pub(crate) abi_calls: Vec<Vec<Vec<AbiCalls>>>,
    /// Per node, per output lane, rows it emitted that a reader never took, summed over its
    /// readers — the queues an early exit left standing, and every row a retired reader of a
    /// shared source never took. Zero everywhere on a run that drained, and what closes
    /// `Σ consumed over readers + abandoned == readers × emitted` into an equality on every
    /// run; on a tree, one reader, the child's emitted. A hold buffer's store is not in it:
    /// the buffer consumed each batch as it took it.
    pub(crate) abandoned: Vec<Vec<u64>>,
    /// Per node, per child, per that child's lane, the rows this node consumed from it.
    /// Indexed by the child's lane rather than the consumer's, so it lines up with that
    /// child's own [`emitted`](RunReport::emitted) where the two differ — an emitter
    /// redistributes, so nothing else would sum.
    pub(crate) consumed: Vec<Vec<Vec<u64>>>,
    /// The nodes whose row interval was satisfied, and each source every reader of which
    /// was, in index order — empty on a run that drained. What the golden's `early_exit=`
    /// marker names, and the reason a lane can be short of what its plan called for: not a
    /// bool, because a reader of a smaller number needs to know which limit produced it.
    pub(crate) satisfied: Vec<usize>,
    /// Per node, the mapping a load read where it differs from its planned
    /// `partition_groups`: an [`ObserverDecision::Prune`] replaced it. `None` everywhere else.
    pub(crate) executed_groups: Vec<Option<RowGroupMapping>>,
    /// Per [`BuildDone`] delivered, in order, the ABI calls its observer made: apart from the
    /// plan's nodes, so the device time an observer spends is reported apart.
    pub(crate) observer_calls: Vec<ObserverCalls>,
    pub(crate) observed: ObserverCounts,
}

/// One measured region, as C++ reports it: which call it belonged to and what that call
/// cost on the host and on the device. Its key is `(seq, call_index)`, which is what an
/// [`AbiCall`] carries — the two records are halves of one row and meet there.
///
/// Here rather than in `gpu_backend` for the reason [`AbiCalls`] lives in `executor`: this
/// is what a measurement is, and the backend fills one in. Not the ABI struct, so a
/// `rust-only` build with no backend still has a driver that compiles.
///
/// One call can answer with several, one per output partition, and a call's cost is their
/// sum.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Region {
    pub(crate) seq: Seq,
    pub(crate) partition: usize,
    pub(crate) call_index: u64,
    pub(crate) host_us: u64,
    pub(crate) device_us: u64,
}

/// What one call cost and produced: the device's half summed over the call's regions, the
/// price of its output taken from the [`AbiCall`] beside them.
///
/// Summed rather than picked because a call answering with several output partitions
/// spreads itself across them, so any single region is a fraction of the call.
///
/// Named for the measurement rather than for the time because it carries both: the output
/// of a call in the middle of a node's chain exists on this side nowhere else.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Measured {
    /// Steady clock across the whole call, this call's regions added.
    pub(crate) host_us: u64,
    /// Between each region's two CUDA events, which every region has: a pair that failed
    /// to record is a collection error, and a call with no region is refused by the join.
    pub(crate) device_us: u64,
    /// Rows this answered with, as the caller priced them. The only place a middle call's
    /// output exists: a node driving several hands its caller the last one's and drops
    /// the rest.
    pub(crate) out_rows: u64,
    pub(crate) out_bytes: u64,
    /// Regions that answered. One on a [`Region`], where it is what makes the count fall
    /// out of the sum; zero on a call means the device recorded none, which is not the
    /// same as a call that cost nothing.
    pub(crate) regions: usize,
}

impl std::ops::AddAssign for Measured {
    /// Field for field, because every field of this is additive over calls — including
    /// `regions` itself. The one operation the summations in `driver::measurements` need,
    /// so that a field added above is summed everywhere without visiting them.
    fn add_assign(&mut self, other: Self) {
        self.host_us += other.host_us;
        self.device_us += other.device_us;
        self.out_rows += other.out_rows;
        self.out_bytes += other.out_bytes;
        self.regions += other.regions;
    }
}

/// Every call of a run, measured — at both granularities a reader needs.
///
/// The device answers per `(seq, call_index)`, so **the split between the seqs of one
/// driver call is measured**: a per-entry total alone would attribute the whole to each
/// seq. The two consumers want different units, and both are honest:
///
/// | | unit | why |
/// |---|---|---|
/// | `.benchmark.txt` | a driver call | its axis is lanes × batches, and a batch is a driver call |
/// | `records.tsv` | one cuDF call | its row is one call, and the device measured each |
#[cfg_attr(feature = "rust-only", allow(dead_code))]
#[derive(Debug)]
pub(crate) struct Measurements {
    /// Node → driving lane → the calls that lane made, each the sum over the seqs it
    /// addressed. `None` for a call the run did not measure, so an unmeasured backend
    /// reads as absent rather than as free.
    per_entry: Vec<Vec<Vec<Option<Measured>>>>,
    per_call: HashMap<(Seq, u64), Measured>,
    /// The calls observers made, summed: apart from every node's, since a region carries no
    /// symbol and an observer's call is on its batch's producer. `None` where no observer
    /// made a call.
    #[cfg_attr(not(test), allow(dead_code))]
    observer: Option<Measured>,
}

#[cfg_attr(feature = "rust-only", allow(dead_code))]
impl Measurements {
    /// Lanes of a node, each with one entry per call it made. For walking the shape without
    /// knowing its lengths.
    pub(crate) fn lanes(&self, node: usize) -> &[Vec<Option<Measured>>] {
        &self.per_entry[node]
    }

    pub(crate) fn nodes(&self) -> usize {
        self.per_entry.len()
    }

    /// What one cuDF call cost, as the device reported it — the unit a record row is in.
    pub(crate) fn call(&self, seq: Seq, call_index: u64) -> Option<Measured> {
        self.per_call.get(&(seq, call_index)).copied()
    }

    /// What the run's observers' calls cost, summed; `None` where no observer made a call.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn observer(&self) -> Option<Measured> {
        self.observer
    }
}

/// Cost every journalled call from the regions the device answered with, refusing a
/// mismatch in either direction — see `driver::measurements`.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn join_regions(report: &RunReport, regions: &[Region]) -> Result<Measurements, String> {
    driver::join_regions(report, regions)
}

/// One node's whole cost, summed over every lane and every call it made; `None` where
/// the node was not measured at all.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn node_measured(times: &Measurements, node: usize) -> Option<Measured> {
    driver::node_measured(times, node)
}

/// Each node as a record names it — its type and its post-order position — in the
/// driver's own pre-order, the order [`RunReport`] is indexed by.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn nodes_as_recorded(
    root: &dyn GpuNode,
) -> Result<Vec<(&'static str, usize)>, PlanError> {
    driver::nodes_as_recorded(root)
}

/// [`nodes_as_recorded`] over several roots, in the pre-order [`run_roots`]'s report is
/// indexed by, a node they share once.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn nodes_as_recorded_of_roots(
    roots: &[&dyn GpuNode],
) -> Result<Vec<(&'static str, usize)>, PlanError> {
    driver::nodes_as_recorded_of_roots(roots)
}

/// Which device allocator a measurement was taken under — the outcome of
/// [`install_rmm_pool`], not the request.
///
/// cuDF routes every intermediate through rmm's current device resource, and the
/// difference between a pool and rmm's default (a `cudaMalloc`/`cudaFree` per
/// allocation) is far larger than run-to-run noise — worst on exactly the nodes with
/// the largest outputs. So `Unavailable` does not describe a slower run to be recorded
/// and compared; it describes a run whose times mean nothing, and the benchmark harness
/// refuses it.
#[cfg(not(feature = "rust-only"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RmmPool {
    /// A pooled resource is installed. Sizes are what it was actually built with.
    Pool {
        integrated: bool,
        free_bytes: u64,
        initial_bytes: u64,
        maximum_bytes: u64,
    },
    /// The pool could not be built — typically a neighbour holding the device when the
    /// reservation was computed — so rmm's default resource is in place and nobody
    /// chose that.
    Unavailable,
}

#[cfg(not(feature = "rust-only"))]
impl std::fmt::Display for RmmPool {
    /// The `allocator=` line of a benchmark record. One line, no spaces around `=`,
    /// sizes in GiB because that is the unit the sizing rule is written in.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        const GIB: f64 = 1073741824.0;
        match *self {
            RmmPool::Pool {
                integrated,
                free_bytes,
                initial_bytes,
                maximum_bytes,
            } => write!(
                f,
                "rmm-pool initial={:.1}GiB max={:.1}GiB of {:.1}GiB free on {} device",
                initial_bytes as f64 / GIB,
                maximum_bytes as f64 / GIB,
                free_bytes as f64 / GIB,
                if integrated {
                    "an integrated"
                } else {
                    "a discrete"
                },
            ),
            RmmPool::Unavailable => {
                write!(
                    f,
                    "rmm-default (pool unavailable), cudaMalloc per allocation"
                )
            }
        }
    }
}

/// How per-node GPU regions are measured. `Off` by default, because measuring is not
/// free.
#[cfg(not(feature = "rust-only"))]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum NodeTiming {
    /// No measurement: no region is opened, so a collection answers with none.
    #[default]
    Off,
    /// CUDA events around the device work, host clock around the host work, no sync
    /// inside the region. Device numbers arrive via `collect_regions` after the
    /// root materialize, into [`Region::device_us`].
    Events,
}

/// Closes the range [`nvtx_range`] opened.
#[cfg(not(feature = "rust-only"))]
pub(crate) struct NvtxRange(());

#[cfg(not(feature = "rust-only"))]
impl Drop for NvtxRange {
    fn drop(&mut self) {
        instrument::nvtx_pop()
    }
}

/// The current device, as a benchmark's provenance names it: the runtime's name for the card
/// and its own version, `1000 * major + 10 * minor`.
#[cfg(not(feature = "rust-only"))]
pub(crate) struct DeviceInfo {
    pub(crate) name: String,
    pub(crate) runtime: u32,
}

/// The current device, or `None` when the CUDA runtime has none to describe.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn device_info() -> Option<DeviceInfo> {
    instrument::device_info()
}

/// Install the pooled device allocator of `bytes` and report what happened. The budget is
/// the caller's, as `kPoolBytes` is for the gtest binaries; a host that cannot meet it keeps
/// rmm's default resource rather than a smaller pool. Idempotent; the guard lives in C++ so
/// the process has one pool whichever side asks first.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn install_rmm_pool(bytes: u64) -> RmmPool {
    instrument::install_rmm_pool(bytes)
}

/// The session's `peacock.*` options, registered by `build_session_state`.
/// `pinned_host_cache_bytes`: unset is the engine's default, `0` turns the cache off. The
/// cache is the process's, so whichever session applied its option last sizes it for all.
#[derive(Debug, Clone, Default)]
pub(crate) struct PeacockOptions {
    pub(crate) pinned_host_cache_bytes: Option<u64>,
}

// The cache's Rust side has one caller, the benchmark harness behind `test-support`, and a
// rust-only build compiles only its pure half (`benchmark_prefill`), where the FFI wrappers
// build nothing. Each attribute below leaves with a production caller.

/// The process's pinned host file cache as the C++ side counts it. `Display` is one token
/// run, the benchmark trailer's `pinned_cache=` value.
#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PinnedCache {
    pub(crate) state: PinnedCacheState,
    pub(crate) source: PinnedCacheSource,
    pub(crate) capacity_bytes: u64,
    /// Every pinned buffer still allocated, a stale copy a reader holds included.
    pub(crate) resident_bytes: u64,
    pub(crate) files: u64,
    pub(crate) fills: u64,
    pub(crate) fill_bytes: u64,
    /// Host IO into pinned memory, the allocation included: apart from the device's load.
    pub(crate) fill_us: u64,
    /// Scans that read their path because the file did not fit or could not be pinned.
    pub(crate) fallbacks: u64,
    pub(crate) evictions: u64,
    pub(crate) reloads: u64,
}

#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PinnedCacheState {
    On,
    /// `pinned_host_cache_bytes` is 0.
    #[default]
    Off,
    /// The device reads pageable memory itself (`pageableMemoryAccess`): pinning gains nothing.
    Integrated,
    /// No CUDA device, or the query for one failed.
    NoDevice,
}

/// Where the capacity came from. The environment's `PEACOCK_PINNED_HOST_CACHE_BYTES` wins
/// over a session, and a session over the default.
#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PinnedCacheSource {
    #[default]
    Default,
    Session,
    Env,
}

/// What one prefill read from disk (`files`, `bytes`, `us`; zero for a file already resident
/// and unchanged), and the total it checked against the cache's limit.
#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PrefillStats {
    pub(crate) files: u64,
    pub(crate) bytes: u64,
    pub(crate) us: u64,
    pub(crate) needed: u64,
    pub(crate) limit: u64,
}

/// Why a prefill did not make every file resident. `Display` is what the benchmark's refusal
/// says after `prefill: `.
#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PrefillError {
    /// The files together exceed the limit; refused before anything was pinned.
    DoesNotFit { needed: u64, limit: u64 },
    /// This file could not be read or pinned; the files before it may be resident.
    Io { path: PathBuf, error: String },
    /// The cache is off, integrated or without a device.
    Off,
}

/// Every file the trees' loads read, once each: what a prefill makes resident so that the
/// trees read pinned bytes only. A load of no column is skipped, since the device answers it
/// from the footer before any read.
#[cfg_attr(
    any(not(feature = "test-support"), feature = "rust-only"),
    allow(dead_code)
)]
pub(crate) fn plan_files(roots: &[&dyn GpuNode]) -> BTreeSet<PathBuf> {
    pinned_cache::plan_files(roots)
}

/// Size the process's pinned host cache from this session's option, and report the cache.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) fn apply_pinned_host_cache(
    config: &datafusion::execution::context::SessionConfig,
) -> PinnedCache {
    instrument::apply_pinned_host_cache(config)
}

#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) fn pinned_host_cache() -> PinnedCache {
    instrument::pinned_host_cache()
}

/// Make every file resident in the process's cache, whole, from disk. `executor` only carries
/// the C side's error text; the cache is not the executor's.
#[cfg(not(feature = "rust-only"))]
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
pub(crate) fn prefill_on(
    executor: *mut PeacockExecutor,
    files: &[PathBuf],
) -> Result<PrefillStats, PrefillError> {
    instrument::prefill_on(executor, files)
}

/// Select the per-node timing mode (process-global, `Off` by default).
#[cfg(not(feature = "rust-only"))]
pub(crate) fn set_node_timing(mode: NodeTiming) {
    instrument::set_node_timing(mode)
}

/// Whether the run is measured — what arms the per-call journal.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn node_timing_on() -> bool {
    instrument::node_timing_on()
}

/// Emit NVTX ranges around plan nodes and their output partitions (process-global, off
/// by default).
#[cfg(not(feature = "rust-only"))]
pub(crate) fn set_nvtx_ranges(on: bool) {
    instrument::set_nvtx_ranges(on)
}

/// A named NVTX range around whatever the caller is about to do, closed on drop.
#[cfg(not(feature = "rust-only"))]
#[must_use = "the range closes when this is dropped, so dropping it at once ranges nothing"]
pub(crate) fn nvtx_range(name: &str) -> NvtxRange {
    instrument::nvtx_range(name)
}

/// Drain what the session recorded, after the root export and before the plan ends — the
/// events die with the plan, and the device times do not exist until then.
#[cfg(not(feature = "rust-only"))]
pub(crate) fn collect_regions(executor: *mut PeacockExecutor) -> Result<Vec<Region>, BackendError> {
    gpu_backend::collect_regions(executor)
}

/// A join, as the schedule sees one: the region its build holds, and how many lanes have
/// yet to leave their build phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JoinShape {
    pub(crate) node: usize,
    /// The nodes all of whose paths to a root pass through the probe edge, ascending.
    pub(crate) probe: Vec<usize>,
    pub(crate) lanes: usize,
}

/// The plan as plain numbers. Node indices are `PlanDag`'s first-visit pre-order, which is
/// "order", the leftmost tie-break. A height is the longest path to a root, so every reader
/// is strictly lower than what it reads. `regions[n]` is what a hold on `n` covers: on a
/// tree, its subtree. `buffers[n]` marks a `GpuHoldBuffer`, which a join's hold never takes
/// out of the schedule: held, it still takes what it is offered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlanShape {
    pub(crate) heights: Vec<u32>,
    pub(crate) lanes: Vec<usize>,
    pub(crate) regions: Vec<Vec<usize>>,
    pub(crate) readers: Vec<Vec<Reader>>,
    pub(crate) joins: Vec<JoinShape>,
    pub(crate) roots: Vec<usize>,
    /// Per root, in root order, what the concurrency cap holds while that root waits: its
    /// region, stopping at buffers, since the cap lifts. A shared source is in none.
    pub(crate) cap_regions: Vec<Vec<usize>>,
    pub(crate) buffers: Vec<bool>,
}

impl PlanShape {
    pub(crate) fn node_count(&self) -> usize {
        self.heights.len()
    }
}

pub(crate) struct IndexedNode<'a> {
    pub(crate) node: &'a dyn GpuNode,
    pub(crate) category: ExecutorCategory,
    pub(crate) children: Vec<usize>,
    /// One per edge into this node, in first-seen order; empty only at a root.
    pub(crate) readers: Vec<Reader>,
    /// Per child slot, this edge's ordinal among that child's `readers`: the cursor it reads
    /// the child's queue by.
    pub(crate) child_readers: Vec<usize>,
    pub(crate) lanes: usize,
    /// This node's position in a children-first walk, which is what `RecipePlan` indexes
    /// by and what a backend hands to `executors_for`. Pre-order is what the schedule
    /// needs and post-order is what the recipes are addressed by; the two are computed
    /// here together so nothing has to reconcile them later.
    pub(crate) post_order: usize,
    /// The child's lane count, which is how many `Done` events a partition accumulator
    /// owes. Zero for every other category.
    pub(crate) input_lanes: usize,
    pub(crate) interval: Option<RowInterval>,
    /// How many independently-ready units the schedule tracks for this node. Output lanes
    /// for most, but a cross-lane accumulator becomes ready one input lane at a time and
    /// an emitter reads a single one.
    pub(crate) ready_lanes: usize,
    /// Where this node's accounting slots start: one per lane when it is lane-scoped,
    /// one for the node otherwise.
    pub(crate) slot_base: usize,
}

pub(crate) struct PlanIndex<'a> {
    pub(crate) nodes: Vec<IndexedNode<'a>>,
    pub(crate) shape: PlanShape,
    pub(crate) slots: usize,
}

impl<'a> PlanIndex<'a> {
    // Its callers are the device harness and tests, which a rust-only build has neither of.
    #[cfg_attr(feature = "rust-only", allow(dead_code))]
    pub(crate) fn build(root: &'a dyn GpuNode) -> Result<Self, PlanError> {
        Self::build_roots(&[root])
    }

    /// Several roots indexed as one plan, numbered in `PlanDag`'s pre-order across them.
    pub(crate) fn build_roots(roots: &[&'a dyn GpuNode]) -> Result<Self, PlanError> {
        driver::build_index(roots)
    }

    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn slot(&self, node: usize, lane: usize) -> usize {
        driver::slot_of(self, node, lane)
    }
}

pub(crate) const ROOT: usize = 0;

/// Run `root` to completion on `B`. `budget` of `None` accounts without ever tripping.
pub fn run<B: Backend>(
    root: &dyn GpuNode,
    ctx: &B::Context,
    budget: Option<usize>,
) -> Result<RunReport, RunError> {
    driver::run::<B>(root, ctx, budget)
}

/// What a caller may watch every batch a node emits as its own with: the node's index in
/// the plan, the lane, and the batch — `Err(why)` fails the run there, as a call failure
/// does. Production passes `None`; the corpus installs `test_support`'s decision-log hook,
/// with the schema validator inside it where the case validates.
pub(crate) type OutputHook<'a, B> =
    Box<dyn FnMut(usize, usize, &<B as Backend>::Batch) -> Result<(), String> + 'a>;

/// One lane of a join's build at its [`BuildDone`]: the batch in its build slot, or none where
/// the build side ended without one, and that batch's rows.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct BuildLane<'r, B: Backend> {
    pub(crate) batch: Option<&'r B::Batch>,
    pub(crate) rows: u64,
}

/// What a run has started at a [`BuildDone`], read off the driver's record of calls. A run may
/// stop there and hand `builds` to a new plan only where `elsewhere` is false, else the new
/// plan runs a started node again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StopPoint {
    /// The joins whose `BuildDone` has fired and that have called nothing but `SetBuild`, this
    /// join among them, ascending.
    pub(crate) builds: Vec<usize>,
    /// Those joins and the subtrees under their build edges, ascending.
    pub(crate) covered: Vec<usize>,
    /// Whether a node outside `covered` has made a call.
    pub(crate) elsewhere: bool,
}

/// A join's whole build, at the step its gate opens and before any lane's `SetBuild`. Nodes are
/// the driver's pre-order indices, as [`RunReport`] names them. No load of the probe region
/// has started.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct BuildDone<'r, B: Backend> {
    pub(crate) join: usize,
    /// One per lane, borrowed from the build slots.
    pub(crate) lanes: Vec<BuildLane<'r, B>>,
    /// Every load of the join's probe region, ascending.
    pub(crate) loads: Vec<(usize, &'r GpuLoadParquet)>,
    pub(crate) stop_point: StopPoint,
}

/// What a [`RunObserver`] asks of the driver at a [`BuildDone`]. An enum, so a later decision
/// can stop the run.
// The event's readers and the decisions' makers are test observers until the engine has one.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ObserverDecision {
    /// `load` reads only `row_groups` of its planned mapping, cut into batches by
    /// `plan::batch_shape`. Refused where a pruned load could change the answer.
    Prune { load: usize, row_groups: Vec<u32> },
}

/// A [`RunObserver`]'s answer: its decisions, and the ABI calls it made reading the batches.
/// The driver numbers those calls with every other call and reports them apart from the plan's
/// nodes, in [`RunReport::observer_calls`].
#[derive(Debug, Default)]
pub(crate) struct ObserverAnswer {
    pub(crate) decisions: Vec<ObserverDecision>,
    /// One entry per lane, as [`BuildDone::lanes`], or none where the observer made no call.
    pub(crate) calls: Vec<AbiCalls>,
}

/// The ABI calls an observer made at one [`BuildDone`]: the event's join, and per lane of it
/// the calls made on that lane's batch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ObserverCalls {
    pub(crate) join: usize,
    pub(crate) lanes: Vec<AbiCalls>,
}

/// Sees each join's [`BuildDone`] in the run it watches, with the run's context. An `Err`
/// fails the run and names the join.
pub(crate) trait RunObserver<B: Backend> {
    fn build_done(
        &mut self,
        event: &BuildDone<'_, B>,
        ctx: &B::Context,
    ) -> Result<ObserverAnswer, String>;
}

/// What the observers of a run did. All zero in a run with no observer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ObserverCounts {
    pub(crate) build_dones: usize,
    pub(crate) prunes: usize,
    /// Over every load: the planned mapping's row groups less the executed mapping's.
    pub(crate) row_groups_dropped: usize,
}

/// What a run over several roots answers.
// Its producer is `run_roots`, whose callers are tests until the fuser runs a fused plan.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug)]
pub(crate) struct FusedRun {
    /// One answer per root, in the order the roots were given; each holds the rows that root
    /// alone answers. The same rows; the same order where the root reads one source per
    /// stream. Where it merges streams, a shared source is scheduled by its place in the
    /// whole DAG, so the batches may come in another order.
    pub(crate) answers: Vec<Vec<CpuBatch>>,
    /// The run's figures over the whole DAG, indexed by `PlanIndex::build_roots`'s
    /// pre-order. `batches` is empty here: `answers` carries them.
    pub(crate) report: RunReport,
}

/// Run several roots as one plan, each shared source loaded once. `validate_dag` decides
/// first that the plan cannot deadlock, and its refusal comes back as `RunError::Backend`.
/// `cap` is how many roots may run at once, admitted in root order as earlier ones finish.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_roots<B: Backend>(
    roots: &[&dyn GpuNode],
    ctx: &B::Context,
    budget: Option<usize>,
    cap: Option<NonZeroUsize>,
) -> Result<FusedRun, RunError> {
    run_roots_with_hook::<B>(roots, ctx, budget, cap, None)
}

/// [`run_roots`] with an [`OutputHook`].
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_roots_with_hook<B: Backend>(
    roots: &[&dyn GpuNode],
    ctx: &B::Context,
    budget: Option<usize>,
    cap: Option<NonZeroUsize>,
    hook: Option<OutputHook<'_, B>>,
) -> Result<FusedRun, RunError> {
    driver::run_roots_with_hook::<B>(roots, ctx, budget, cap, hook)
}

/// [`run`] with an [`OutputHook`]. `pub(crate)`: no caller outside the crate exists, and
/// its callers inside it are test code — the device corpus, the end-to-end tier and the
/// driver's mock tests — so a release build has none and the lint is read where they are.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_with_hook<B: Backend>(
    root: &dyn GpuNode,
    ctx: &B::Context,
    budget: Option<usize>,
    hook: Option<OutputHook<'_, B>>,
) -> Result<RunReport, RunError> {
    run_observed::<B>(root, ctx, budget, hook, None)
}

/// [`run`] with an optional [`OutputHook`] and an optional [`RunObserver`]. With no observer,
/// no [`BuildDone`] is built. Production and every corpus case pass none.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn run_observed<'a, B: Backend>(
    root: &'a dyn GpuNode,
    ctx: &'a B::Context,
    budget: Option<usize>,
    hook: Option<OutputHook<'a, B>>,
    observer: Option<&'a mut dyn RunObserver<B>>,
) -> Result<RunReport, RunError> {
    driver::run_observed::<B>(root, ctx, budget, hook, observer)
}
