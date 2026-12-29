//! Orientation after DPhyp (`join_order.py`, `orient`): bottom up, each join's build chosen, a join
//! only one-row edges cross building its one-row side, a non-inner join building the side its plan
//! join built, an inner join the side whose bytes, times one plus the batches the other reaches
//! the join with, are fewer. That term is #294's open question.

use std::collections::HashMap;

use datafusion::common::JoinType;

use super::seed::{batch_count, hash_of};
use super::sets::{SetEstimates, bytes};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Cluster, Estimator, Tree, joining, whole};
use crate::plan::lanes;
use crate::plan::{NodeRef, PlanError};

/// A side as orientation carries it up: its tree, mask, bytes, emitted batches and rows.
struct Side {
    tree: Tree,
    mask: u64,
    bytes: f64,
    emitted: f64,
    rows: f64,
}

pub(crate) fn orient(
    tree: &Tree,
    sets: &SetEstimates<'_, '_>,
    lanes: usize,
    planned: &HashMap<u64, usize>,
) -> Result<Tree, PlanError> {
    Ok(oriented(tree, sets, lanes, planned)?.tree)
}

fn oriented(
    tree: &Tree,
    sets: &SetEstimates<'_, '_>,
    mode_lanes: usize,
    planned: &HashMap<u64, usize>,
) -> Result<Side, PlanError> {
    let cluster = sets.cluster;
    let (a, b) = match tree {
        Tree::Relation(index) => {
            let root = sets.seed.nodes[cluster.relations[*index].root];
            let estimate = sets.planned.at(cluster.relations[*index].root);
            let fields = root
                .kind()
                .schema()
                .expect("a relation's schema")
                .fields
                .fields();
            let width = Estimator::row_width(fields, &estimate.columns)?;
            return Ok(Side {
                tree: tree.clone(),
                mask: 1 << index,
                bytes: bytes(estimate.rows, width),
                emitted: batch_count(root) as f64,
                rows: estimate.rows,
            });
        }
        Tree::Join(a, b) => (
            oriented(a, sets, mode_lanes, planned)?,
            oriented(b, sets, mode_lanes, planned)?,
        ),
    };
    let mask = a.mask | b.mask;
    let crossed = one_row_builder(cluster, a.mask, b.mask)?;
    let width = match crossed {
        Some(_) => 1,
        None => *planned
            .get(&(mask & !cluster.one_row_relations))
            .unwrap_or(&mode_lanes),
    };
    let fed_a = fed(&a, b.mask, width, sets);
    let fed_b = fed(&b, a.mask, width, sets);
    let builder = match crossed {
        Some(side) => Some(side),
        None => plan_builder(cluster, a.mask, b.mask)?,
    };
    let a_builds = match builder {
        Some(side) => side & a.mask != 0,
        None => whole(a.bytes * (1.0 + fed_b)) <= whole(b.bytes * (1.0 + fed_a)),
    };
    let (build, probe, fed_probe) = match a_builds {
        true => (a, b, fed_b),
        false => (b, a, fed_a),
    };
    Ok(Side {
        tree: Tree::Join(Box::new(build.tree), Box::new(probe.tree)),
        mask,
        bytes: sets.cost(mask)?,
        emitted: fed_probe,
        rows: sets.rows(mask)?,
    })
}

/// Where the join of `left` and `right` is a non-inner one, the relations its plan join built
/// on, its TES side the plan had build; else `None`. In a cluster holding a non-inner join
/// exactly one edge crosses each join.
fn plan_builder(cluster: &Cluster, left: u64, right: u64) -> Result<Option<u64>, PlanError> {
    if (cluster.edges.iter()).all(|edge| edge.kind == JoinType::Inner) {
        return Ok(None);
    }
    let edges = joining(&cluster.edges, left, right).unwrap_or_default();
    let [edge] = edges[..] else {
        return Err(PlanError::Invalid(format!(
            "{} edges cross the join of {left:#b} and {right:#b} in cluster MJ{}, which holds a \
             non-inner join: one is its whole predicate",
            edges.len(),
            cluster.id
        )));
    };
    Ok(match (edge.kind, edge.builds_left) {
        (JoinType::Inner, _) => None,
        (_, true) => Some(edge.left),
        (_, false) => Some(edge.right),
    })
}

