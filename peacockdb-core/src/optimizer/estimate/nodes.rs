//! Every node's estimate, kind by kind (`cardinality.py`), in two passes over the tree: the first
//! collects the equi-join edges between base columns, the second estimates with their classes.

use std::cell::RefCell;
use std::sync::Arc;

use datafusion::common::JoinType;

use super::joins::{Reader, typed};
use super::lookups::new_column;
use super::predicate::Frame;
use super::selectivity::{Input, marked, restricted};
use super::width::joins_of;
use super::{Classes, Lookups};
use crate::optimizer::{Column, Estimate, Estimator, Inputs, Lineage};
use crate::plan::{
    AggregateBody, Expr, GpuNode, JoinFilterColumn, JoinSide, NodeRef, PlanError, as_node_ref,
};

pub(crate) fn estimator<'a>(
    tree: &dyn GpuNode,
    inputs: Inputs<'a>,
) -> Result<Estimator<'a>, PlanError> {
    let lookups = Lookups::gather(tree, inputs.statistics)?;
    let unjoined = Classes::default();
    let first = Pass::new(&lookups, &unjoined).run(tree)?;
    let classes = Classes::joined(&first.edges);
    let second = Pass::new(&lookups, &classes).run(tree)?;
    let estimates = second.estimates.into_iter().flatten().collect();
    Ok(Estimator {
        lookups,
        classes,
        estimates,
        joins: joins_of(tree),
        asks: RefCell::new(None),
    })
}

struct Pass<'p, 'a> {
    reader: Reader<'p, 'a>,
    /// The equi-join edges between base columns met so far.
    edges: Vec<(Arc<Lineage>, Arc<Lineage>)>,
    /// By preorder index, each filled once its node is estimated.
    estimates: Vec<Option<Estimate>>,
}

impl<'p, 'a> Pass<'p, 'a> {
    fn new(lookups: &'p Lookups<'a>, classes: &'p Classes) -> Self {
        Pass {
            reader: Reader::new(lookups, classes, None),
            edges: Vec::new(),
            estimates: Vec::new(),
        }
    }

    fn run(mut self, tree: &dyn GpuNode) -> Result<Self, PlanError> {
        self.node(tree)?;
        Ok(self)
    }

    /// `node`'s estimate, its mark its children's and then its own, without repeats.
    fn node(&mut self, node: &dyn GpuNode) -> Result<Estimate, PlanError> {
        let at = self.estimates.len();
        self.estimates.push(None);
        let mut children = Vec::new();
        for child in node.children() {
            children.push(self.node(child)?);
        }
        let (mut found, own) = self.estimated(node, at, &children)?;
        let mut marks: Vec<String> = Vec::new();
        let every = children
            .iter()
            .flat_map(|c| c.marks.iter())
            .chain(own.iter());
        for mark in every {
            if !marks.contains(mark) {
                marks.push(mark.clone());
            }
        }
        found.marks = marks;
        self.estimates[at] = Some(found.clone());
        Ok(found)
    }

