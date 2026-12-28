//! The order of each join cluster (`join-order.md` and `optimizer-port-design.md`, sections 3.1,
//! 3.2, 4.3, 4.4 and 6, in `llm-wiki/tasks/`): DPhyp over each cluster's sets (`sets`, `solve`),
//! each join oriented (`orient`), each reordered cluster disassembled into GpuNodes by the
//! planner's wiring (`disassembly`) inside a rebuilt seed tree (`rebuild`), and the guard and the
//! planning budget over the whole query (`optimize`). It reads the cluster types and the finder
//! through `optimizer/mod.rs`, and the seed's preorder index from `optimizer::indexed`.

mod disassembly;
mod optimize;
mod orient;
mod rebuild;
mod seed;
mod sets;
mod solve;

#[cfg(test)]
mod tests;

use super::{BuildRows, Clusters, DecisionLog, Estimator, Ordered, PlanningBounds, PlanningCounts};
use crate::plan::{GpuNode, PlanError};
use crate::planner::PlanStatistics;
use crate::stats::FooterCache;

pub(crate) fn optimize(
    written: &dyn GpuNode,
    lanes: usize,
    statistics: PlanStatistics<'_>,
    log: &mut DecisionLog,
) -> Result<Option<Ordered>, PlanError> {
    optimize::ordered(written, lanes, statistics, log, optimize::BOUNDS)
}

/// Every cluster of `clusters`, found in `seed`, ordered on `planned`, the counts checked after
/// each.
pub(crate) fn order(
    clusters: &mut Clusters,
    seed: &dyn GpuNode,
    planned: &Estimator<'_>,
    lanes: usize,
    counts: &mut PlanningCounts<'_>,
) -> Result<(), PlanError> {
    solve::order(clusters, seed, planned, lanes, counts)
}

pub(crate) fn build_rows(
    tree: &dyn GpuNode,
    statistics: PlanStatistics<'_>,
) -> Result<BuildRows, PlanError> {
    optimize::build_rows(tree, statistics)
}

pub(crate) fn counts(footers: &FooterCache, bounds: Option<PlanningBounds>) -> PlanningCounts<'_> {
    optimize::counts(footers, bounds)
}

pub(crate) fn footer_reads(counts: &PlanningCounts<'_>) -> u64 {
    optimize::footer_reads(counts)
}

pub(crate) fn check(counts: &PlanningCounts<'_>) -> Result<(), PlanError> {
    optimize::check(counts)
}
