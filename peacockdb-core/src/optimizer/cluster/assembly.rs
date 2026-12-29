//! The finder: every cluster of a tree, each assembled at its topmost join
//! (`scripts/exec_model/optimizer/multijoin.py`, `clusters`, `assemble` and `_Assembly`). A hash
//! join's sides are read through `plan::unwire` and then by the prototype's rules; each key,
//! residual column and output column is lifted to the relation column it is.

use std::collections::{BTreeSet, HashMap};

use datafusion::common::JoinType;

use super::conflicts::{Operator, eligibility, logical};
use super::names::relation_name;
use super::read::{at_most_one_row, is_admitted, is_null_key_filter, keys_dropping_nulls};
use super::read::{named_columns, null_key_columns, read_through};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Cluster, Clusters, Edge, RelColumn, Relation, Residual, Tree};
use crate::plan::unwire;
use crate::plan::{GpuHashJoin, JoinSide, KeyDistribution, NodeRef, PlanError, emitted_sides};

/// A mask holds one bit per relation.
const MOST_RELATIONS: usize = u64::BITS as usize;

/// Each stack entry carries whether a node above reads its hash (`multijoin.py`, `clusters`): at
/// the root, where the root declares one, since what consumes the plan reads it.
pub(crate) fn found(tree: &dyn crate::plan::GpuNode) -> Result<Clusters, PlanError> {
    let ix = Indexed::of(tree);
    let mut assembled: Vec<Assembled> = Vec::new();
    let mut stack = vec![(0, declared_hash(&ix, 0).is_some())];
    while let Some((at, hash_read)) = stack.pop() {
        let cluster = match is_admitted(&ix, at) {
            true => assemble(&ix, at)?,
            false => None,
        };
        match cluster {
            Some(mut cluster) => {
                cluster.hash_read_above = hash_read;
                let relations = (cluster.relations.iter().enumerate().rev())
                    .map(|(index, &root)| (root, is_hash_joined_on(&ix, &cluster, index)));
                stack.extend(relations);
                assembled.push(cluster);
            }
            None => {
                let read = reads_hash(&ix, at, hash_read);
                stack.extend(ix.children[at].iter().rev().map(|&child| (child, read)));
            }
        }
    }
    let mut ids = vec![None; ix.nodes.len()];
    for (number, cluster) in assembled.iter().enumerate() {
        for &join in &cluster.joins {
            ids[join] = Some(number + 1);
        }
    }
    let clusters = (assembled.into_iter().enumerate())
        .map(|(number, cluster)| cluster.named(&ix, number + 1, &ids))
        .collect();
    Ok(Clusters { clusters })
}

/// A cluster before its relations are named.
struct Assembled {
    root: usize,
    joins: Vec<usize>,
    relations: Vec<usize>,
    edges: Vec<Edge>,
    output: Vec<RelColumn>,
    nullable_keys: BTreeSet<RelColumn>,
    one_row_relations: u64,
    written: Tree,
    hash_read_above: bool,
}

/// The hash the node at `at` declares, `None` where it declares none.
fn declared_hash(ix: &Indexed, at: usize) -> Option<Vec<u32>> {
    match &ix.nodes[at].kind().layout()?.key_distribution {
        KeyDistribution::ByHash { hash_keys } => Some(hash_keys.clone()),
        KeyDistribution::NotSpecified => None,
    }
}

/// Whether a rebuilt join may take relation `index` as hashed on its keys without a shuffle: the
/// hash it declares is on columns among its keys. Keys covering the hash need not be the keys a
/// join takes, so this can shuffle more than needed; over the corpus it adds no shuffle beyond
/// those q10, q35, q56 and q60 get from a join or final aggregate above (`_hash_joined_on`).
fn is_hash_joined_on(ix: &Indexed, cluster: &Assembled, index: usize) -> bool {
    let Some(hash) = declared_hash(ix, cluster.relations[index]) else {
        return false;
    };
    let keys: BTreeSet<u32> = (cluster.edges.iter())
        .flat_map(|edge| edge.keys.iter().flat_map(|(a, b)| [*a, *b]))
        .filter(|column| column.relation == index)
        .map(|column| column.ordinal)
        .collect();
    hash.iter().all(|column| keys.contains(column))
}