    /// `node`'s estimate before its mark, and its own predicates held at a default.
    fn estimated(
        &mut self,
        node: &dyn GpuNode,
        at: usize,
        children: &[Estimate],
    ) -> Result<(Estimate, Vec<String>), PlanError> {
        if node.sharing_key().is_some() {
            return Err(unestimated("a shared source"));
        }
        let none = Vec::new();
        let schema_len = node.kind().schema().map_or(0, |s| s.fields.fields().len());
        Ok(match as_node_ref(node) {
            NodeRef::LoadParquet(_) => (self.reader.lookups.scan_at(at).clone(), none),
            NodeRef::Empty(_) => (shaped(0.0, vec![None; schema_len]), none),
            NodeRef::Filter(filter) => {
                let child = &children[0];
                let names = names_of(node.children()[0]);
                let place = |r: &crate::plan::ColumnRef| r.index as usize;
                let frame = Frame::named(&names, &place);
                let (rows, mut columns, marks) =
                    self.filtered(&filter.predicate, child, &frame, names.len());
                if let Some(projection) = &filter.projection {
                    columns = projection
                        .iter()
                        .map(|&i| columns[i as usize].clone())
                        .collect();
                }
                (shaped(rows, columns.into_iter().map(Some).collect()), marks)
            }
            NodeRef::Project(project) => {
                let child = &children[0];
                let columns = (project.exprs.iter())
                    .map(|named| match &named.expr {
                        Expr::Column(c) => Some(child.columns[c.index as usize].clone()),
                        _ => None,
                    })
                    .collect();
                (shaped(child.rows, columns), none)
            }
            NodeRef::Sort(_)
            | NodeRef::CoalesceAllBatches(_)
            | NodeRef::AccumulateBatchesAndSort(_)
            | NodeRef::MergePartitions(_)
            | NodeRef::EmitPartitions(_)
            | NodeRef::MergeSortedPartitions(_) => (children[0].clone(), none),
            NodeRef::Limit(_) | NodeRef::Unload(_) => {
                let child = &children[0];
                let interval = node.row_interval();
                let skip = interval.map_or(0, |i| i.skip) as f64;
                let rows = (child.rows - skip).max(0.0);
                let rows = match interval.and_then(|i| i.fetch) {
                    Some(fetch) => rows.min(fetch as f64),
                    None => rows,
                };
                let columns = child.columns.iter().cloned().map(Some).collect();
                (shaped(rows, columns), none)
            }
            NodeRef::Union(_) | NodeRef::Interleave(_) => (union(children), none),
            NodeRef::Aggregate(aggregate) => {
                (aggregated(&aggregate.body, &children[0], schema_len), none)
            }
            NodeRef::AggregateBatches(aggregate) => {
                (aggregated(&aggregate.body, &children[0], schema_len), none)
            }
            NodeRef::Join(join) => {
                let (build, probe) = (&children[0], &children[1]);
                let pairs: Vec<(usize, usize)> = join
                    .keys
                    .iter()
                    .map(|&(b, p)| (b as usize, p as usize))
                    .collect();
                for &(b, p) in &pairs {
                    if let (Some(b), Some(p)) =
                        (&build.columns[b].lineage, &probe.columns[p].lineage)
                    {
                        self.edges.push((Arc::clone(b), Arc::clone(p)));
                    }
                }
                let (residual, marks) = match &join.filter {
                    Some(filter) => {
                        self.joined_share(node, filter, &join.filter_columns, build, probe)
                    }
                    None => (1.0, Vec::new()),
                };
                let joined = self.reader.equi_join(build, probe, &pairs, residual);
                let (rows, columns) = typed(
                    join.join_type,
                    &joined.build,
                    &joined.probe,
                    joined.rows,
                    joined.build_matched,
                    joined.probe_matched,
                );
                (projected(rows, columns, join.projection.as_deref()), marks)
            }
            NodeRef::NestedLoopJoin(join) => {
                let (build, probe) = (&children[0], &children[1]);
                let (share, marks) =
                    self.joined_share(node, &join.filter, &join.filter_columns, build, probe);
                let (rows, columns) = looped(join.join_type, build, probe, share);
                (projected(rows, columns, join.projection.as_deref()), marks)
            }
            NodeRef::CrossJoin(join) => {
                let (rows, columns) = looped(JoinType::Inner, &children[0], &children[1], 1.0);
                (projected(rows, columns, join.projection.as_deref()), none)
            }
            NodeRef::HoldBuffer(_) => return Err(unestimated("a hold buffer")),
        })
    }

    /// A filter's rows, its columns before any projection, and its mark: a column it pins holds
    /// the values it left, every other is thinned (Cardenas).
    fn filtered(
        &self,
        predicate: &Expr,
        child: &Estimate,
        frame: &Frame,
        frames: usize,
    ) -> (f64, Vec<Column>, Vec<String>) {
        let pred = frame.lower(predicate);
        let input = Input {
            columns: &child.columns,
            frames,
            rows: child.rows,
        };
        let (share, marks) = marked(&pred, &input, frame, self.reader.lookups.samples());
        let rows = child.rows * share;
        let pinned = restricted(&pred, &input, frame);
        let columns = (child.columns.iter().take(frames).enumerate())
            .map(|(at, column)| match pinned.get(&at) {
                Some(&ndv) => Column {
                    ndv,
                    ..column.clone()
                },
                None => thinned(column, child.rows, rows),
            })
            .collect();
        (rows, columns, marks)
    }

    /// A join residual's share of the pairs, over the build's and the probe's columns side by side
    /// and the larger side's rows, and its mark.
    fn joined_share(
        &self,
        node: &dyn GpuNode,
        filter: &Expr,
        map: &[JoinFilterColumn],
        build: &Estimate,
        probe: &Estimate,
    ) -> (f64, Vec<String>) {
        let sides = node.children();
        let build_names = names_of(sides[0]);
        let width = build_names.len();
        let names: Vec<String> = build_names.into_iter().chain(names_of(sides[1])).collect();
        let place = |r: &crate::plan::ColumnRef| match map.get(r.index as usize) {
            Some(JoinFilterColumn {
                side: JoinSide::Build,
                index,
            }) => *index as usize,
            Some(JoinFilterColumn {
                side: JoinSide::Probe,
                index,
            }) => width + *index as usize,
            None => r.index as usize,
        };
        let frame = Frame::named(&names, &place);
        let columns: Vec<Column> = build
            .columns
            .iter()
            .chain(&probe.columns)
            .cloned()
            .collect();
        let input = Input {
            columns: &columns,
            frames: names.len(),
            rows: build.rows.max(probe.rows),
        };
        marked(
            &frame.lower(filter),
            &input,
            &frame,
            self.reader.lookups.samples(),
        )
    }
}

