//! What the order reads of a seed node: the hash it declares and the batches it emits.

use crate::plan::{BatchLayout, GpuNode, KeyDistribution, NodeRef, as_node_ref, lanes};

/// The hash a node declares, `None` where it declares none.
pub(crate) fn hash_of(node: &dyn GpuNode) -> Option<Vec<u32>> {
    let layout = node.kind().layout()?;
    match &layout.key_distribution {
        KeyDistribution::ByHash { hash_keys } => Some(hash_keys.clone()),
        KeyDistribution::NotSpecified => None,
    }
}

/// How many batches `node` emits over all its lanes (`join_order.py`, `batches`): one a lane
/// where it emits one, a load its mapping's, a join one per probe batch.
pub(crate) fn batch_count(node: &dyn GpuNode) -> usize {
    if crate::plan::batches(node) == BatchLayout::SingleBatch {
        return lanes(node);
    }
    let children = node.children();
    match as_node_ref(node) {
        NodeRef::LoadParquet(load) => load.partition_groups.iter().map(Vec::len).sum(),
        NodeRef::Filter(_) | NodeRef::Project(_) | NodeRef::MergePartitions(_) => {
            batch_count(children[0])
        }
        NodeRef::EmitPartitions(_) => batch_count(children[0]) * lanes(node),
        NodeRef::Join(_) | NodeRef::NestedLoopJoin(_) | NodeRef::CrossJoin(_) => {
            batch_count(children[1])
        }
        NodeRef::Union(_) | NodeRef::Interleave(_) => children.into_iter().map(batch_count).sum(),
        _ => lanes(node),
    }
}
