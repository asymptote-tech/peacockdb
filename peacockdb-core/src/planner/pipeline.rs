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
use super::{BatchSizing, MemoryModel, OptimizerKnobs, PlanKnobs, estimate, estimate_unrefused};
use crate::optimizer::{DecisionLog, Fact, LoaderOrdinals, Ordered};
use crate::plan::Batching;
use crate::plan::GpuNode;
use crate::plan::PlanError;
use crate::plan::{check_output_schema, remap_loaders, validate};

/// The tree that runs, its model and log, and the carried ordinals where the optimizer's tree runs.
type Planned = (
    Box<dyn GpuNode>,
    MemoryModel,
    DecisionLog,
    Option<LoaderOrdinals>,
);

/// A model of one tree at a budget: `estimate`, or `estimate_unrefused`.
type Model = fn(&dyn GpuNode, u64) -> Result<MemoryModel, PlanError>;

pub(crate) fn plan<F>(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
) -> Result<Planned, PlanError>
where
    F: FnOnce(&dyn GpuNode, OptimizerKnobs, &mut DecisionLog) -> Result<Option<Ordered>, PlanError>,
{
    let mut log = DecisionLog::new(switches);
    let translated = Translator::new(knobs.target_partitions, seed_batching(knobs))
        .with_small_table_bytes(knobs.small_table_bytes)
        .translate(root)?;
    let (tree, model, ordinals) = if switches.order {
        let seed = sized(translated, knobs, estimate_unrefused)?;
        ordered(seed, root, knobs, switches, optimize, &mut log)?
    } else {
        let written = sized(translated, knobs, estimate)?;
        optimized(written, root, knobs, switches, optimize, &mut log)?
    };
    Ok((tree, model, log, ordinals))
}

/// In the budgeted arm, `tree` priced by `model` and its loaders mapped again at the sizes it
/// solved for; the other two arms' trees are sized already.
fn sized(
    tree: Box<dyn GpuNode>,
    knobs: PlanKnobs,
    model: Model,
) -> Result<Box<dyn GpuNode>, PlanError> {
    if knobs.sizing != BatchSizing::Budgeted {
        return Ok(tree);
    }
    validate(tree.as_ref())?;
    let targets: Vec<u64> = model(tree.as_ref(), knobs.budget)?
        .sources
        .iter()
        .map(|source| source.target_batch_bytes)
        .collect();
    remap_loaders(tree.as_ref(), &targets)
}

/// With `order` off: the optimizer's tree where it makes one and it is sized for itself and
/// `checked` takes it, else `written`. An error from any of them is logged as a fallback and plans
/// the written tree, which the optimizer only read (design section 3.2).
fn optimized<F>(
    written: Box<dyn GpuNode>,
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
    log: &mut DecisionLog,
) -> Result<(Box<dyn GpuNode>, MemoryModel, Option<LoaderOrdinals>), PlanError>
where
    F: FnOnce(&dyn GpuNode, OptimizerKnobs, &mut DecisionLog) -> Result<Option<Ordered>, PlanError>,
{
    let refused = match optimize(written.as_ref(), switches, log) {
        Ok(None) => return unordered(checked(written, root, knobs.budget)),
        Ok(Some(ordered)) => match placed(ordered, root, knobs, estimate) {
            Ok(planned) => return Ok(planned),
            Err(error) => error,
        },
        Err(error) => error,
    };
    log.record_fallback(&refused);
    unordered(checked(written, root, knobs.budget))
}

/// With `order` on, over the seed sized without the refusal: the ordered tree where the guard
/// does not price it dearer and it is sized and checked, or where the budget refuses the seed and
/// the ordered tree fits; else the seed. An ordered tree running where the budget refuses the
/// seed records `refused plan=written`.
fn ordered<F>(
    seed: Box<dyn GpuNode>,
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    switches: OptimizerKnobs,
    optimize: F,
    log: &mut DecisionLog,
) -> Result<(Box<dyn GpuNode>, MemoryModel, Option<LoaderOrdinals>), PlanError>
where
    F: FnOnce(&dyn GpuNode, OptimizerKnobs, &mut DecisionLog) -> Result<Option<Ordered>, PlanError>,
{
    let ordered = match optimize(seed.as_ref(), switches, log) {
        Ok(None) => return unordered(checked(seed, root, knobs.budget)),
        Ok(Some(ordered)) => ordered,
        Err(error) => {
            log.record_fallback(&error);
            return unordered(checked(seed, root, knobs.budget));
        }
    };
    let refuses = refuses(seed.as_ref(), knobs.budget)?;
    if ordered.dearer && !refuses {
        return unordered(checked(seed, root, knobs.budget));
    }
    match placed(ordered, root, knobs, estimate_unrefused) {
        Ok(planned) => {
            if refuses {
                log.record(Fact::refused());
            }
            Ok(planned)
        }
        Err(error) => {
            if !refuses {
                log.record_fallback(&error);
            }
            unordered(checked(seed, root, knobs.budget))
        }
    }
}

/// `ordered`'s tree sized by `model` and checked, with its carried ordinals.
fn placed(
    ordered: Ordered,
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
    model: Model,
) -> Result<(Box<dyn GpuNode>, MemoryModel, Option<LoaderOrdinals>), PlanError> {
    let (tree, model) = checked(sized(ordered.tree, knobs, model)?, root, knobs.budget)?;
    Ok((tree, model, Some(ordered.ordinals)))
}

/// Whether the budget refuses `tree`: its certain bytes reach the budget.
fn refuses(tree: &dyn GpuNode, budget: u64) -> Result<bool, PlanError> {
    validate(tree)?;
    Ok(estimate_unrefused(tree, budget)?.certain_accumulator_bytes >= budget)
}

fn unordered(
    planned: Result<(Box<dyn GpuNode>, MemoryModel), PlanError>,
) -> Result<(Box<dyn GpuNode>, MemoryModel, Option<LoaderOrdinals>), PlanError> {
    planned.map(|(tree, model)| (tree, model, None))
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