/// Where only one-row edges cross the join of `left` and `right`, the side that builds: the one of
/// one-row relations alone, `left` where both or neither are; else `None`.
fn one_row_builder(cluster: &Cluster, left: u64, right: u64) -> Result<Option<u64>, PlanError> {
    let edges = joining(&cluster.edges, left, right).ok_or_else(|| {
        PlanError::Invalid(format!(
            "no edge joins {left:#b} and {right:#b} in cluster MJ{}",
            cluster.id
        ))
    })?;
    if !edges
        .iter()
        .all(|e| e.keys.is_empty() && e.residual.is_none())
    {
        return Ok(None);
    }
    let one_row = cluster.one_row_relations;
    Ok(Some(match right & !one_row == 0 && left & !one_row != 0 {
        true => right,
        false => left,
    }))
}

/// The batches `side` reaches a join on `lanes` lanes with: its own where it needs no shuffle,
/// else each cut once per lane, at most one a row. A join's output is taken to need one.
fn fed(side: &Side, other: u64, lanes: usize, sets: &SetEstimates<'_, '_>) -> f64 {
    let kept = match &side.tree {
        Tree::Relation(index) => {
            lanes == 1 || hashed_on_keys(*index, side.mask | other, lanes, sets)
        }
        Tree::Join(..) => lanes == 1,
    };
    match kept {
        true => side.emitted,
        false => (side.emitted * lanes as f64).min(side.rows.max(1.0)),
    }
}

/// Whether `relation` is already on `lanes` lanes hashed on its keys to the rest of `both`, as
/// sets of ordinals.
fn hashed_on_keys(relation: usize, both: u64, wanted: usize, sets: &SetEstimates<'_, '_>) -> bool {
    let cluster = sets.cluster;
    let root = sets.seed.nodes[cluster.relations[relation].root];
    let Some(hash) = hash_of(root) else {
        return false;
    };
    if lanes(root) != wanted {
        return false;
    }
    let mut keys: Vec<u32> = (cluster.edges.iter())
        .filter(|edge| !edge.keys.is_empty())
        .filter(|edge| {
            let span = edge.left | edge.right;
            span & !both == 0 && span & 1 << relation != 0
        })
        .flat_map(|edge| edge.keys.iter().flat_map(|(a, b)| [*a, *b]))
        .filter(|c| c.relation == relation)
        .map(|c| c.ordinal)
        .collect();
    keys.sort_unstable();
    keys.dedup();
    let mut hash = hash;
    hash.sort_unstable();
    hash.dedup();
    hash == keys
}

/// The lanes of each hash join the plan had, by the mask of the relations below it but the
/// one-row ones (`disassembly.py`, `planned_lanes`).
pub(crate) fn planned_lanes(cluster: &Cluster, seed: &Indexed<'_>) -> HashMap<u64, usize> {
    let mut found = HashMap::new();
    let roots: Vec<usize> = cluster.relations.iter().map(|r| r.root).collect();
    walk(
        &cluster.written,
        cluster.root,
        cluster,
        seed,
        &roots,
        &mut found,
    );
    found
}

fn walk(
    tree: &Tree,
    mut at: usize,
    cluster: &Cluster,
    seed: &Indexed<'_>,
    roots: &[usize],
    found: &mut HashMap<u64, usize>,
) {
    while !cluster.joins.contains(&at) && !roots.contains(&at) {
        at = seed.child(at, 0);
    }
    if let Tree::Join(build, probe) = tree {
        if let NodeRef::Join(_) = seed.node(at) {
            found.insert(
                tree_mask(tree) & !cluster.one_row_relations,
                lanes(seed.nodes[at]),
            );
        }
        walk(build, seed.child(at, 0), cluster, seed, roots, found);
        walk(probe, seed.child(at, 1), cluster, seed, roots, found);
    }
}

pub(crate) fn tree_mask(tree: &Tree) -> u64 {
    match tree {
        Tree::Relation(index) => 1 << index,
        Tree::Join(a, b) => tree_mask(a) | tree_mask(b),
    }
}
