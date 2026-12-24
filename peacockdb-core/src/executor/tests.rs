use super::*;
use crate::plan::NodeKind;
use crate::plan::PlanError;
use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::Schema as ArrowSchema;
use std::sync::Arc;

/// A batch that is a handle and a row count, as `GpuBatch` is — the second backend
/// exists to differ from the first here, which is what the generic code must absorb.
struct HandleBatch {
    rows: usize,
}
impl Batch for HandleBatch {
    fn num_rows(&self) -> usize {
        self.rows
    }
    fn byte_size(&self) -> usize {
        self.rows * 8
    }
    fn share(&self) -> Result<Self, BackendError> {
        Ok(Self { rows: self.rows })
    }
}

fn empty_cpu_batch() -> CpuBatch {
    CpuBatch::new(RecordBatch::new_empty(Arc::new(ArrowSchema::empty())))
}

// One backend per invocation: every category is the same stub type, since what is
// under test is that the seven associated types resolve and the generic driver
// monomorphizes — not what any operator computes.
macro_rules! stub_backend {
    ($backend:ident, $ops:ident, $probing:ident, $batch:ty, $make:expr) => {
        struct $backend;
        struct $ops;
        struct $probing;

        impl Executor for $ops {
            fn resident_bytes(&self) -> usize {
                0
            }
            fn scratch_bytes(&self, _n_rows: u64, n_bytes: usize) -> usize {
                n_bytes
            }
        }
        impl Executor for $probing {
            fn resident_bytes(&self) -> usize {
                1
            }
            fn scratch_bytes(&self, _n_rows: u64, _n_bytes: usize) -> usize {
                0
            }
        }

        impl SourceExecutor<$backend> for $ops {
            fn next_batch(self) -> Result<SourceStep<$backend>, BackendError> {
                Ok(SourceStep::Batch {
                    batch: $make,
                    stats: CallStats::default(),
                    source: self,
                })
            }
        }
        impl ExecExecutor<$backend> for $ops {
            fn exec(&mut self, batch: $batch) -> CallResult<$batch> {
                Ok((batch, CallStats::default()))
            }
        }
        impl BatchAccumulatorExecutor<$backend> for $ops {
            fn accumulate_and_fetch(&mut self, batch: $batch) -> CallResult<Vec<$batch>> {
                Ok((vec![batch], CallStats::default()))
            }
            fn mark_done_and_fetch(self) -> CallResult<Vec<$batch>> {
                Ok((Vec::new(), CallStats::default()))
            }
        }
        impl PartitionAccumulatorExecutor<$backend> for $ops {
            fn accumulate_and_fetch(
                &mut self,
                _partition: usize,
                event: LaneEvent<$batch>,
            ) -> CallResult<Vec<$batch>> {
                let out = match event {
                    LaneEvent::Batch(batch) => vec![batch],
                    LaneEvent::Done => Vec::new(),
                };
                Ok((out, CallStats::default()))
            }
        }
        impl PartitionEmitterExecutor<$backend> for $ops {
            fn emit(&mut self, batch: $batch) -> CallResult<Vec<$batch>> {
                Ok((vec![batch], CallStats::default()))
            }
        }
        impl JoinExecutor<$backend> for $ops {
            type Probing = $probing;
            fn set_build(self, _batch: Option<$batch>) -> CallResult<$probing> {
                Ok(($probing, CallStats::default()))
            }
        }
        impl ProbingJoin<$backend> for $probing {
            fn probe_and_fetch(&mut self, batch: $batch) -> CallResult<Option<$batch>> {
                Ok((Some(batch), CallStats::default()))
            }
            fn finish_and_fetch(self) -> CallResult<Option<$batch>> {
                Ok((None, CallStats::default()))
            }
            fn owes_nothing(&self) -> bool {
                false
            }
        }
        impl UnloadExecutor<$backend> for $ops {
            fn unload(&mut self, _batch: $batch, _rows: RowRange) -> CallResult<CpuBatch> {
                Ok((empty_cpu_batch(), CallStats::default()))
            }
        }

        impl Backend for $backend {
            type Context = ();
            type Batch = $batch;
            type Source = $ops;
            type Exec = $ops;
            type BatchAcc = $ops;
            type PartAcc = $ops;
            type Emitter = $ops;
            type Join = $ops;
            type Unload = $ops;

            fn executors_for(
                _ctx: &(),
                node: &dyn GpuNode,
                _post_order: usize,
                _lane: usize,
                _groups: &[Vec<u32>],
            ) -> Result<NodeExecutors<Self>, PlanError> {
                match node.kind() {
                    NodeKind::Source { .. } => Ok(NodeExecutors::Source($ops)),
                    NodeKind::Intermediate { .. } => Ok(NodeExecutors::Exec($ops)),
                    NodeKind::Sink => Ok(NodeExecutors::Unload($ops)),
                }
            }
        }
    };
}

