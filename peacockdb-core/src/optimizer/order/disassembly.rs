//! A chosen tree back into GpuNodes (`disassembly.py`, `disassemble`): per join, bottom up, its
//! type, keys and residuals from the edges between its sides, a projection of what its parent asks
//! of it, and the planner's wiring. The cluster root takes the written root's schema, its one lane
//! where it had one, and its hash where a node above reads it.

use std::collections::HashMap;

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use super::orient::{planned_lanes, tree_mask};
use super::seed::hash_of;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Cluster, Edge, RelColumn, Residual, Tree};
use crate::plan::lanes;
use crate::plan::{BinaryOp, Expr, GpuNode, JoinFilterColumn, JoinSide, JoinWiring, PlanError};
use crate::plan::{Schema, emitted_sides, joined_schema, merged, mirrored, shuffled};
use crate::plan::{wired_cross, wired_join, wired_join_as};

/// A subtree built: its node, what it outputs in order, and the seed loader ordinals of its loads
/// in preorder.
pub(crate) struct Part {
    pub(crate) node: Box<dyn GpuNode>,
    pub(crate) columns: Vec<RelColumn>,
    pub(crate) loads: Vec<usize>,
}

/// `cluster`'s chosen tree over its rebuilt `relations`, each a node and its loads' ordinals, in
/// relation order.
pub(crate) fn disassemble(
    cluster: &Cluster,
    tree: &Tree,
    seed: &Indexed<'_>,
    relations: Vec<(Box<dyn GpuNode>, Vec<usize>)>,
    mode_lanes: usize,
) -> Result<Part, PlanError> {
    let written = seed.nodes[cluster.root];
    let schema = written
        .kind()
        .schema()
        .cloned()
        .expect("a join declares its schema");
    let relations = (relations.into_iter().enumerate())
        .map(|(index, (node, loads))| {
            let width = node.kind().schema().map_or(0, |s| s.fields.fields().len());
            let columns = (0..width as u32)
                .map(|ordinal| RelColumn {
                    relation: index,
                    ordinal,
                })
                .collect();
            Some(Part {
                node,
                columns,
                loads,
            })
        })
        .collect();
    let mut disassembly = Disassembly {
        cluster,
        mode_lanes,
        planned: planned_lanes(cluster, seed),
        relations,
    };
    let part = disassembly.part(tree, &cluster.output, Some(schema))?;
    let root_lanes = lanes(written);
    let node = match (root_lanes, cluster.hash_read_above, hash_of(written)) {
        (1, _, _) => merged(part.node),
        (_, true, Some(hash))
            if lanes(part.node.as_ref()) != root_lanes
                || hash_of(part.node.as_ref()).as_ref() != Some(&hash) =>
        {
            shuffled(part.node, hash, root_lanes)
        }
        _ => part.node,
    };
    Ok(Part { node, ..part })
}

struct Disassembly<'a> {
    cluster: &'a Cluster,
    mode_lanes: usize,
    planned: HashMap<u64, usize>,
    relations: Vec<Option<Part>>,
}

/// What a join applies: its type, its key pairs (build column, probe column), its residuals and
/// whether its keys hold NULL equal to NULL.
struct Predicates<'e> {
    join_type: JoinType,
    keys: Vec<(RelColumn, RelColumn)>,
    residuals: Vec<&'e Residual>,
    null_equals_null: bool,
}