/// Whether the hash of the children of the node at `at` is read by it or, through it, a node
/// above: a hash join co-locates its sides and a final aggregate its groups; an exchange reads
/// none, and any other node passes on what is above it (`_reads_hash`).
fn reads_hash(ix: &Indexed, at: usize, above: bool) -> bool {
    match ix.node(at) {
        NodeRef::EmitPartitions(_)
        | NodeRef::MergePartitions(_)
        | NodeRef::MergeSortedPartitions(_)
        | NodeRef::Unload(_) => false,
        NodeRef::Join(_) => true,
        NodeRef::Aggregate(aggregate) if aggregate.body.finalize.is_some() => true,
        NodeRef::AggregateBatches(aggregate) if aggregate.body.finalize.is_some() => true,
        _ => above,
    }
}

impl Assembled {
    fn named(self, ix: &Indexed, id: usize, ids: &[Option<usize>]) -> Cluster {
        let relations = (self.relations.iter())
            .map(|&root| Relation {
                root,
                ordinal: ix.lowest_loader(root),
                name: relation_name(ix, root, ids),
            })
            .collect();
        let filters = (self.relations.iter())
            .flat_map(|&root| root..ix.ends[root])
            .filter_map(|at| match ix.node(at) {
                NodeRef::Filter(filter) => {
                    Some((ix.child(at, 0), named_columns(&filter.predicate)))
                }
                _ => None,
            })
            .collect();
        Cluster {
            id,
            root: self.root,
            joins: self.joins,
            relations,
            edges: self.edges,
            output: self.output,
            nullable_keys: self.nullable_keys,
            one_row_relations: self.one_row_relations,
            written: self.written,
            lack: None,
            condition: None,
            hash_read_above: self.hash_read_above,
            asked: Vec::new(),
            chosen: None,
            filters,
        }
    }
}

/// The cluster whose topmost join is `root`, `None` where it holds no hash join. Beside a
/// non-inner join every one-row cross join is a wall, and so is one whose one-row relation a key
/// or a residual reads (`assemble`).
fn assemble(ix: &Indexed, root: usize) -> Result<Option<Assembled>, PlanError> {
    let first = Assembly::collected(ix, root, BTreeSet::new())?;
    let walls: BTreeSet<usize> = match first.holds_non_inner() {
        true => first.crossing.iter().map(|&(_, cross)| cross).collect(),
        false => first.crossings_an_edge_reads(),
    };
    let assembly = match walls.is_empty() {
        true => first,
        false => Assembly::collected(ix, root, walls)?,
    };
    let holds_hash_join = (assembly.joins.iter()).any(|&j| matches!(ix.node(j), NodeRef::Join(_)));
    Ok(holds_hash_join.then(|| assembly.finished()))
}

struct Assembly<'a, 't> {
    ix: &'a Indexed<'t>,
    root: usize,
    /// The cross joins the cluster walls at whatever their sides.
    walls: BTreeSet<usize>,
    /// Each one-row relation's mask, and the cross join that took it in.
    crossing: Vec<(u64, usize)>,
    relations: Vec<usize>,
    index: HashMap<usize, usize>,
    edges: Vec<Edge>,
    joins: Vec<usize>,
    /// Each hash join, bottom up, as conflict detection reads it, and as one whole edge.
    operators: Vec<(Operator, Edge)>,
    nullable: BTreeSet<RelColumn>,
    one_row: u64,
}

