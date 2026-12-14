//! A third `Backend` instantiation, alongside the CPU and GPU ones: scripted counts,
//! sizes, skew patterns and accumulator behaviour, and no operator that computes anything.
//!
//! What the driver tests assert is calls — pull counts, queue bounds, release — so an
//! operator here only has to produce the right number of batches of the right size at the
//! right moment. Sources are scripted per table name and per lane; every other category
//! takes one rule for the whole plan, which is what keeps a test's setup readable.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use datafusion::arrow::array::{Int64Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};

use crate::executor::Batch;
use crate::executor::CpuBatch;
use crate::executor::forwarder_for;
use crate::executor::{AbiCall, AbiTarget};
use crate::executor::{
    AbiCalls, BackendError, BatchAccumulatorExecutor, CallResult, CallStats, ExecExecutor,
    Executor, JoinExecutor, LaneEvent, PartitionAccumulatorExecutor, PartitionEmitterExecutor,
    ProbingJoin, RowRange, SourceExecutor, SourceStep, UnloadExecutor,
};
use crate::executor::{Backend, NodeExecutors};
use crate::plan::GpuNode;
use crate::plan::PlanError;
use crate::plan::{ExecutorCategory, NodeRef, as_node_ref, category_of};
use crate::wire::{FbKind, Seq};

/// Rows and bytes, which is all any assertion here reads off a batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Spec {
    pub rows: usize,
    pub bytes: usize,
}

pub(crate) fn spec(rows: usize, bytes: usize) -> Spec {
    Spec { rows, bytes }
}

#[derive(Debug)]
pub(crate) struct MockBatch {
    pub rows: usize,
    pub bytes: usize,
}

impl Batch for MockBatch {
    fn num_rows(&self) -> usize {
        self.rows
    }
    fn byte_size(&self) -> usize {
        self.bytes
    }
    fn share(&self) -> Result<Self, BackendError> {
        Ok(Self {
            rows: self.rows,
            bytes: self.bytes,
        })
    }
}