fn unestimated(what: &str) -> PlanError {
    PlanError::Unsupported(format!(
        "{what}: only a fused plan holds one, and the estimate maps none"
    ))
}

fn names_of(node: &dyn GpuNode) -> Vec<String> {
    match node.kind().schema() {
        Some(schema) => schema
            .fields
            .fields()
            .iter()
            .map(|f| f.name().clone())
            .collect(),
        None => Vec::new(),
    }
}

/// A nested-loop or cross join: a row matches as many rows of the other side as the residual
/// keeps of it.
fn looped(
    join_type: JoinType,
    build: &Estimate,
    probe: &Estimate,
    share: f64,
) -> (f64, Vec<Column>) {
    let inner = build.rows * probe.rows * share;
    let build_matched = (probe.rows * share).min(1.0);
    let probe_matched = (build.rows * share).min(1.0);
    typed(join_type, build, probe, inner, build_matched, probe_matched)
}

fn projected(rows: f64, columns: Vec<Column>, projection: Option<&[u32]>) -> Estimate {
    let columns = match projection {
        Some(projection) => projection
            .iter()
            .map(|&i| Some(columns[i as usize].clone()))
            .collect(),
        None => columns.into_iter().map(Some).collect(),
    };
    shaped(rows, columns)
}

/// An estimate whose columns hold no more values than it has rows.
pub(crate) fn shaped(rows: f64, columns: Vec<Option<Column>>) -> Estimate {
    let columns = (columns.into_iter())
        .map(|column| match column {
            None => new_column(rows),
            Some(column) => Column {
                ndv: column.ndv.min(rows),
                ..column
            },
        })
        .collect();
    Estimate {
        rows,
        columns,
        marks: Vec::new(),
    }
}

/// A column's NDV once a filter keeps `rows_out` of `rows_in` rows it does not pin: each of its
/// values, on `rows_in / ndv` rows, survives unless all of them go.
fn thinned(column: &Column, rows_in: f64, rows_out: f64) -> Column {
    if rows_in <= 0.0 || column.ndv <= 0.0 {
        return column.clone();
    }
    let kept = 1.0 - (1.0 - (rows_out / rows_in).min(1.0)).powf(rows_in / column.ndv);
    Column {
        ndv: column.ndv * kept,
        ..column.clone()
    }
}

/// The branches' rows summed; a column of one base in every branch keeps it, any other holds no
/// more values than all branches together.
fn union(children: &[Estimate]) -> Estimate {
    let rows = children.iter().fold(0.0, |sum, child| sum + child.rows);
    let width = children.iter().map(|c| c.columns.len()).min().unwrap_or(0);
    let columns = (0..width)
        .map(|at| {
            let parts: Vec<&Column> = children.iter().map(|c| &c.columns[at]).collect();
            let first = parts[0];
            let same = parts.iter().all(|p| p.lineage == first.lineage);
            Some(Column {
                lineage: first.lineage.clone().filter(|_| same),
                ndv: parts.iter().fold(0.0, |sum, p| sum + p.ndv),
                null_share: if same { first.null_share } else { 0.0 },
                figures: first.figures.clone().filter(|_| same),
                lacking: None,
            })
        })
        .collect();
    shaped(rows, columns)
}

/// An aggregate's groups, per grouping set at most the product of its keys' NDVs and at most its
/// input's rows; a key leaves its base column's class and keeps its figures.
fn aggregated(body: &AggregateBody, child: &Estimate, schema_len: usize) -> Estimate {
    let ndvs: Vec<f64> = (body.group_by.iter())
        .map(|key| match key {
            Expr::Column(c) => child.columns[c.index as usize].ndv,
            _ => child.rows,
        })
        .collect();
    let sets: Vec<Vec<usize>> = match body.grouping_sets.is_empty() {
        true => vec![(0..ndvs.len()).collect()],
        false => (body.grouping_sets.iter())
            .map(|nulls| (0..ndvs.len()).filter(|&i| !nulls[i]).collect())
            .collect(),
    };
    let rows = sets.iter().fold(0.0, |sum, set| {
        let groups = match set.is_empty() {
            true => child.rows.min(1.0),
            false => set
                .iter()
                .fold(1.0, |product, &i| product * ndvs[i])
                .min(child.rows),
        };
        sum + groups
    });
    let mut columns: Vec<Option<Column>> = (body.group_by.iter())
        .map(|key| match key {
            Expr::Column(c) => {
                let column = &child.columns[c.index as usize];
                Some(Column {
                    lineage: None,
                    lacking: None,
                    ..column.clone()
                })
            }
            _ => None,
        })
        .collect();
    columns.resize(schema_len.max(columns.len()), None);
    shaped(rows, columns)
}
