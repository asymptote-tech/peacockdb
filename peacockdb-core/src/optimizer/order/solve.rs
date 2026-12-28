//! One cluster ordered (`join_order.py`, `solved`; `rule_r.py`, `ordering`): DPhyp over the key
//! and one-row edges in the engine's numbering, the budget order where DPhyp stops, orientation,
//! and rule R's step 3 over the sets the two asked.

use peacockdb_dphyp::{JoinTree, RelSet, Unsolved, solve};

use super::orient::{orient, planned_lanes};
use super::sets::SetEstimates;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Chosen, Cluster, Clusters, Estimator, PlanningCounts, Tree};
use crate::plan::{GpuNode, PlanError};

/// DuckDB's budget of connected pairs, past which it stops enumerating exactly.
pub(crate) const MAX_PAIRS: u64 = 10_000;

pub(crate) fn order(
    clusters: &mut Clusters,
    seed: &dyn GpuNode,
    planned: &Estimator<'_>,
    lanes: usize,
    counts: &mut PlanningCounts<'_>,
) -> Result<(), PlanError> {
    let seed = Indexed::of(seed);
    for cluster in &mut clusters.clusters {
        order_cluster(cluster, &seed, planned, lanes, counts)?;
        counts.check()?;
    }
    Ok(())
}

/// `cluster` ordered on `planned`, its asked sets and its chosen tree set. A walled cluster's
/// chosen tree is its written order.
fn order_cluster(
    cluster: &mut Cluster,
    seed: &Indexed<'_>,
    planned: &Estimator<'_>,
    lanes: usize,
    counts: &mut PlanningCounts<'_>,
) -> Result<(), PlanError> {
    let sets = SetEstimates::new(cluster, seed, planned);
    planned.record_asks();
    let solved = solved(&sets, lanes);
    let asks = planned.asks();
    counts.estimates += sets.calls.get();
    let (tree, pairs) = solved?;
    cluster.asked_by(&asks);
    let tree = match cluster.lack {
        Some(_) => cluster.written.clone(),
        None => tree,
    };
    cluster.chosen = Some(Chosen { tree, pairs });
    Ok(())
}

/// DPhyp's tree oriented, and its pairs; the written order oriented again, and no pairs, where
/// DPhyp stops at its budget. A pricing error is held through DPhyp and returned once it returns.
fn solved(sets: &SetEstimates<'_, '_>, lanes: usize) -> Result<(Tree, Option<u64>), PlanError> {
    let cluster = sets.cluster;
    let index = numbering(cluster);
    let edges = dphyp_edges(cluster, &index);
    let mut failed: Option<PlanError> = None;
    let cost = |mask: RelSet| -> f64 {
        if failed.is_some() {
            return 0.0;
        }
        sets.cost(mapped(mask, &index)).unwrap_or_else(|error| {
            failed = Some(error);
            0.0
        })
    };
    let found = solve(index.len(), &edges, cost, MAX_PAIRS);
    if let Some(error) = failed {
        return Err(error);
    }
    let (tree, pairs) = match found {
        Ok(solved) => (tree_mapped(&solved.tree, &index), Some(solved.pairs)),
        Err(Unsolved::BudgetExhausted) => (cluster.written.clone(), None),
        Err(other) => return Err(unsolved(cluster.id, other)),
    };
    let planned = planned_lanes(cluster, sets.seed);
    Ok((orient(&tree, sets, lanes, &planned)?, pairs))
}

/// DPhyp's refusal of cluster `id` but its budget, which the order cannot plan past.
pub(crate) fn unsolved(id: usize, other: Unsolved) -> PlanError {
    PlanError::Invalid(format!("DPhyp does not order cluster MJ{id}: {other:?}"))
}

/// The cluster's relations in the engine's numbering, DPhyp's index to the cluster's: by their
/// loader ordinals, those with no load last in relation order.
pub(crate) fn numbering(cluster: &Cluster) -> Vec<usize> {
    let mut index: Vec<usize> = (0..cluster.relations.len()).collect();
    index.sort_by_key(|&r| {
        let ordinal = cluster.relations[r].ordinal;
        (ordinal.is_none(), ordinal.unwrap_or(0), r)
    });
    index
}

/// The key and one-row edges as DPhyp takes them, in `index`'s numbering: each pair its lower
/// relation first, the pairs in the order of their relations.
pub(crate) fn dphyp_edges(cluster: &Cluster, index: &[usize]) -> Vec<(RelSet, RelSet)> {
    let mut to_dphyp = vec![0; index.len()];
    for (at, &relation) in index.iter().enumerate() {
        to_dphyp[relation] = at;
    }
    let mut edges: Vec<(RelSet, RelSet)> = (cluster.edges.iter())
        .filter(|edge| !edge.keys.is_empty() || edge.residual.is_none())
        .map(|edge| (mapped(edge.left, &to_dphyp), mapped(edge.right, &to_dphyp)))
        .map(|(a, b)| match lowest(a) <= lowest(b) {
            true => (a, b),
            false => (b, a),
        })
        .collect();
    edges.sort_by_key(|&(a, b)| (lowest(a), lowest(b), a, b));
    edges
}

/// `mask` with relation `r` as `index[r]`.
fn mapped(mask: u64, index: &[usize]) -> u64 {
    (0..index.len())
        .filter(|r| mask >> r & 1 == 1)
        .map(|r| 1 << index[r])
        .sum()
}

/// The place of the lowest relation, from 1.
fn lowest(mask: u64) -> u32 {
    mask.trailing_zeros() + 1
}

fn tree_mapped(tree: &JoinTree, index: &[usize]) -> Tree {
    match tree {
        JoinTree::Rel(r) => Tree::Relation(index[*r as usize]),
        JoinTree::Join { left, right, .. } => Tree::Join(
            Box::new(tree_mapped(left, index)),
            Box::new(tree_mapped(right, index)),
        ),
    }
}