stub_backend!(
    FirstBackend,
    FirstOps,
    FirstProbing,
    CpuBatch,
    empty_cpu_batch()
);
stub_backend!(
    SecondBackend,
    SecondOps,
    SecondProbing,
    HandleBatch,
    HandleBatch { rows: 7 }
);

/// One build -> probe -> finish transition, written once for every backend.
fn drive_join<B: Backend>(join: B::Join, build: B::Batch, probe: B::Batch) -> usize {
    let (mut probing, _) = join.set_build(Some(build)).expect("the build side is set");
    let (probed, _) = probing.probe_and_fetch(probe).expect("probed");
    let held = probing.resident_bytes();
    let (finished, _) = probing.finish_and_fetch().expect("finished");
    held + probed
        .iter()
        .chain(finished.iter())
        .map(Batch::num_rows)
        .sum::<usize>()
}

/// One source step, written once for every backend.
fn drive_source<B: Backend>(source: B::Source) -> usize {
    match source.next_batch().expect("a step") {
        SourceStep::Batch { batch, .. } => batch.num_rows(),
        SourceStep::Exhausted => 0,
    }
}

#[test]
fn one_generic_driver_serves_two_backends_with_different_batch_types() {
    assert_eq!(
        drive_join::<FirstBackend>(FirstOps, empty_cpu_batch(), empty_cpu_batch()),
        1
    );
    assert_eq!(
        drive_join::<SecondBackend>(SecondOps, HandleBatch { rows: 3 }, HandleBatch { rows: 4 }),
        5
    );
    assert_eq!(drive_source::<FirstBackend>(FirstOps), 0);
    assert_eq!(drive_source::<SecondBackend>(SecondOps), 7);
}

/// A second reader of a shared source gets the same Arrow buffers, not a copy: what the
/// device does by sharing a handle's owners, the CPU does by cloning the arrays' `Arc`s.
#[test]
fn a_shared_cpu_batch_shares_its_buffers() {
    use datafusion::arrow::array::{ArrayRef, Int64Array, StringArray};
    let keys: ArrayRef = Arc::new(Int64Array::from_iter_values(0..1000));
    let names: ArrayRef = Arc::new(StringArray::from_iter_values(
        (0..1000).map(|i| format!("row {i}")),
    ));
    let batch = CpuBatch::new(RecordBatch::try_from_iter([("k", keys), ("n", names)]).unwrap());

    let share = batch.share().expect("a CPU share cannot fail");

    assert_eq!(share.num_rows(), batch.num_rows());
    assert_eq!(share.byte_size(), batch.byte_size());
    for (ours, theirs) in batch
        .record_batch()
        .columns()
        .iter()
        .zip(share.record_batch().columns())
    {
        let (ours, theirs) = (ours.to_data(), theirs.to_data());
        assert_eq!(ours.buffers().len(), theirs.buffers().len());
        for (a, b) in ours.buffers().iter().zip(theirs.buffers()) {
            assert_eq!(a.as_ptr(), b.as_ptr(), "the share copied a buffer");
        }
    }
}