impl Disassembly<'_> {
    /// `tree` built to output `need`, under `schema` where it is the cluster root.
    fn part(
        &mut self,
        tree: &Tree,
        need: &[RelColumn],
        schema: Option<Schema>,
    ) -> Result<Part, PlanError> {
        let (build_tree, probe_tree) = match tree {
            Tree::Relation(index) => {
                return Ok(self.relations[*index]
                    .take()
                    .expect("a relation is used once"));
            }
            Tree::Join(build, probe) => (build, probe),
        };
        let (build_mask, probe_mask) = (tree_mask(build_tree), tree_mask(probe_tree));
        let across = across(self.cluster, build_mask, probe_mask);
        let applied = predicates(&across, build_mask)?;
        let one_row = |e: &&Edge| e.keys.is_empty() && e.residual.is_none();
        if applied.keys.is_empty() && !across.is_empty() && across.iter().all(one_row) {
            return self.cross(build_tree, probe_tree, need, schema);
        }
        if applied.keys.is_empty() {
            return Err(PlanError::Invalid(format!(
                "no key joins relations {build_mask:#b} and {probe_mask:#b} of cluster MJ{}: a \
                 hash join needs one",
                self.cluster.id
            )));
        }
        let read: Vec<RelColumn> = (applied.keys.iter())
            .flat_map(|(b, p)| [*b, *p])
            .chain(applied.residuals.iter().flat_map(|r| r.read_order()))
            .collect();
        let wanted = |mask: u64| -> Vec<RelColumn> {
            let all = need.iter().chain(&read).copied();
            unique(all.filter(|c| 1 << c.relation & mask != 0).collect())
        };
        let build = self.part(build_tree, &wanted(build_mask), None)?;
        let probe = self.part(probe_tree, &wanted(probe_mask), None)?;
        let position = |side: &Part, c: &RelColumn| -> u32 {
            side.columns
                .iter()
                .position(|o| o == c)
                .expect("a side outputs what it was asked") as u32
        };
        let keys: Vec<(u32, u32)> = (applied.keys.iter())
            .map(|(b, p)| (position(&build, b), position(&probe, p)))
            .collect();
        let residual = resided(&applied.residuals, &build, &probe);
        let join_lanes = *self
            .planned
            .get(&((build_mask | probe_mask) & !self.cluster.one_row_relations))
            .unwrap_or(&self.mode_lanes);
        let build_keys: Vec<u32> = keys.iter().map(|(b, _)| *b).collect();
        let probe_keys: Vec<u32> = keys.iter().map(|(_, p)| *p).collect();
        let (with_build, with_probe) = emitted_sides(applied.join_type);
        let mut own = Vec::new();
        if with_build {
            own.extend(build.columns.iter().copied());
        }
        if with_probe {
            own.extend(probe.columns.iter().copied());
        }
        let wiring = JoinWiring {
            join_type: applied.join_type,
            keys,
            residual,
            null_equals_null: applied.null_equals_null,
            projection: projection(&own, need)?,
        };
        let build_node = wired_side(build.node, &build_keys, join_lanes);
        let probe_node = wired_side(probe.node, &probe_keys, join_lanes);
        let node = match schema {
            None => wired_join(build_node, probe_node, wiring)?,
            Some(schema) => wired_join_as(build_node, probe_node, wiring, schema)?,
        };
        let loads = [build.loads, probe.loads].concat();
        Ok(Part {
            node,
            columns: need.to_vec(),
            loads,
        })
    }

    /// A `GpuCrossJoin` as the translator wires one: both sides on one lane, the build one batch.
    fn cross(
        &mut self,
        build_tree: &Tree,
        probe_tree: &Tree,
        need: &[RelColumn],
        schema: Option<Schema>,
    ) -> Result<Part, PlanError> {
        let (build_mask, probe_mask) = (tree_mask(build_tree), tree_mask(probe_tree));
        let one_row = self.cluster.one_row_relations;
        if build_mask & !one_row != 0 && probe_mask & !one_row != 0 {
            return Err(PlanError::Invalid(format!(
                "only one-row edges join relations {build_mask:#b} and {probe_mask:#b} of cluster \
                 MJ{}, both of more than one row: a cross join builds a one-row side",
                self.cluster.id
            )));
        }
        let wanted = |mask: u64| -> Vec<RelColumn> {
            need.iter()
                .copied()
                .filter(|c| 1 << c.relation & mask != 0)
                .collect()
        };
        let build = self.part(build_tree, &wanted(build_mask), None)?;
        let probe = self.part(probe_tree, &wanted(probe_mask), None)?;
        let own: Vec<RelColumn> = build
            .columns
            .iter()
            .chain(&probe.columns)
            .copied()
            .collect();
        let projection = projection(&own, need)?;
        let schema = match schema {
            Some(schema) => schema,
            None => joined_schema(
                build.node.kind().schema().expect("a side's schema"),
                probe.node.kind().schema().expect("a side's schema"),
                JoinType::Inner,
                projection.as_deref(),
            )?,
        };
        let node = wired_cross(build.node, probe.node, projection, schema)?;
        let loads = [build.loads, probe.loads].concat();
        Ok(Part {
            node,
            columns: need.to_vec(),
            loads,
        })
    }
}

/// The side on the join's lanes: as it is where it is there and, past one lane, hashed on this
/// join's keys in key order; else merged onto one lane, or shuffled onto the keys.
pub(crate) fn wired_side(
    side: Box<dyn GpuNode>,
    keys: &[u32],
    join_lanes: usize,
) -> Box<dyn GpuNode> {
    let here = lanes(side.as_ref());
    let hashed = hash_of(side.as_ref()).is_some_and(|hash| hash == keys);
    match (
        here == join_lanes && (join_lanes == 1 || hashed),
        join_lanes,
    ) {
        (true, _) => side,
        (false, 1) => merged(side),
        (false, _) => shuffled(side, keys.to_vec(), join_lanes),
    }
}

/// The cluster's edges a join of the two sets applies: within both, reaching into each.
fn across(cluster: &Cluster, build: u64, probe: u64) -> Vec<&Edge> {
    let both = build | probe;
    (cluster.edges.iter())
        .filter(|e| {
            let span = e.left | e.right;
            span & !both == 0 && span & build != 0 && span & probe != 0
        })
        .collect()
}

