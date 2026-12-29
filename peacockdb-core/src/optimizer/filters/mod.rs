//! The filter in flight (`optimizer-port-design.md`, section 3.3). At a join's `BuildDone`, the
//! build's keys keep the row groups that can hold a matching row, in each unstarted load the join
//! probes. Each rule is a free function, so a rule that decides at plan time reads the same ones.

mod candidates;
mod in_flight;
mod survival;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use datafusion::arrow::datatypes::DataType;

use crate::executor::PlanIndex;
use crate::plan::GpuNode;
use crate::stats::FooterCache;

use super::{InFlight, LoaderOrdinals};

/// One key pair of a hash join with one load its probe key reaches, which passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Candidate {
    /// The join, by its index in the plan.
    pub(crate) join: usize,
    /// The build key's position in the build child's schema.
    pub(crate) build_key: u32,
    /// The build key's type as the build child's schema declares it.
    pub(crate) declared: DataType,
    /// The load, by its index in the plan.
    pub(crate) load: usize,
    /// The load's planned row groups, ascending.
    pub(crate) planned: Vec<u32>,
    /// Per planned row group with both bounds, its bounds as `i128`.
    pub(crate) bounds: BTreeMap<u32, (i128, i128)>,
}

/// A join's build side as its `build` fact names it. `loaders` are the loader ordinals under it,
/// ascending. `keys` are its key columns, none for a nested-loop or cross join.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuildSide {
    pub(crate) loaders: Vec<usize>,
    pub(crate) keys: Vec<String>,
}

/// The observer of `tree`: every candidate listed and its footer read, every load named.
pub(crate) fn observer(
    tree: &dyn GpuNode,
    footers: &FooterCache,
    ordinals: LoaderOrdinals,
) -> Result<InFlight, String> {
    in_flight::observer(tree, footers, ordinals)
}

/// The observer of `tree` with no candidate: every load named, no footer read.
pub(crate) fn builds_only(
    tree: &dyn GpuNode,
    ordinals: LoaderOrdinals,
) -> Result<InFlight, String> {
    in_flight::builds_only(tree, ordinals)
}

/// Each load's rank among the loads of `index`, in its order.
pub(crate) fn written_ordinals(index: &PlanIndex<'_>) -> LoaderOrdinals {
    in_flight::written_ordinals(index)
}