impl<'a, 't> Assembly<'a, 't> {
    fn collected(
        ix: &'a Indexed<'t>,
        root: usize,
        walls: BTreeSet<usize>,
    ) -> Result<Self, PlanError> {
        let mut assembly = Assembly {
            ix,
            root,
            walls,
            crossing: Vec::new(),
            relations: Vec::new(),
            index: HashMap::new(),
            edges: Vec::new(),
            joins: Vec::new(),
            operators: Vec::new(),
            nullable: BTreeSet::new(),
            one_row: 0,
        };
        assembly.collect(root, Vec::new())?;
        Ok(assembly)
    }

    fn holds_non_inner(&self) -> bool {
        (self.operators.iter()).any(|(operator, _)| operator.kind != JoinType::Inner)
    }

    /// The relations under `at`, as a mask. `dropped`: `at`'s columns that key the join above on
    /// a side whose NULL keys match nothing.
    fn collect(&mut self, at: usize, dropped: Vec<u32>) -> Result<u64, PlanError> {
        let (at, filtered) = read_through(self.ix, at, dropped);
        if filtered {
            let found = self.collect(self.ix.child(at, 0), Vec::new())?;
            self.null_keys_at(at, &null_key_columns(self.ix.nodes[at]).unwrap_or_default());
            return Ok(found);
        }
        match self.ix.node(at) {
            NodeRef::CrossJoin(_) if !self.walls.contains(&at) && is_admitted(self.ix, at) => {
                self.crossed(at)
            }
            NodeRef::Join(join) if is_admitted(self.ix, at) => self.joined(at, join),
            _ => self.relation(at),
        }
    }

    fn null_keys_at(&mut self, at: usize, tested: &[u32]) {
        for &key in tested {
            let lifted = self.lift(at, key);
            self.nullable.insert(lifted);
        }
    }

    /// A hash join's relations: each side unwired, then read by the prototype's rules. Where the
    /// side's emit came off and the filter below it stayed, the prototype's looser test on that
    /// filter decides, with the shuffle's keys as the hash.
    fn joined(&mut self, at: usize, join: &GpuHashJoin) -> Result<u64, PlanError> {
        self.joins.push(at);
        let unwired = unwire(join);
        let dropped = keys_dropping_nulls(join);
        let mut masks = [0; 2];
        for side in 0..2 {
            let bare = self.ix.child(at, side) + unwired.taken[side];
            let loose = (unwired.shuffles[side].as_ref()).is_some_and(|shuffle| {
                is_null_key_filter(self.ix, bare, &shuffle.keys, &dropped[side])
            });
            masks[side] = if !unwired.null_keys[side].is_empty() {
                let found = self.collect(bare, Vec::new())?;
                self.null_keys_at(bare, &unwired.null_keys[side]);
                found
            } else if loose {
                let found = self.collect(self.ix.child(bare, 0), Vec::new())?;
                self.null_keys_at(
                    bare,
                    &null_key_columns(self.ix.nodes[bare]).unwrap_or_default(),
                );
                found
            } else {
                self.collect(bare, dropped[side].clone())?
            };
        }
        let edges = self.edges_of(at, join);
        self.edges.extend(edges.iter().cloned());
        let operator = operator(join, masks, &edges);
        self.operators.push(operator);
        Ok(masks[0] | masks[1])
    }

    /// A one-row cross join's relations: each side of at most one row whole, the other collected
    /// as a hash join's side is.
    fn crossed(&mut self, at: usize) -> Result<u64, PlanError> {
        self.joins.push(at);
        let mut found = 0;
        for child in self.ix.children[at].clone() {
            if at_most_one_row(self.ix, child) {
                let relation = self.relation(child)?;
                self.one_row |= relation;
                self.crossing.push((relation, at));
                found |= relation;
            } else {
                found |= self.collect(child, Vec::new())?;
            }
        }
        Ok(found)
    }

