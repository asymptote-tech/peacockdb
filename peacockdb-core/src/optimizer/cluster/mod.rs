//! The join clusters of a written tree and rule R's steps 1 and 2: the prototype's cluster finder,
//! its conflict detection and its relation names, ported to GpuNodes (`clusters.md` and
//! `optimizer-port-design.md`, sections 3.1, 3.5 and 4.4, in `llm-wiki/tasks/`). The finder reads
//! the tree through `plan::unwire` and `optimizer::indexed`'s preorder index; it assembles each
//! cluster (`assembly`) by the read-through rules (`read`) and the TES (`conflicts`), and names its
//! relations as stage F does (`names`). Rule R's step 3 reads the sets the order asked; nothing
//! here changes a tree.

mod assembly;
mod conflicts;
mod names;
mod read;
mod rule_r;
mod text;

#[cfg(test)]
mod tests;

use super::{Ask, Cluster, Clusters, Edge, Estimator, RelColumn, Residual};
use crate::plan::{GpuNode, PlanError};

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

pub(crate) fn ordered_text(clusters: &Clusters) -> String {
    text::ordered_text(clusters)
}

pub(crate) fn asked_by(cluster: &mut Cluster, asks: &[Ask]) {
    rule_r::asked_by(cluster, asks)
}

pub(crate) fn joining(edges: &[Edge], left: u64, right: u64) -> Option<Vec<&Edge>> {
    conflicts::joining(edges, left, right)
}

pub(crate) fn read_order(residual: &Residual) -> Vec<RelColumn> {
    read::read_order(residual)
}