/// What each category does. One rule per category for the whole plan: a test that needs
/// two different emitters is a test about two plans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecRule {
    /// One batch out per batch in, unchanged.
    Identity,
    /// One batch out per batch in, holding no rows — a filter that passed nothing.
    Empty,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AccRule {
    /// Holds every batch and emits one at done, its residency growing as it holds — and
    /// nothing at done where nothing arrived, which is what the backends' coalesce does.
    CoalesceAll,
    /// Emits each batch as it arrives and holds nothing — what a mid-plan limit does.
    Streaming,
    /// Emits each batch cut to at most this many rows and holds nothing — a limit letting
    /// through less than it was handed.
    Trimming(usize),
    /// Emits this many batches at done, holding nothing. Zero and two are what a join's
    /// build side must never do.
    EmitAtDone(usize),
    /// An aggregate's init. A batch with rows answers its groups — one row where `keyless` —
    /// and a zero-row batch is released uncalled; at done, where nothing went out, one call
    /// answers the identity row a keyless init owes and nothing for a grouped one. Its calls
    /// are recorded, armed, so a lane case tells a skipped batch from an unmeasured run.
    Init { keyless: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EmitRule {
    /// Rows spread evenly over the lanes.
    RoundRobin,
    /// One output short of the lane count. N is a plan value, so the driver checks it.
    WrongCount,
    /// Every row into one lane, the rest emitted empty — hash skew at its worst.
    ToLane(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinRule {
    /// What a lane with an empty build side owes, which a mock join has no type to derive: the
    /// six types every row of which is built from a build row owe nothing, and the three
    /// that preserve unmatched probe rows owe their probe side (#212).
    pub owes_nothing_when_empty: bool,
    /// Rows the finish pass emits. Zero is a join that needs no finish.
    pub finish_rows: usize,
    /// Bytes the build side keeps resident until the join is done.
    pub build_residency: usize,
}

/// Which call the backend fails at. One per script: a query stops at the first failure, so
/// a second one is unreachable by construction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailAt {
    SourceStep,
    Exec,
    Emit,
    Probe,
    Finish,
    MarkDone,
}

#[derive(Debug, Clone)]
pub(crate) struct Script {
    /// Per table, per lane, the batches that lane's loader emits.
    pub sources: Vec<(String, Vec<Vec<Spec>>)>,
    pub exec: ExecRule,
    pub accumulate: AccRule,
    /// What a `GpuLimit`'s executor does with each batch. Apart from `accumulate`, because a
    /// limit streams whatever the other accumulators do, and the rows it lets through are
    /// what the driver judges it by.
    pub limit: AccRule,
    pub emit: EmitRule,
    pub join: JoinRule,
    /// What every call reports as measured scratch. `None` is an uninstrumented run.
    pub measured_scratch: Option<usize>,
    /// What every executor models per input byte, before its own state.
    pub scratch_per_byte: usize,
    /// Whether an accumulator prices the output it is about to build. A knob rather than
    /// the default: a mock that always prices honestly cannot express a model that stays
    /// silent, and a silent model is what lets a peak cross a budget uncaught.
    pub accumulator_prices_emission: bool,
    /// Where the backend fails, if it does.
    pub fails_at: Option<FailAt>,
    /// How many executor sets have been built. A lane builds on its first step, not
    /// before, and an eager build is invisible without a count.
    pub built: Arc<AtomicUsize>,
    /// Every build, as the node's address and the post-order it was handed. The count
    /// above says a set was built; this says which node the driver thought it was
    /// building for, which is the only place that number is observable at all. An address
    /// rather than a name, because a plan holds several nodes of a kind and a name would
    /// pair a build with the wrong one of them.
    pub built_at: Arc<Mutex<Vec<(usize, usize)>>>,
    /// Every load's build, as its table, its lane and the mapping the driver handed it.
    pub mappings_given: Arc<Mutex<Vec<(String, usize, Vec<Vec<u32>>)>>>,
    /// Per table, the rows of one row group, for a source that emits one batch per batch of
    /// the mapping it is handed rather than the batches `sources` lists.
    pub rows_per_group: Vec<(String, usize)>,
    /// Build an exec executor for every node, whatever its category — a backend wired to
    /// the wrong trait, which the driver has to catch where the set was built.
    pub miswired: bool,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            sources: Vec::new(),
            exec: ExecRule::Identity,
            accumulate: AccRule::CoalesceAll,
            limit: AccRule::Streaming,
            emit: EmitRule::RoundRobin,
            join: JoinRule {
                owes_nothing_when_empty: true,
                finish_rows: 0,
                build_residency: 0,
            },
            measured_scratch: None,
            scratch_per_byte: 0,
            accumulator_prices_emission: false,
            fails_at: None,
            miswired: false,
            built: Arc::new(AtomicUsize::new(0)),
            built_at: Arc::new(Mutex::new(Vec::new())),
            mappings_given: Arc::new(Mutex::new(Vec::new())),
            rows_per_group: Vec::new(),
        }
    }
}

impl Script {
    pub(crate) fn source(mut self, table: &str, lanes: Vec<Vec<Spec>>) -> Self {
        self.sources.push((table.to_string(), lanes));
        self
    }

    /// `table`'s source emits one batch per batch of its mapping, of `rows` per row group.
    pub(crate) fn mapped(mut self, table: &str, rows: usize) -> Self {
        self.rows_per_group.push((table.to_string(), rows));
        self
    }

    pub(crate) fn with_exec(mut self, exec: ExecRule) -> Self {
        self.exec = exec;
        self
    }

    /// The rule for accumulators that are not limits. A `GpuLimit` follows `with_limit`
    /// instead.
    pub(crate) fn with_accumulator(mut self, accumulate: AccRule) -> Self {
        self.accumulate = accumulate;
        self
    }

    pub(crate) fn with_limit(mut self, limit: AccRule) -> Self {
        self.limit = limit;
        self
    }

    pub(crate) fn with_emit(mut self, emit: EmitRule) -> Self {
        self.emit = emit;
        self
    }

    pub(crate) fn with_join(mut self, join: JoinRule) -> Self {
        self.join = join;
        self
    }

    /// The accumulator includes what it holds in its pre-call model, which is what the
    /// spec permits by letting `scratch_bytes` consult `&self`.
    pub(crate) fn pricing_the_emission(mut self) -> Self {
        self.accumulator_prices_emission = true;
        self
    }

    pub(crate) fn failing_at(mut self, at: FailAt) -> Self {
        self.fails_at = Some(at);
        self
    }

    pub(crate) fn miswired(mut self) -> Self {
        self.miswired = true;
        self
    }

    pub(crate) fn measuring(mut self, scratch: usize) -> Self {
        self.measured_scratch = Some(scratch);
        self
    }

    pub(crate) fn modelling(mut self, per_byte: usize) -> Self {
        self.scratch_per_byte = per_byte;
        self
    }

    fn batches_of(&self, table: &str, lane: usize, groups: &[Vec<u32>]) -> Vec<Spec> {
        match self.rows_per_group.iter().find(|(name, _)| name == table) {
            Some((_, rows)) => groups
                .iter()
                .map(|batch| spec(batch.len() * rows, batch.len() * rows * 8))
                .collect(),
            None => self.batches_for(table, lane),
        }
    }

    fn batches_for(&self, table: &str, lane: usize) -> Vec<Spec> {
        self.sources
            .iter()
            .find(|(name, _)| name == table)
            .and_then(|(_, lanes)| lanes.get(lane).cloned())
            .unwrap_or_default()
    }

    /// The failure a real backend reports: a message, and nothing to resume from.
    fn check(&self, at: FailAt) -> Result<(), BackendError> {
        match self.fails_at {
            Some(scripted) if scripted == at => Err(BackendError::new(format!(
                "the device gave up during {at:?}"
            ))),
            _ => Ok(()),
        }
    }

    fn stats(&self) -> CallStats {
        CallStats {
            scratch_bytes: self.measured_scratch,
            // A mock addresses no seq: what it drives is a script, not a recipe.
            calls: AbiCalls::default(),
        }
    }
}

pub(crate) struct Mock;

pub(crate) struct MockSource {
    remaining: Vec<Spec>,
    script: Script,
}

pub(crate) struct MockExec {
    script: Script,
}

pub(crate) struct MockAcc {
    script: Script,
    held_batches: usize,
    held_rows: usize,
    held_bytes: usize,
    /// Whether an init has answered a row, which is what spares it the done call.
    emitted: bool,
}

pub(crate) struct MockPartAcc {
    script: Script,
    held_rows: usize,
    held_bytes: usize,
    lanes_done: usize,
    lanes: usize,
}

pub(crate) struct MockEmitter {
    script: Script,
    lanes: usize,
}

pub(crate) struct MockJoin {
    script: Script,
}

pub(crate) struct MockProbing {
    script: Script,
    /// What decides `owes_nothing`, with the rule: no batch and a batch of no rows alike.
    build_rows: usize,
}

pub(crate) struct MockUnload {
    script: Script,
}

/// Every executor models a share of the batch it is about to be handed, and nothing else.
/// A real one may add its own state — the accountant's unit tests cover that — but keeping
/// state out here is what lets a test trip the post-check without the pre-check firing
/// first on the same figure.
fn model(script: &Script, _resident: usize, n_bytes: usize) -> usize {
    n_bytes * script.scratch_per_byte
}

impl Executor for MockSource {
    fn resident_bytes(&self) -> usize {
        0
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, 0, n_bytes)
    }
}

