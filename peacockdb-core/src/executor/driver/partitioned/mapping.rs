//! Each load's mapping as the driver hands it to the backend: the plan's, or the one an
//! [`ObserverDecision::Prune`] put in its place at a join's `BuildDone`. A load in a join's
//! probe region is held from time zero, so at that moment none of its lanes has been built.

use std::borrow::Cow;

use datafusion::common::JoinType;

use super::Driver;
use super::builds::Observing;
use crate::executor::{Backend, ObserverDecision, PlanIndex, RunError};
use crate::plan::{
    GpuLoadParquet, GpuNode, NodeRef, PlanError, RowGroupMapping, as_node_ref, batch_shape,
};

/// Per node, per lane, the batches of row groups: a load's `partition_groups`, empty for every
/// other node.
pub(crate) fn planned<'a>(index: &PlanIndex<'a>) -> Vec<Cow<'a, RowGroupMapping>> {
    index
        .nodes
        .iter()
        .map(|indexed| match as_node_ref(indexed.node) {
            NodeRef::LoadParquet(load) => Cow::Borrowed(&load.partition_groups),
            _ => Cow::Owned(RowGroupMapping::new()),
        })
        .collect()
}

/// The batches `lane` of `node` reads off the node's `mapping`: empty for a node that is not a
/// load. A load lane the mapping does not have is refused.
pub(crate) fn lane_groups<'m>(
    node: &dyn GpuNode,
    mapping: &'m [Vec<Vec<u32>>],
    lane: usize,
) -> Result<&'m [Vec<u32>], RunError> {
    match (as_node_ref(node), mapping.get(lane)) {
        (_, Some(batches)) => Ok(batches),
        (NodeRef::LoadParquet(_), None) => Err(RunError::Backend(PlanError::Invalid(format!(
            "lane {lane} of a scan the partitioner mapped into {} lanes",
            mapping.len()
        )))),
        (_, None) => Ok(&[]),
    }
}

impl<'a, B: Backend> Driver<'a, B> {
    /// `decision`, made at `join`'s `BuildDone`, applied before any lane of the join sets its
    /// build. The load keeps the planned mapping's groups that every prune of it kept, and its
    /// batches are cut from the planned mapping each time.
    pub(crate) fn apply(
        &mut self,
        join: usize,
        decision: &ObserverDecision,
        observing: &mut Observing<'_, B>,
    ) -> Result<(), RunError> {
        let ObserverDecision::Prune { load, row_groups } = decision;
        let scan = self.prunable(join, *load, row_groups)?;
        let planned: Vec<u32> = scan
            .partition_groups
            .iter()
            .flatten()
            .flatten()
            .copied()
            .collect();
        let earlier = observing.kept[*load].take();
        let before = earlier.as_ref().map_or(planned.len(), Vec::len);
        let kept: Vec<u32> = planned
            .into_iter()
            .filter(|group| row_groups.contains(group))
            .filter(|group| earlier.as_ref().is_none_or(|kept| kept.contains(group)))
            .collect();
        let shape = batch_shape(
            &scan.partition_groups,
            &scan.survivors,
            scan.batching,
            &kept,
        )
        .map_err(RunError::Backend)?;
        observing.counts.prunes += 1;
        observing.counts.row_groups_dropped += before - kept.len();
        observing.kept[*load] = Some(kept);
        self.mappings[*load] = Cow::Owned(shape);
        Ok(())
    }

    /// The load `load` names, where `join` may prune it to `row_groups`. Refused where a pruned
    /// load could change the answer, or where a group is one the load was never to read.
    fn prunable(
        &self,
        join: usize,
        load: usize,
        row_groups: &[u32],
    ) -> Result<&'a GpuLoadParquet, RunError> {
        let refuse = |why: String| {
            Err(RunError::Protocol(format!(
                "a prune of node {load} at the build of {} {join}: {why}",
                self.index.nodes[join].node.name()
            )))
        };
        let Some(indexed) = self.index.nodes.get(load) else {
            return refuse("no such node".to_string());
        };
        let NodeRef::LoadParquet(scan) = as_node_ref(indexed.node) else {
            return refuse(format!("a {} is not a load", indexed.node.name()));
        };
        if indexed.readers.len() > 1 {
            return refuse(format!("the load has {} readers", indexed.readers.len()));
        }
        if !self.probe_region(join).contains(&load) {
            return refuse("the load is outside the join's probe region".to_string());
        }
        let (join_type, null_equals_null) = match as_node_ref(self.index.nodes[join].node) {
            NodeRef::Join(hash) => (hash.join_type, hash.null_equals_null),
            // No build key, so no key range of the build applies to the probe side; a cross
            // join with a non-empty build also keeps every probe row.
            NodeRef::NestedLoopJoin(_) => {
                return refuse("a nested loop join has no build key".to_string());
            }
            NodeRef::CrossJoin(_) => return refuse("a cross join has no build key".to_string()),
            // A new join node kind adds its arm here, with its join type and NULL-equality.
            _ => unreachable!(
                "node {join}, a {}, is a join kind this match does not list",
                self.index.nodes[join].node.name()
            ),
        };
        if matches!(
            join_type,
            JoinType::Right | JoinType::Full | JoinType::RightAnti
        ) {
            return refuse(format!("a {join_type:?} join keeps unmatched probe rows"));
        }
        if null_equals_null {
            return refuse("the join's keys are NULL-equal".to_string());
        }
        let planned = || scan.partition_groups.iter().flatten().flatten();
        if let Some(group) = row_groups
            .iter()
            .find(|group| !planned().any(|at| at == *group))
        {
            return refuse(format!(
                "row group {group} is outside the load's planned mapping"
            ));
        }
        Ok(scan)
    }

    /// Per node, the mapping a load read where it is not its planned one.
    pub(crate) fn executed_groups(&self) -> Vec<Option<RowGroupMapping>> {
        (0..self.index.len())
            .map(|node| {
                match (
                    &self.mappings[node],
                    as_node_ref(self.index.nodes[node].node),
                ) {
                    (Cow::Owned(read), NodeRef::LoadParquet(load))
                        if *read != load.partition_groups =>
                    {
                        Some(read.clone())
                    }
                    _ => None,
                }
            })
            .collect()
    }
}