fn predicates<'e>(across: &[&'e Edge], build: u64) -> Result<Predicates<'e>, PlanError> {
    let mut keys = Vec::new();
    let mut residuals = Vec::new();
    let mut null_equal = Vec::new();
    let mut join_type = None;
    for edge in across {
        if let Some(residual) = &edge.residual {
            residuals.push(residual);
        }
        let kept_builds = edge.left & build != 0;
        match kept_builds {
            true => keys.extend(edge.keys.iter().copied()),
            false => keys.extend(edge.keys.iter().map(|(l, r)| (*r, *l))),
        }
        if !edge.keys.is_empty() && !null_equal.contains(&edge.null_equals_null) {
            null_equal.push(edge.null_equals_null);
        }
        if join_type.is_none() && edge.kind != JoinType::Inner {
            join_type = Some(match kept_builds {
                true => edge.kind,
                false => mirrored(edge.kind)?,
            });
        }
    }
    if null_equal.len() > 1 {
        return Err(PlanError::Invalid(format!(
            "keys joining {build:#b} to its other side disagree on whether NULL equals NULL: one \
             join holds one rule"
        )));
    }
    Ok(Predicates {
        join_type: join_type.unwrap_or(JoinType::Inner),
        keys,
        residuals,
        null_equals_null: null_equal == [true],
    })
}

/// The ordinals of `own` that make `need`, `None` where they are all of `own` in order.
fn projection(own: &[RelColumn], need: &[RelColumn]) -> Result<Option<Vec<u32>>, PlanError> {
    let picked = (need.iter())
        .map(|c| {
            own.iter()
                .position(|o| o == c)
                .map(|at| at as u32)
                .ok_or_else(|| {
                    PlanError::Invalid(format!(
                        "relation {} column {} is asked of a join that does not emit it",
                        c.relation, c.ordinal
                    ))
                })
        })
        .collect::<Result<Vec<u32>, PlanError>>()?;
    let identity =
        picked.len() == own.len() && picked.iter().enumerate().all(|(i, &p)| p == i as u32);
    Ok((!identity).then_some(picked))
}

/// The residuals as one conjunction, in edge order, each column read again from the side it is
/// now on and named as that side names it; a later residual's column indices shift past the
/// earlier ones'.
fn resided(
    residuals: &[&Residual],
    build: &Part,
    probe: &Part,
) -> Option<(Expr, Vec<crate::plan::JoinFilterColumn>)> {
    let mut columns: Vec<JoinFilterColumn> = Vec::new();
    let mut filter: Option<Expr> = None;
    for residual in residuals {
        let by = columns.len() as u32;
        for (column, _) in &residual.columns {
            let on = |side: &Part| side.columns.iter().position(|c| c == column);
            columns.push(match on(build) {
                Some(index) => JoinFilterColumn {
                    side: JoinSide::Build,
                    index: index as u32,
                },
                None => JoinFilterColumn {
                    side: JoinSide::Probe,
                    index: on(probe).expect("a residual's column is on one side") as u32,
                },
            });
        }
        let names: Vec<String> = (columns.iter())
            .map(|column| {
                let side = match column.side {
                    JoinSide::Build => build,
                    JoinSide::Probe => probe,
                };
                let schema = side
                    .node
                    .kind()
                    .schema()
                    .expect("a side declares its schema");
                schema.fields.fields()[column.index as usize].name().clone()
            })
            .collect();
        let shifted = shifted(&residual.filter, by, &names);
        filter = Some(match filter {
            None => shifted,
            Some(left) => Expr::binary(left, BinaryOp::And, shifted, DataType::Boolean),
        });
    }
    filter.map(|filter| (filter, columns))
}

/// `expr` with every column index moved up by `by`, and named as `names` names that index.
fn shifted(expr: &Expr, by: u32, names: &[String]) -> Expr {
    let each = |e: &Expr| Box::new(shifted(e, by, names));
    match expr {
        Expr::Column(column) => {
            let index = column.index + by;
            Expr::column(index, &names[index as usize])
        }
        Expr::Literal(_) => expr.clone(),
        Expr::Binary {
            left,
            op,
            right,
            out_type,
        } => Expr::Binary {
            left: each(left),
            op: *op,
            right: each(right),
            out_type: out_type.clone(),
        },
        Expr::Unary { op, arg } => Expr::Unary {
            op: *op,
            arg: each(arg),
        },
        Expr::Cast { expr, target } => Expr::Cast {
            expr: each(expr),
            target: target.clone(),
        },
        Expr::Like {
            expr,
            pattern,
            negated,
            case_insensitive,
        } => Expr::Like {
            expr: each(expr),
            pattern: each(pattern),
            negated: *negated,
            case_insensitive: *case_insensitive,
        },
        Expr::Case {
            comparand,
            when_then,
            else_expr,
        } => Expr::Case {
            comparand: comparand.as_deref().map(each),
            when_then: (when_then.iter())
                .map(|(w, t)| (shifted(w, by, names), shifted(t, by, names)))
                .collect(),
            else_expr: else_expr.as_deref().map(each),
        },
        Expr::ScalarFunction {
            name,
            args,
            return_type,
            nullable,
        } => Expr::ScalarFunction {
            name: name.clone(),
            args: args.iter().map(|a| shifted(a, by, names)).collect(),
            return_type: return_type.clone(),
            nullable: *nullable,
        },
    }
}

fn unique(columns: Vec<RelColumn>) -> Vec<RelColumn> {
    let mut seen = std::collections::HashSet::new();
    columns.into_iter().filter(|c| seen.insert(*c)).collect()
}
