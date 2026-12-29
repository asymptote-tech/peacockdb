//! A tree as the finder and the order address it: each node by its index in a preorder walk,
//! children left to right, which is the index `Estimator::at` reads.

use crate::plan::{GpuNode, NodeRef, as_node_ref};

pub(crate) struct Indexed<'t> {
    pub(crate) nodes: Vec<&'t dyn GpuNode>,
    pub(crate) children: Vec<Vec<usize>>,
    /// One past the last node of each node's subtree.
    pub(crate) ends: Vec<usize>,
    /// Each load's loader ordinal: its place among the tree's loads.
    pub(crate) loaders: Vec<Option<usize>>,
}

impl<'t> Indexed<'t> {
    pub(crate) fn of(tree: &'t dyn GpuNode) -> Self {
        let mut indexed = Indexed {
            nodes: Vec::new(),
            children: Vec::new(),
            ends: Vec::new(),
            loaders: Vec::new(),
        };
        indexed.visit(tree, &mut 0);
        indexed
    }

    fn visit(&mut self, node: &'t dyn GpuNode, loads: &mut usize) -> usize {
        let at = self.nodes.len();
        self.nodes.push(node);
        self.children.push(Vec::new());
        self.ends.push(at);
        let loader = matches!(as_node_ref(node), NodeRef::LoadParquet(_)).then(|| {
            *loads += 1;
            *loads - 1
        });
        self.loaders.push(loader);
        for child in node.children() {
            let index = self.visit(child, loads);
            self.children[at].push(index);
        }
        self.ends[at] = self.nodes.len();
        at
    }

    pub(crate) fn node(&self, at: usize) -> NodeRef<'t> {
        as_node_ref(self.nodes[at])
    }

    pub(crate) fn child(&self, at: usize, slot: usize) -> usize {
        self.children[at][slot]
    }

    /// The node's output columns.
    pub(crate) fn width(&self, at: usize) -> usize {
        (self.nodes[at].kind().schema()).map_or(0, |schema| schema.fields.fields().len())
    }

    /// The lowest loader ordinal under `at`, `None` where it holds no load.
    pub(crate) fn lowest_loader(&self, at: usize) -> Option<usize> {
        (at..self.ends[at]).find_map(|index| self.loaders[index])
    }
}
