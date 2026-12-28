//! What DPhyp is asked of a set of a cluster's relations (`join_order.py`, `SetEstimates`): its
//! one estimate, from one canonical split however DPhyp reached it, and its cost, the C_out term
//! of its rows times the width of what the joins above and the cluster's output need of it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use datafusion::arrow::datatypes::FieldRef;
use datafusion::common::JoinType;

use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Cluster, Edge, Estimate, Estimator, RelColumn, joining, whole};
use crate::plan::PlanError;

/// DuckDB's default share of the rows a residual keeps.
const RESIDUAL: f64 = 0.2;

/// A set's estimate, and where each relation column sits among its columns.
type Made = (Estimate, HashMap<RelColumn, usize>);

pub(crate) struct SetEstimates<'a, 'e> {
    pub(crate) cluster: &'a Cluster,
    pub(crate) seed: &'a Indexed<'a>,
    pub(crate) planned: &'a Estimator<'e>,
    sets: RefCell<HashMap<u64, Made>>,
    splits: RefCell<HashMap<u64, Option<(u64, u64)>>>,
    /// The `equi_join` calls made, which the planning budget counts.
    pub(crate) calls: Cell<u64>,
}

impl<'a, 'e> SetEstimates<'a, 'e> {
    pub(crate) fn new(
        cluster: &'a Cluster,
        seed: &'a Indexed<'a>,
        planned: &'a Estimator<'e>,
    ) -> Self {
        SetEstimates {
            cluster,
            seed,
            planned,
            sets: RefCell::new(HashMap::new()),
            splits: RefCell::new(HashMap::new()),
            calls: Cell::new(0),
        }
    }

    pub(crate) fn rows(&self, mask: u64) -> Result<f64, PlanError> {
        self.estimate(mask)?;
        Ok(self.sets.borrow()[&mask].0.rows)
    }

    /// C_out in bytes of the join that makes `mask`: infinite where its relations but the one-row
    /// ones are more than one and the key edges among them do not connect them. The set is
    /// estimated first, so an infinite one still asks rule 3 its keys.
    pub(crate) fn cost(&self, mask: u64) -> Result<f64, PlanError> {
        self.estimate(mask)?;
        let larger = mask & !self.cluster.one_row_relations;
        if larger & larger.wrapping_sub(1) != 0 && !self.is_connected(larger, true) {
            return Ok(f64::INFINITY);
        }
        let sets = self.sets.borrow();
        let (estimate, at) = &sets[&mask];
        let needed = self.needed(mask);
        let fields: Vec<FieldRef> = needed.iter().map(|c| self.field(*c)).collect();
        let columns: Vec<_> = (needed.iter())
            .map(|c| estimate.columns[at[c]].clone())
            .collect();
        let width = Estimator::row_width(&fields, &columns)?;
        Ok(bytes(estimate.rows, width))
    }

    /// The field a relation column is in its relation root's schema.
    pub(crate) fn field(&self, column: RelColumn) -> FieldRef {
        let root = self.seed.nodes[self.cluster.relations[column.relation].root];
        let schema = root
            .kind()
            .schema()
            .expect("a relation declares its schema");
        schema.fields.fields()[column.ordinal as usize].clone()
    }

    /// What the joins above `mask` and the cluster's output read of it: the output's columns in
    /// it first, then each crossing edge's keys and residual columns in it, each once.
    pub(crate) fn needed(&self, mask: u64) -> Vec<RelColumn> {
        let inside = |c: &RelColumn| 1 << c.relation & mask != 0;
        let mut found: Vec<RelColumn> =
            self.cluster.output.iter().copied().filter(inside).collect();
        for edge in &self.cluster.edges {
            let span = edge.left | edge.right;
            if span & mask == 0 || span & !mask == 0 {
                continue;
            }
            let keys = edge.keys.iter().flat_map(|(a, b)| [*a, *b]);
            let residual = edge.residual.iter().flat_map(|r| r.read_order());
            found.extend(keys.chain(residual).filter(inside));
        }
        let mut seen = std::collections::HashSet::new();
        found.retain(|c| seen.insert(*c));
        found
    }

