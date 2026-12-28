//! A relation's name as stage F prints it (`scripts/exec_model/optimizer/names.py`,
//! `relation_name`): its table, a cluster under it by its id, an aggregate as `agg(…)`, a join
//! outside every cluster written out, and ` (f)` where a filter other than the null-key filter lies
//! on the way down.

use datafusion::common::JoinType;

use super::conflicts::logical;
use super::read::{keys_dropping_nulls, read_through};
use crate::optimizer::indexed::Indexed;
use crate::plan::NodeRef;

/// A name, and whether it is a join written out: a probe side writes one in parentheses.
struct Words {
    text: String,
    joined: bool,
}

/// The name of the relation rooted at `at`; `ids` gives each node of a cluster its id.
pub(crate) fn relation_name(ix: &Indexed, at: usize, ids: &[Option<usize>]) -> String {
    words(ix, at, ids, false, &[]).text
}

/// `at` named, read through nodes that emit their input's rows and, `in_aggregate`, through the
/// partial aggregate under a final one. `dropped`: the keys a join above drops NULLs of, whose
/// null-key filter is no filter here.
fn words(
    ix: &Indexed,
    at: usize,
    ids: &[Option<usize>],
    in_aggregate: bool,
    dropped: &[u32],
) -> Words {
    let wiring = match dropped.is_empty() {
        true => None,
        false => Some(read_through(ix, at, dropped.to_vec())).filter(|(_, f)| *f),
    };
    let (mut node, mut filtered) = (at, false);
    while is_through(&ix.node(node)) || in_aggregate && is_aggregate(&ix.node(node)) {
        let is_filter = matches!(ix.node(node), NodeRef::Filter(_));
        filtered |= is_filter && wiring.is_none_or(|(filter, _)| filter != node);
        node = ix.child(node, 0);
    }
    let words = bare(ix, node, ids);
    match (filtered, words.joined) {
        (false, _) => words,
        (true, true) => Words {
            text: format!("({}) (f)", words.text),
            joined: false,
        },
        (true, false) => Words {
            text: format!("{} (f)", words.text),
            joined: false,
        },
    }
}

fn is_through(node: &NodeRef) -> bool {
    matches!(
        node,
        NodeRef::Filter(_)
            | NodeRef::Project(_)
            | NodeRef::CoalesceAllBatches(_)
            | NodeRef::EmitPartitions(_)
            | NodeRef::MergePartitions(_)
            | NodeRef::MergeSortedPartitions(_)
            | NodeRef::Sort(_)
            | NodeRef::AccumulateBatchesAndSort(_)
    )
}

fn is_aggregate(node: &NodeRef) -> bool {
    matches!(node, NodeRef::Aggregate(_) | NodeRef::AggregateBatches(_))
}

fn bare(ix: &Indexed, at: usize, ids: &[Option<usize>]) -> Words {
    let node = ix.node(at);
    if let NodeRef::LoadParquet(load) = node {
        return plain(load.table.clone());
    }
    if let Some(id) = ids[at] {
        return plain(format!("MJ{id}"));
    }
    let side = |slot: usize, dropped: &[u32]| words(ix, ix.child(at, slot), ids, false, dropped);
    match node {
        NodeRef::Join(join) => {
            let [build, probe] = keys_dropping_nulls(join);
            joined(Some(join.join_type), side(0, &build), side(1, &probe))
        }
        NodeRef::NestedLoopJoin(join) => joined(Some(join.join_type), side(0, &[]), side(1, &[])),
        NodeRef::CrossJoin(_) => joined(None, side(0, &[]), side(1, &[])),
        NodeRef::Aggregate(_) | NodeRef::AggregateBatches(_) => {
            let read = words(ix, ix.child(at, 0), ids, true, &[]);
            plain(format!("agg({})", read.text))
        }
        _ => {
            let kind = match node {
                NodeRef::Union(_) | NodeRef::Interleave(_) => "union".to_string(),
                _ => (ix.nodes[at].name().strip_prefix("Gpu"))
                    .unwrap_or(ix.nodes[at].name())
                    .to_lowercase(),
            };
            let children: Vec<String> = (ix.children[at].iter())
                .map(|&child| words(ix, child, ids, false, &[]).text)
                .collect();
            plain(format!("{kind}({})", children.join(", ")))
        }
    }
}

fn plain(text: String) -> Words {
    Words {
        text,
        joined: false,
    }
}

/// The build in brackets and a joined probe in parentheses, the side a `Right…` join keeps
/// written first; `None` is a cross join.
fn joined(join_type: Option<JoinType>, build: Words, probe: Words) -> Words {
    let built = format!("[{}]", build.text);
    let probed = match probe.joined {
        true => format!("({})", probe.text),
        false => probe.text,
    };
    let text = match join_type {
        None => format!("{built} cross join {probed}"),
        Some(join_type) => {
            let (kind, probe_first) = logical(join_type);
            let word = match kind {
                JoinType::Inner => "join",
                JoinType::Full => "full join",
                JoinType::Left => "left join",
                JoinType::LeftSemi => "semi join",
                JoinType::LeftAnti => "anti join",
                // LeftMark, and a type DataFusion adds later.
                _ => "mark join",
            };
            match probe_first {
                true => format!("{probed} {word} {built}"),
                false => format!("{built} {word} {probed}"),
            }
        }
    };
    Words { text, joined: true }
}