    fn relation(&mut self, at: usize) -> Result<u64, PlanError> {
        if self.relations.len() == MOST_RELATIONS {
            return Err(PlanError::Unsupported(format!(
                "the join cluster at node {} holds more than {MOST_RELATIONS} relations, more \
                 than a mask of them holds",
                self.root
            )));
        }
        self.index.insert(at, self.relations.len());
        self.relations.push(at);
        Ok(1 << (self.relations.len() - 1))
    }

    /// The cross joins that took in a one-row relation a key or a residual reads.
    fn crossings_an_edge_reads(&self) -> BTreeSet<usize> {
        let mut read = 0u64;
        for edge in &self.edges {
            for (left, right) in &edge.keys {
                read |= 1 << left.relation | 1 << right.relation;
            }
            for (column, _) in edge.residual.iter().flat_map(|r| &r.columns) {
                read |= 1 << column.relation;
            }
        }
        (self.crossing.iter())
            .filter(|(relation, _)| relation & read != 0)
            .map(|&(_, cross)| cross)
            .collect()
    }

    /// Output `ordinal` of `at`, a node of this cluster, as the relation column it is.
    fn lift(&self, mut at: usize, mut ordinal: u32) -> RelColumn {
        loop {
            if let Some(&relation) = self.index.get(&at) {
                return RelColumn { relation, ordinal };
            }
            let node = self.ix.node(at);
            (at, ordinal) = match node {
                NodeRef::Project(project) => match &project.exprs[ordinal as usize].expr {
                    crate::plan::Expr::Column(column) => (self.ix.child(at, 0), column.index),
                    other => unreachable!("a project inside a cluster picks columns: {other:?}"),
                },
                NodeRef::Join(join) => {
                    self.through_join(at, join.join_type, join.projection.as_ref(), ordinal)
                }
                NodeRef::CrossJoin(cross) => {
                    self.through_join(at, JoinType::Inner, cross.projection.as_ref(), ordinal)
                }
                // Wiring and the null-key filter keep each column at its place.
                _ => (self.ix.child(at, 0), ordinal),
            };
        }
    }

    fn through_join(
        &self,
        at: usize,
        join_type: JoinType,
        projection: Option<&Vec<u32>>,
        ordinal: u32,
    ) -> (usize, u32) {
        let ordinal = projection.map_or(ordinal, |kept| kept[ordinal as usize]);
        let (build, probe) = (self.ix.child(at, 0), self.ix.child(at, 1));
        let width = self.ix.width(build) as u32;
        match emitted_sides(join_type) {
            (true, true) if ordinal >= width => (probe, ordinal - width),
            (true, _) => (build, ordinal),
            (false, _) => (probe, ordinal),
        }
    }

    /// One edge per pair of relations the keys join, in the order first keyed, and one for the
    /// residual over the relations it reads.
    fn edges_of(&self, at: usize, join: &GpuHashJoin) -> Vec<Edge> {
        let (build, probe) = (self.ix.child(at, 0), self.ix.child(at, 1));
        let mut by_pair: Vec<((usize, usize), Vec<(RelColumn, RelColumn)>)> = Vec::new();
        for &(key_build, key_probe) in &join.keys {
            let pair = (self.lift(build, key_build), self.lift(probe, key_probe));
            let relations = (pair.0.relation, pair.1.relation);
            match by_pair.iter_mut().find(|(at, _)| *at == relations) {
                Some((_, keys)) => keys.push(pair),
                None => by_pair.push((relations, vec![pair])),
            }
        }
        let mut edges: Vec<Edge> = (by_pair.into_iter())
            .map(|((left, right), keys)| Edge {
                keys,
                null_equals_null: join.null_equals_null,
                ..between(1 << left, 1 << right)
            })
            .collect();
        if let Some(filter) = &join.filter {
            let mut sides = [0u64; 2];
            let columns: Vec<(RelColumn, JoinSide)> = (join.filter_columns.iter())
                .map(|column| {
                    let (side, slot) = match column.side {
                        JoinSide::Build => (build, 0),
                        JoinSide::Probe => (probe, 1),
                    };
                    let lifted = self.lift(side, column.index);
                    sides[slot] |= 1 << lifted.relation;
                    (lifted, column.side)
                })
                .collect();
            edges.push(Edge {
                residual: Some(Residual {
                    filter: filter.clone(),
                    columns,
                }),
                ..between(sides[0], sides[1])
            });
        }
        edges
    }