    fn estimate(&self, mask: u64) -> Result<(), PlanError> {
        if self.sets.borrow().contains_key(&mask) {
            return Ok(());
        }
        let made = if mask & mask.wrapping_sub(1) == 0 {
            self.leaf(mask)
        } else if !self.holds_non_inner() {
            self.joined(mask)?
        } else {
            match self.split(mask) {
                Some((rest, part)) => self.applied(rest, part)?,
                None => {
                    return Err(PlanError::Invalid(format!(
                        "no join of cluster MJ{} makes the set {mask:#b} DPhyp asked for",
                        self.cluster.id
                    )));
                }
            }
        };
        self.sets.borrow_mut().insert(mask, made);
        Ok(())
    }

    pub(crate) fn holds_non_inner(&self) -> bool {
        (self.cluster.edges.iter()).any(|edge| edge.kind != JoinType::Inner)
    }

    fn leaf(&self, mask: u64) -> Made {
        let index = mask.trailing_zeros() as usize;
        let estimate = self.planned.at(self.cluster.relations[index].root).clone();
        let at = (0..estimate.columns.len())
            .map(|k| {
                (
                    RelColumn {
                        relation: index,
                        ordinal: k as u32,
                    },
                    k,
                )
            })
            .collect();
        (estimate, at)
    }

    /// An inner set: one relation peeled and joined back, a one-row one first, each from the
    /// highest, the first whose removal leaves the rest connected by any edge.
    fn joined(&self, mask: u64) -> Result<Made, PlanError> {
        let held: Vec<usize> = (0..64).rev().filter(|r| mask >> r & 1 == 1).collect();
        let one_row = (held.iter()).filter(|&&r| self.cluster.one_row_relations >> r & 1 == 1);
        let last = (one_row.chain(held.iter()))
            .copied()
            .find(|&r| self.is_connected(mask & !(1 << r), false))
            .ok_or_else(|| self.unconnected(mask))?;
        let (rest, alone) = (mask & !(1 << last), 1 << last);
        self.estimate(rest)?;
        self.estimate(alone)?;
        let sets = self.sets.borrow();
        let ((left, left_at), (right, right_at)) = (&sets[&rest], &sets[&alone]);
        let mut pairs = Vec::new();
        let mut residual = 1.0;
        for edge in &self.cluster.edges {
            let span = edge.left | edge.right;
            if span & !mask != 0 || span & rest == 0 || span & alone == 0 {
                continue;
            }
            if edge.residual.is_some() {
                residual *= RESIDUAL;
            }
            pairs.extend(keyed(edge, rest, left_at, right_at));
        }
        self.calls.set(self.calls.get() + 1);
        let joined = self.planned.equi_join(left, right, &pairs, residual);
        let mut at = left_at.clone();
        at.extend(right_at.iter().map(|(c, k)| (*c, k + left.columns.len())));
        let columns = (joined.build.columns.into_iter())
            .chain(joined.probe.columns)
            .map(Some)
            .collect();
        Ok((Estimator::shaped(joined.rows, columns), at))
    }

    /// The two sets `mask` is estimated as the join of, in a cluster holding a non-inner join:
    /// its highest relation whose removal leaves a made set the edges join, or failing one the
    /// first two such sets in falling submask order, the first holding the lowest relation.
    pub(crate) fn split(&self, mask: u64) -> Option<(u64, u64)> {
        if let Some(found) = self.splits.borrow().get(&mask) {
            return *found;
        }
        let found = self.splitting(mask);
        self.splits.borrow_mut().insert(mask, found);
        found
    }

