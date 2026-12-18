//! The join clusters of a written tree and rule R's steps 1 and 2: the prototype's cluster finder,
//! its conflict detection and its relation names, ported to GpuNodes (`clusters.md` and
//! `optimizer-port-design.md`, sections 3.1, 3.5 and 4.4, in `llm-wiki/tasks/`). The finder reads
//! the tree through `plan::unwire`, a preorder index per node (`indexed`); it assembles each
//! cluster (`assembly`) by the read-through rules (`read`) and the TES (`conflicts`), and names its
//! relations as stage F does (`names`). Nothing here changes a tree.

mod assembly;
mod conflicts;
mod indexed;
mod names;
mod read;
mod rule_r;
mod text;

#[cfg(test)]
mod tests;

use super::{Clusters, DecisionLog, Estimator};
use crate::plan::{GpuNode, PlanError};
use crate::planner::PlanStatistics;

pub(crate) fn found(tree: &dyn GpuNode) -> Result<Clusters, PlanError> {
    assembly::found(tree)
}

pub(crate) fn pin(clusters: &mut Clusters, planned: &Estimator<'_>) {
    rule_r::pin(clusters, planned)
}

pub(crate) fn condition(clusters: &mut Clusters, planned: &Estimator<'_>, bare: &Estimator<'_>) {
    rule_r::condition(clusters, planned, bare)
}

pub(crate) fn text(clusters: &Clusters) -> String {
    text::text(clusters)
}

/// `written`'s clusters, pinned by rule R over its estimate, each recorded as a `cluster` fact.
pub(crate) fn record(
    written: &dyn GpuNode,
    statistics: PlanStatistics<'_>,
    log: &mut DecisionLog,
) -> Result<(), PlanError> {
    rule_r::record(written, statistics, log)
}
