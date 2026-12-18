//! Planning a query in the engine: DataFusion's physical plan in, a node tree and its
//! memory model out.
//!
//! One translation, then the sizes, because the two halves define each other — a batch size
//! needs the tree it flows through, and the tree's mapping needs a batch size. The budgeted
//! arm translates at one number for every source, prices that tree, and maps its loaders
//! again at the sizes the estimator solved for. The tree's shape does not move: lane counts
//! come from row counts and pushed-down limits, never from the batch size.

use std::sync::Arc;

use datafusion::physical_plan::ExecutionPlan;

use super::translator::Translator;
use super::{BatchSizing, MemoryModel, OptimizerKnobs, PlanKnobs, estimate};
use crate::optimizer::DecisionLog;
use crate::plan::Batching;
use crate::plan::GpuNode;
use crate::plan::PlanError;
use crate::plan::{check_output_schema, remap_loaders, validate};

pub(crate) fn plan<F>(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
) -> Result<(Box<dyn GpuNode>, MemoryModel, DecisionLog), PlanError>
where
    F: FnOnce(
        &dyn GpuNode,
        OptimizerKnobs,
        &mut DecisionLog,
    ) -> Result<Option<Box<dyn GpuNode>>, PlanError>,
{
    let mut log = DecisionLog::new(switches);
    let translated = Translator::new(knobs.target_partitions, seed_batching(knobs))
        .with_small_table_bytes(knobs.small_table_bytes)
        .translate(root)?;
    let written = sized(translated, knobs)?;
    let (tree, model) = optimized(written, root, knobs, switches, optimize, &mut log)?;
    Ok((tree, model, log))
}

/// In the budgeted arm, `tree` priced and its loaders mapped again at the sizes the estimator
/// solved for; the other two arms' trees are sized already.
fn sized(tree: Box<dyn GpuNode>, knobs: PlanKnobs) -> Result<Box<dyn GpuNode>, PlanError> {
    if knobs.sizing != BatchSizing::Budgeted {
        return Ok(tree);
    }
    validate(tree.as_ref())?;
    let targets: Vec<u64> = estimate(tree.as_ref(), knobs.budget)?
        .sources
        .iter()
        .map(|source| source.target_batch_bytes)
        .collect();
    remap_loaders(tree.as_ref(), &targets)
}

/// The optimizer's tree where it makes one and it is sized for itself and `checked` takes it,
/// else `written`: an error from any of them is logged as a fallback and plans the written
/// tree, which the optimizer only read (design section 3.2).
fn optimized<F>(
    written: Box<dyn GpuNode>,
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
    log: &mut DecisionLog,
) -> Result<(Box<dyn GpuNode>, MemoryModel), PlanError>
where
    F: FnOnce(
        &dyn GpuNode,
        OptimizerKnobs,
        &mut DecisionLog,
    ) -> Result<Option<Box<dyn GpuNode>>, PlanError>,
{
    let refused = match optimize(written.as_ref(), switches, log) {
        Ok(None) => return checked(written, root, knobs.budget),
        Ok(Some(tree)) => {
            match sized(tree, knobs).and_then(|tree| checked(tree, root, knobs.budget)) {
                Ok(planned) => return Ok(planned),
                Err(error) => error,
            }
        }
        Err(error) => error,
    };
    log.record_fallback(&refused);
    checked(written, root, knobs.budget)
}

/// Validation before the model: the estimator walks the same tree and reads a node's
/// declarations as facts, so a malformed tree meets a message naming the fix rather than
/// an `expect` inside the walk.
fn checked(
    tree: Box<dyn GpuNode>,
    root: &Arc<dyn ExecutionPlan>,
    budget: u64,
) -> Result<(Box<dyn GpuNode>, MemoryModel), PlanError> {
    validate(tree.as_ref())?;
    check_output_schema(tree.as_ref(), &root.schema())?;
    let model = estimate(tree.as_ref(), budget)?;
    Ok((tree, model))
}

/// What the translation assumes. Two of the three forms are the plan already; only the
/// budgeted one needs a number to start from, and the smallest the mapping can express is
/// the one that assumes least.
fn seed_batching(knobs: PlanKnobs) -> Batching {
    match knobs.sizing {
        BatchSizing::OneBatchPerLane => Batching::Off,
        BatchSizing::OneBatchPerRowGroup => Batching::PerRowGroup,
        BatchSizing::Budgeted => Batching::Sized {
            target_batch_bytes: super::MIN_TARGET_BATCH_BYTES as usize,
        },
    }
}