    fn splitting(&self, mask: u64) -> Option<(u64, u64)> {
        let edges = &self.cluster.edges;
        for r in (0..64).rev().filter(|r| mask >> r & 1 == 1) {
            let rest = mask & !(1 << r);
            if self.is_made(rest) && joining(edges, rest, 1 << r).is_some() {
                return Some((rest, 1 << r));
            }
        }
        let lowest = mask & mask.wrapping_neg();
        let mut part = mask.wrapping_sub(1) & mask;
        while part != 0 {
            let rest = mask & !part;
            if part & lowest != 0
                && self.is_made(part)
                && self.is_made(rest)
                && joining(edges, part, rest).is_some()
            {
                return Some((part, rest));
            }
            part = part.wrapping_sub(1) & mask;
        }
        None
    }

    fn is_made(&self, mask: u64) -> bool {
        mask & mask.wrapping_sub(1) == 0 || self.split(mask).is_some()
    }

    /// `rest` joined to `part` by the edge between them, as its type has it: the side a non-inner
    /// join keeps or preserves is its left.
    fn applied(&self, rest: u64, part: u64) -> Result<Made, PlanError> {
        let edges = joining(&self.cluster.edges, rest, part).expect("a split's sets are joined");
        let kind = (edges.iter())
            .map(|e| e.kind)
            .find(|kind| *kind != JoinType::Inner)
            .unwrap_or(JoinType::Inner);
        let swapped = (edges.iter()).any(|e| e.kind != JoinType::Inner && e.left & part != 0);
        let (rest, part) = if swapped { (part, rest) } else { (rest, part) };
        self.estimate(rest)?;
        self.estimate(part)?;
        let sets = self.sets.borrow();
        let ((left, left_at), (right, right_at)) = (&sets[&rest], &sets[&part]);
        let mut pairs = Vec::new();
        let mut residual = 1.0;
        for edge in &edges {
            if edge.residual.is_some() {
                residual *= RESIDUAL;
            }
            pairs.extend(keyed(edge, rest, left_at, right_at));
        }
        self.calls.set(self.calls.get() + 1);
        let joined = self.planned.equi_join(left, right, &pairs, residual);
        let (rows, columns) = Estimator::typed(
            kind,
            &joined.build,
            &joined.probe,
            joined.rows,
            joined.build_matched,
            joined.probe_matched,
        );
        let mut at = left_at.clone();
        if !matches!(kind, JoinType::LeftSemi | JoinType::LeftAnti) {
            at.extend(right_at.iter().map(|(c, k)| (*c, k + left.columns.len())));
        }
        Ok((
            Estimator::shaped(rows, columns.into_iter().map(Some).collect()),
            at,
        ))
    }

    /// Whether the edges inside `mask`, those with keys where `keyed`, reach all of it.
    pub(crate) fn is_connected(&self, mask: u64, keyed: bool) -> bool {
        if mask == 0 {
            return false;
        }
        let mut reached = mask & mask.wrapping_neg();
        loop {
            let mut grown = reached;
            for edge in &self.cluster.edges {
                let span = edge.left | edge.right;
                if span & !mask == 0 && span & reached != 0 && (!keyed || !edge.keys.is_empty()) {
                    grown |= span;
                }
            }
            if grown == reached {
                return reached == mask;
            }
            reached = grown;
        }
    }

    fn unconnected(&self, mask: u64) -> PlanError {
        PlanError::Invalid(format!(
            "no relation of the set {mask:#b} of cluster MJ{} leaves the rest connected",
            self.cluster.id
        ))
    }
}

/// `whole(whole(rows) × width)`, the engine's rounding of a set's or a relation's bytes.
pub(crate) fn bytes(rows: f64, width: f64) -> f64 {
    whole(whole(rows) * width)
}

/// An edge's key pairs as ordinals of the two estimates, the column in `rest` first.
fn keyed<'k>(
    edge: &'k Edge,
    rest: u64,
    left_at: &'k HashMap<RelColumn, usize>,
    right_at: &'k HashMap<RelColumn, usize>,
) -> impl Iterator<Item = (usize, usize)> + 'k {
    edge.keys.iter().map(move |(a, b)| {
        let (inner, outer) = if 1 << a.relation & rest != 0 {
            (a, b)
        } else {
            (b, a)
        };
        (left_at[inner], right_at[outer])
    })
}