impl Executor for MockExec {
    fn resident_bytes(&self) -> usize {
        0
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, 0, n_bytes)
    }
}

impl Executor for MockAcc {
    fn resident_bytes(&self) -> usize {
        self.held_bytes
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        // What it holds is what the emitting call has to build a copy of, so a model that
        // says so refuses the call rather than letting the two live at once uncounted.
        let pending = if self.script.accumulator_prices_emission {
            self.held_bytes
        } else {
            0
        };
        pending + model(&self.script, self.held_bytes, n_bytes)
    }
}

impl Executor for MockPartAcc {
    fn resident_bytes(&self) -> usize {
        self.held_bytes
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, self.held_bytes, n_bytes)
    }
}

impl Executor for MockEmitter {
    fn resident_bytes(&self) -> usize {
        0
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, 0, n_bytes)
    }
}

impl Executor for MockJoin {
    fn resident_bytes(&self) -> usize {
        0
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, 0, n_bytes)
    }
}

impl Executor for MockProbing {
    fn resident_bytes(&self) -> usize {
        self.script.join.build_residency
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, self.script.join.build_residency, n_bytes)
    }
}

impl Executor for MockUnload {
    fn resident_bytes(&self) -> usize {
        0
    }
    fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
        model(&self.script, 0, n_bytes)
    }
}

