//! The ordered tree: the seed walked once in preorder, each reordered cluster disassembled over its
//! relations rebuilt first, every other node copied over its rebuilt children. A load keeps the
//! loader ordinal of the seed load it copies, its carried ordinal (design section 3.1, "Scan
//! identity").

use std::collections::{BTreeMap, HashMap};

use super::disassembly::disassemble;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Cluster, Clusters, LoaderOrdinals, Verdict};
use crate::plan::{GpuNode, NodeRef, PlanError, as_node_ref, rebuild};

/// The seed with every reordered cluster disassembled, and its carried ordinals; `None` where no
/// cluster is reordered.
pub(crate) fn rebuilt(
    seed: &Indexed<'_>,
    clusters: &Clusters,
    lanes: usize,
) -> Result<Option<(Box<dyn GpuNode>, LoaderOrdinals)>, PlanError> {
    let reordered: HashMap<usize, &Cluster> = (clusters.clusters.iter())
        .filter(|c| c.verdict() == Some(Verdict::Reordered))
        .map(|c| (c.root, c))
        .collect();
    if reordered.is_empty() {
        return Ok(None);
    }
    let (tree, loads) = Rebuild {
        seed,
        reordered,
        lanes,
    }
    .at(0)?;
    let mut found = Vec::new();
    preorder_loads(tree.as_ref(), &mut 0, &mut found);
    Ok(Some((tree, carried(found, loads)?)))
}

/// Each load of a rebuilt tree, by its preorder index in `found`, given the seed ordinal in
/// `loads` at the same place: an error where the two counts differ, since a load would go
/// unnamed.
pub(crate) fn carried(found: Vec<usize>, loads: Vec<usize>) -> Result<LoaderOrdinals, PlanError> {
    if found.len() != loads.len() {
        return Err(PlanError::Invalid(format!(
            "the rebuilt tree has {} loads and {} carried ordinals",
            found.len(),
            loads.len()
        )));
    }
    Ok(LoaderOrdinals(
        found.into_iter().zip(loads).collect::<BTreeMap<_, _>>(),
    ))
}

struct Rebuild<'a, 's> {
    seed: &'a Indexed<'s>,
    reordered: HashMap<usize, &'a Cluster>,
    lanes: usize,
}

impl Rebuild<'_, '_> {
    fn at(&self, at: usize) -> Result<(Box<dyn GpuNode>, Vec<usize>), PlanError> {
        if let Some(cluster) = self.reordered.get(&at) {
            let relations = (cluster.relations.iter())
                .map(|relation| self.at(relation.root))
                .collect::<Result<Vec<_>, _>>()?;
            let chosen = &cluster
                .chosen
                .as_ref()
                .expect("a reordered cluster is ordered")
                .tree;
            let part = disassemble(cluster, chosen, self.seed, relations, self.lanes)?;
            return Ok((part.node, part.loads));
        }
        let mut loads: Vec<usize> = self.seed.loaders[at].into_iter().collect();
        let mut children = Vec::new();
        for &child in &self.seed.children[at] {
            let (node, below) = self.at(child)?;
            loads.extend(below);
            children.push(node);
        }
        Ok((rebuild(self.seed.nodes[at], children), loads))
    }
}

/// Each load's preorder index, in preorder.
fn preorder_loads(node: &dyn GpuNode, at: &mut usize, into: &mut Vec<usize>) {
    if let NodeRef::LoadParquet(_) = as_node_ref(node) {
        into.push(*at);
    }
    *at += 1;
    for child in node.children() {
        preorder_loads(child, at, into);
    }
}