    fn finished(self) -> Assembled {
        let output = (0..self.ix.width(self.root) as u32)
            .map(|ordinal| self.lift(self.root, ordinal))
            .collect();
        // One edge per join: a set S holds at most |S| − 1 of them, so each pair DPhyp joins has
        // exactly one edge across it, its sides unsplit.
        let mut edges = match self.holds_non_inner() {
            false => self.edges.clone(),
            true => {
                let operators: Vec<Operator> = self.operators.iter().map(|(o, _)| *o).collect();
                let tes = eligibility(&operators);
                (self.operators.iter().zip(tes))
                    .map(|((_, whole), (left, right))| Edge {
                        left,
                        right,
                        ..whole.clone()
                    })
                    .collect()
            }
        };
        edges.extend(self.one_row_edges());
        Assembled {
            root: self.root,
            written: self.tree(self.root),
            joins: self.joins,
            relations: self.relations,
            edges,
            output,
            nullable_keys: self.nullable,
            one_row_relations: self.one_row,
            hash_read_above: false,
        }
    }

    /// An edge from each one-row relation to every other relation, one per pair of them.
    fn one_row_edges(&self) -> Vec<Edge> {
        let count = self.relations.len();
        let one_row: Vec<usize> = (0..count).filter(|r| self.one_row >> r & 1 == 1).collect();
        let mut edges = Vec::new();
        for &r in &one_row {
            for o in (0..count).filter(|&o| o != r && !(one_row.contains(&o) && o < r)) {
                edges.push(between(1 << r, 1 << o));
            }
        }
        edges
    }

    /// The order the plan has, from `at` down.
    fn tree(&self, mut at: usize) -> Tree {
        loop {
            if let Some(&relation) = self.index.get(&at) {
                return Tree::Relation(relation);
            }
            if self.joins.contains(&at) {
                let side = |slot| Box::new(self.tree(self.ix.child(at, slot)));
                return Tree::Join(side(0), side(1));
            }
            at = self.ix.child(at, 0);
        }
    }
}

/// An inner edge between `left` and `right` with no keys and no residual.
pub(crate) fn between(left: u64, right: u64) -> Edge {
    Edge {
        left,
        right,
        keys: Vec::new(),
        null_equals_null: false,
        residual: None,
        kind: JoinType::Inner,
        builds_left: true,
    }
}

/// `join` as conflict detection reads it, over its plan sides' relations `masks`, and as one edge,
/// the logical left first: all its keys and its residual.
fn operator(join: &GpuHashJoin, masks: [u64; 2], edges: &[Edge]) -> (Operator, Edge) {
    let (kind, swapped) = logical(join.join_type);
    let mut reads = [0u64; 2];
    let mut keys = Vec::new();
    let mut residual = None;
    for edge in edges {
        reads[0] |= edge.left;
        reads[1] |= edge.right;
        keys.extend(edge.keys.iter().copied());
        if edge.residual.is_some() {
            residual = edge.residual.clone();
        }
    }
    let strong = residual.is_none() && !join.null_equals_null;
    let [mut left, mut right] = masks;
    if swapped {
        (left, right) = (right, left);
        reads.reverse();
        keys = keys.into_iter().map(|(a, b)| (b, a)).collect();
    }
    let whole = Edge {
        left,
        right,
        keys,
        null_equals_null: join.null_equals_null,
        residual,
        kind,
        builds_left: !swapped,
    };
    let operator = Operator {
        kind,
        left,
        right,
        reads_left: reads[0],
        reads_right: reads[1],
        strong,
    };
    (operator, whole)
}