impl SourceExecutor<Mock> for MockSource {
    fn next_batch(mut self) -> Result<SourceStep<Mock>, BackendError> {
        self.script.check(FailAt::SourceStep)?;
        if self.remaining.is_empty() {
            return Ok(SourceStep::Exhausted);
        }
        let spec = self.remaining.remove(0);
        let stats = self.script.stats();
        Ok(SourceStep::Batch {
            batch: MockBatch {
                rows: spec.rows,
                bytes: spec.bytes,
            },
            stats,
            source: self,
        })
    }
}

impl ExecExecutor<Mock> for MockExec {
    fn exec(&mut self, batch: MockBatch) -> CallResult<MockBatch> {
        self.script.check(FailAt::Exec)?;
        let out = match self.script.exec {
            ExecRule::Identity => batch,
            // Zero rows is not zero bytes: an empty lane still owes a typed batch.
            ExecRule::Empty => MockBatch { rows: 0, bytes: 8 },
        };
        Ok((out, self.script.stats()))
    }
}

/// The seq the mock's init calls are journalled under; nothing joins them to a region.
const INIT_SEQ: Seq = 0;

impl MockAcc {
    /// What an init call reports: the one call it made, or none.
    fn init_calls(&self, made: Option<(&MockBatch, &MockBatch)>) -> CallStats {
        let mut calls = AbiCalls::armed(true);
        if let Some((input, output)) = made {
            calls.record(AbiCall {
                seq: INIT_SEQ,
                target: AbiTarget::Node(FbKind::Aggregate { merge: false }),
                call_index: 0,
                in_rows: input.rows as u64,
                in_bytes: input.bytes as u64,
                out_rows: output.rows as u64,
                out_bytes: output.bytes as u64,
            });
        }
        CallStats {
            scratch_bytes: self.script.measured_scratch,
            calls,
        }
    }
}

impl BatchAccumulatorExecutor<Mock> for MockAcc {
    fn accumulate_and_fetch(&mut self, batch: MockBatch) -> CallResult<Vec<MockBatch>> {
        let stats = self.script.stats();
        Ok(match self.script.accumulate {
            AccRule::Init { .. } if batch.rows == 0 => (Vec::new(), self.init_calls(None)),
            AccRule::Init { keyless } => {
                let out = MockBatch {
                    rows: if keyless { 1 } else { batch.rows },
                    bytes: 8,
                };
                self.emitted = true;
                let stats = self.init_calls(Some((&batch, &out)));
                (vec![out], stats)
            }
            AccRule::Streaming => (vec![batch], stats),
            AccRule::Trimming(most) => (
                vec![MockBatch {
                    rows: batch.rows.min(most),
                    bytes: batch.bytes,
                }],
                stats,
            ),
            _ => {
                self.held_batches += 1;
                self.held_rows += batch.rows;
                self.held_bytes += batch.bytes;
                (Vec::new(), stats)
            }
        })
    }

    fn mark_done_and_fetch(self) -> CallResult<Vec<MockBatch>> {
        self.script.check(FailAt::MarkDone)?;
        if let AccRule::Init { keyless } = self.script.accumulate {
            if self.emitted {
                return Ok((Vec::new(), self.init_calls(None)));
            }
            let nothing = MockBatch { rows: 0, bytes: 0 };
            let identity = MockBatch {
                rows: usize::from(keyless),
                bytes: 8,
            };
            let stats = self.init_calls(Some((&nothing, &identity)));
            return Ok((if keyless { vec![identity] } else { Vec::new() }, stats));
        }
        let stats = self.script.stats();
        let out = match self.script.accumulate {
            AccRule::Init { .. } => unreachable!("answered above"),
            AccRule::Streaming | AccRule::Trimming(_) => Vec::new(),
            // Nothing at all where nothing arrived, as the backends answer: a lane the
            // scatter gave no batch is how a join comes to have no build side.
            AccRule::CoalesceAll if self.held_batches == 0 => Vec::new(),
            AccRule::CoalesceAll => vec![MockBatch {
                rows: self.held_rows,
                bytes: self.held_bytes.max(8),
            }],
            AccRule::EmitAtDone(n) => (0..n)
                .map(|_| MockBatch {
                    rows: self.held_rows,
                    bytes: self.held_bytes.max(8),
                })
                .collect(),
        };
        Ok((out, stats))
    }
}

impl PartitionAccumulatorExecutor<Mock> for MockPartAcc {
    fn accumulate_and_fetch(
        &mut self,
        _partition: usize,
        event: LaneEvent<MockBatch>,
    ) -> CallResult<Vec<MockBatch>> {
        let stats = self.script.stats();
        Ok(match event {
            LaneEvent::Batch(batch) => {
                self.held_rows += batch.rows;
                self.held_bytes += batch.bytes;
                (Vec::new(), stats)
            }
            LaneEvent::Done => {
                self.lanes_done += 1;
                if self.lanes_done < self.lanes {
                    return Ok((Vec::new(), stats));
                }
                let out = vec![MockBatch {
                    rows: self.held_rows,
                    bytes: self.held_bytes.max(8),
                }];
                self.held_rows = 0;
                self.held_bytes = 0;
                (out, stats)
            }
        })
    }
}

impl PartitionEmitterExecutor<Mock> for MockEmitter {
    fn emit(&mut self, batch: MockBatch) -> CallResult<Vec<MockBatch>> {
        self.script.check(FailAt::Emit)?;
        let stats = self.script.stats();
        let share = |rows: usize, bytes: usize| MockBatch { rows, bytes };
        let out = match self.script.emit {
            EmitRule::RoundRobin => (0..self.lanes)
                .map(|lane| {
                    let rows =
                        batch.rows / self.lanes + usize::from(lane < batch.rows % self.lanes);
                    share(
                        rows,
                        if rows == 0 {
                            8
                        } else {
                            batch.bytes / self.lanes.max(1)
                        },
                    )
                })
                .collect(),
            EmitRule::WrongCount => (0..self.lanes.saturating_sub(1))
                .map(|_| share(batch.rows, batch.bytes))
                .collect(),
            EmitRule::ToLane(hot) => (0..self.lanes)
                .map(|lane| {
                    if lane == hot {
                        share(batch.rows, batch.bytes)
                    } else {
                        share(0, 8)
                    }
                })
                .collect(),
        };
        Ok((out, stats))
    }
}

impl JoinExecutor<Mock> for MockJoin {
    type Probing = MockProbing;

    fn set_build(self, batch: Option<MockBatch>) -> CallResult<MockProbing> {
        let stats = self.script.stats();
        Ok((
            MockProbing {
                script: self.script,
                build_rows: batch.map_or(0, |batch| batch.rows),
            },
            stats,
        ))
    }
}

impl ProbingJoin<Mock> for MockProbing {
    fn probe_and_fetch(&mut self, batch: MockBatch) -> CallResult<Option<MockBatch>> {
        self.script.check(FailAt::Probe)?;
        let stats = self.script.stats();
        Ok((
            Some(MockBatch {
                rows: batch.rows.min(self.build_rows),
                bytes: batch.bytes,
            }),
            stats,
        ))
    }

    fn finish_and_fetch(self) -> CallResult<Option<MockBatch>> {
        self.script.check(FailAt::Finish)?;
        let stats = self.script.stats();
        if self.script.join.finish_rows == 0 {
            return Ok((None, stats));
        }
        Ok((
            Some(MockBatch {
                rows: self.script.join.finish_rows,
                bytes: self.script.join.finish_rows * 8,
            }),
            stats,
        ))
    }

    /// A script says what a join owes over an empty build side, since a mock join has no
    /// type. A lane whose build side holds a row owes its probe side whatever the rule says.
    fn owes_nothing(&self) -> bool {
        self.build_rows == 0 && self.script.join.owes_nothing_when_empty
    }
}

impl UnloadExecutor<Mock> for MockUnload {
    fn unload(&mut self, batch: MockBatch, rows: RowRange) -> CallResult<CpuBatch> {
        // The shipped rule, so the driver's limit tests are facts about it.
        let (_, taken) = rows.clamp(batch.rows as u64);
        Ok((cpu_batch(taken as usize), self.script.stats()))
    }
}

/// A node's identity as a number, which is what a recording can hold and compare. The
/// vtable half of a trait-object pointer is not stable across casts, so only the data
/// half is taken.
pub(crate) fn address_of(node: &dyn GpuNode) -> usize {
    node as *const dyn GpuNode as *const () as usize
}

pub(crate) fn cpu_batch(rows: usize) -> CpuBatch {
    let schema = Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int64,
        true,
    )]));
    let column = Arc::new(Int64Array::from(vec![0i64; rows]));
    CpuBatch::new(RecordBatch::try_new(schema, vec![column]).expect("a mock batch"))
}

impl Backend for Mock {
    type Context = Script;
    type Batch = MockBatch;
    type Source = MockSource;
    type Exec = MockExec;
    type BatchAcc = MockAcc;
    type PartAcc = MockPartAcc;
    type Emitter = MockEmitter;
    type Join = MockJoin;
    type Unload = MockUnload;

    fn executors_for(
        script: &Script,
        node: &dyn GpuNode,
        post_order: usize,
        lane: usize,
        groups: &[Vec<u32>],
    ) -> Result<NodeExecutors<Self>, PlanError> {
        script.built.fetch_add(1, Ordering::Relaxed);
        script
            .built_at
            .lock()
            .expect("the recording mutex")
            .push((address_of(node), post_order));
        let script = script.clone();
        if script.miswired {
            return Ok(NodeExecutors::Exec(MockExec { script }));
        }
        Ok(match category_of(node) {
            ExecutorCategory::Source => {
                let NodeRef::LoadParquet(load) = as_node_ref(node) else {
                    return Err(PlanError::Invalid(
                        "a source that is not a load".to_string(),
                    ));
                };
                script
                    .mappings_given
                    .lock()
                    .expect("the recording mutex")
                    .push((load.table.clone(), lane, groups.to_vec()));
                NodeExecutors::Source(MockSource {
                    remaining: script.batches_of(&load.table, lane, groups),
                    script,
                })
            }
            ExecutorCategory::Exec => NodeExecutors::Exec(MockExec { script }),
            ExecutorCategory::BatchAccumulator => {
                // Per node, not per category: a limit follows the script's `limit` rule
                // whatever the other accumulators do, which is what lets a test put a
                // coalescing parent above a streaming limit — the shape a script with one
                // rule for the category cannot express.
                let mut script = script;
                if matches!(as_node_ref(node), NodeRef::Limit(_)) {
                    script.accumulate = script.limit;
                }
                // An aggregate's init follows its own rule, as the limit does.
                if let NodeRef::Aggregate(aggregate) = as_node_ref(node) {
                    script.accumulate = AccRule::Init {
                        keyless: aggregate.body.group_by.is_empty(),
                    };
                }
                NodeExecutors::BatchAccumulator(MockAcc {
                    script,
                    held_batches: 0,
                    held_rows: 0,
                    held_bytes: 0,
                    emitted: false,
                })
            }
            ExecutorCategory::PartitionAccumulator => {
                let lanes = node
                    .children()
                    .first()
                    .and_then(|child| child.kind().layout())
                    .map_or(1, |layout| layout.n);
                NodeExecutors::PartitionAccumulator(MockPartAcc {
                    script,
                    held_rows: 0,
                    held_bytes: 0,
                    lanes_done: 0,
                    lanes,
                })
            }
            ExecutorCategory::PartitionEmitter => {
                let lanes = node.kind().layout().map_or(1, |layout| layout.n);
                NodeExecutors::PartitionEmitter(MockEmitter { script, lanes })
            }
            ExecutorCategory::Join => NodeExecutors::Join(MockJoin { script }),
            ExecutorCategory::Unload => NodeExecutors::Unload(MockUnload { script }),
            ExecutorCategory::BatchForwarder => NodeExecutors::BatchForwarder(forwarder_for(node)),
            ExecutorCategory::HoldBuffer => NodeExecutors::HoldBuffer,
        })
    }
}
