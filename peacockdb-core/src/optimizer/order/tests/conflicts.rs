//! Every order the conflicts admit answers as the plan does (`test_conflicts.py`): over four toy
//! tables of two NULLs each, every split of three or four tables, the eight join types and both
//! NULL rules, each admitted order disassembled and run on the CPU against the written answer.

use datafusion::common::JoinType;

use super::{Draw, admitted, answer, orientations, reordered};
use crate::optimizer::tests::toy::{
    Table, Toy, binary, coalesced, col, int, nullable_ints, unload,
};
use crate::optimizer::{Edge, clusters};
use crate::plan::joined_schema;
use crate::plan::{BinaryOp, GpuHashJoin, GpuNode, JoinFilterColumn, JoinSide, emitted_sides};

/// The tables, each one column; a row an outer join pads, matched on NULL by a join that holds
/// NULL equal, comes back twice, where unmatched it would be once.
const FRAMES: [(&str, &str, &[Option<i64>]); 4] = [
    (
        "t1",
        "a",
        &[Some(1), Some(2), Some(3), Some(4), Some(4), None, None],
    ),
    ("t2", "b", &[Some(1), Some(2), Some(2), Some(5), None, None]),
    (
        "t3",
        "c",
        &[Some(2), Some(3), Some(5), Some(5), Some(6), None, None],
    ),
    ("t4", "d", &[Some(1), Some(3), Some(5), Some(7), None, None]),
];

const TYPES: [JoinType; 8] = [
    JoinType::Inner,
    JoinType::Left,
    JoinType::Right,
    JoinType::Full,
    JoinType::LeftSemi,
    JoinType::RightSemi,
    JoinType::LeftAnti,
    JoinType::RightAnti,
];

/// The sides a residual reads the last column of.
#[derive(Debug, Clone, Copy)]
enum Reads {
    Both,
    Build,
    Probe,
}

/// A plan over the tables by index: each join's type, its key as an output column of each side,
/// its NULL rule and its residual.
#[derive(Debug, Clone)]
enum Plan {
    Table(usize),
    Join(
        JoinType,
        Box<Plan>,
        Box<Plan>,
        (usize, usize),
        bool,
        Option<Reads>,
    ),
}

fn tables() -> Toy {
    let frames: Vec<Table> = (FRAMES.iter())
        .map(|(name, column, values)| {
            (
                *name,
                vec![(*column, nullable_ints(values.to_vec()))],
                values.len(),
            )
        })
        .collect();
    Toy::new("conflicts", frames, &[])
}

/// The columns a plan outputs: a table's one column, or a join's own output.
fn columns(plan: &Plan) -> Vec<&'static str> {
    match plan {
        Plan::Table(t) => vec![FRAMES[*t].1],
        Plan::Join(join_type, build, probe, ..) => {
            let (with_build, with_probe) = emitted_sides(*join_type);
            let mut out = Vec::new();
            if with_build {
                out.extend(columns(build));
            }
            if with_probe {
                out.extend(columns(probe));
            }
            out
        }
    }
}

/// Every plan over `tables` tables, each join of every type, its key every pair of columns its
/// sides output, holding NULL unequal and equal.
fn plans(tables: usize) -> Vec<Plan> {
    fn shapes(group: &[usize]) -> Vec<Plan> {
        if group.len() == 1 {
            return vec![Plan::Table(group[0])];
        }
        let mut found = Vec::new();
        for cut in 1..group.len() {
            for build in shapes(&group[..cut]) {
                for probe in shapes(&group[cut..]) {
                    for join_type in TYPES {
                        for b in 0..columns(&build).len() {
                            for p in 0..columns(&probe).len() {
                                for null_equal in [false, true] {
                                    let (build, probe) =
                                        (Box::new(build.clone()), Box::new(probe.clone()));
                                    found.push(Plan::Join(
                                        join_type,
                                        build,
                                        probe,
                                        (b, p),
                                        null_equal,
                                        None,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        found
    }
    shapes(&(0..tables).collect::<Vec<_>>())
}

/// `plan` with a residual on each join drawn to carry one: one reading both sides, or for a
/// non-inner join one side alone, which an inner join's plan would have pushed below it.
fn with_residuals(plan: &Plan, draw: &mut Draw) -> Plan {
    match plan {
        Plan::Table(_) => plan.clone(),
        Plan::Join(join_type, build, probe, keys, null_equal, _) => {
            let (build, probe) = (with_residuals(build, draw), with_residuals(probe, draw));
            let reads = match (draw.below(2), *join_type) {
                (0, _) => None,
                (_, JoinType::Inner) => Some(Reads::Both),
                _ => Some([Reads::Both, Reads::Build, Reads::Probe][draw.below(3)]),
            };
            Plan::Join(
                *join_type,
                Box::new(build),
                Box::new(probe),
                *keys,
                *null_equal,
                reads,
            )
        }
    }
}

fn has_residual(plan: &Plan) -> bool {
    match plan {
        Plan::Table(_) => false,
        Plan::Join(_, build, probe, _, _, reads) => {
            reads.is_some() || has_residual(build) || has_residual(probe)
        }
    }
}

/// The plan as a tree: each build coalesced, as the planner lays a join out.
fn tree(toy: &Toy, plan: &Plan) -> Box<dyn GpuNode> {
    let (join_type, build_plan, probe_plan, (b, p), null_equal, reads) = match plan {
        Plan::Table(t) => return toy.scan(FRAMES[*t].0, &[FRAMES[*t].1]),
        Plan::Join(join_type, build, probe, keys, null_equal, reads) => {
            (*join_type, build, probe, *keys, *null_equal, reads)
        }
    };
    let (build, probe) = (tree(toy, build_plan), tree(toy, probe_plan));
    let (bw, pw) = (
        columns(build_plan).len() as u32,
        columns(probe_plan).len() as u32,
    );
    let (last_b, last_p) = (
        columns(build_plan)[bw as usize - 1],
        columns(probe_plan)[pw as usize - 1],
    );
    let side = |side, index| JoinFilterColumn { side, index };
    let (filter, filter_columns) = match reads {
        None => (None, Vec::new()),
        Some(Reads::Both) => (
            Some(binary(col(0, last_b), BinaryOp::Lt, col(1, last_p))),
            vec![side(JoinSide::Build, bw - 1), side(JoinSide::Probe, pw - 1)],
        ),
        Some(Reads::Build) => (
            Some(binary(col(0, last_b), BinaryOp::Gt, int(1))),
            vec![side(JoinSide::Build, bw - 1)],
        ),
        Some(Reads::Probe) => (
            Some(binary(col(0, last_p), BinaryOp::Gt, int(1))),
            vec![side(JoinSide::Probe, pw - 1)],
        ),
    };
    let schema = |node: &dyn GpuNode| node.kind().schema().cloned().expect("a schema");
    let joined = joined_schema(
        &schema(build.as_ref()),
        &schema(probe.as_ref()),
        join_type,
        None,
    )
    .expect("a schema");
    Box::new(GpuHashJoin::new(
        coalesced(build),
        probe,
        join_type,
        vec![(b as u32, p as u32)],
        filter,
        filter_columns,
        null_equal,
        None,
        joined,
    ))
}

/// Every admitted order of `plan`, one orientation drawn for each, answers as `plan` does; the
/// count of orders.
fn checked(toy: &Toy, plan: &Plan, draw: &mut Draw) -> usize {
    let written = unload(tree(toy, plan));
    let found = clusters(written.as_ref()).expect("the clusters");
    assert_eq!(found.clusters.len(), 1, "{plan:?}");
    let cluster = &found.clusters[0];
    let want = answer(written.as_ref());
    // DPhyp takes the edges with keys; a residual rides the first join holding what it reads.
    let keyed: Vec<Edge> = cluster
        .edges
        .iter()
        .filter(|e| !e.keys.is_empty())
        .cloned()
        .collect();
    let orders = admitted(&keyed, (1 << cluster.relations.len()) - 1);
    for order in &orders {
        let oriented = orientations(order);
        let one = oriented[draw.below(oriented.len())].clone();
        let got = answer(reordered(written.as_ref(), 1, |_| one.clone()).as_ref());
        assert_eq!(got, want, "{plan:?} in {one:?}");
    }
    orders.len()
}

#[test]
fn every_order_the_conflicts_admit_answers_as_the_plan_does_over_three_relations() {
    let toy = tables();
    let mut draw = Draw(3);
    let plans = plans(3);
    let orders: usize = plans
        .iter()
        .map(|plan| checked(&toy, plan, &mut draw))
        .sum();
    // More orders than plans: some are reordered.
    assert!(
        orders > plans.len(),
        "{orders} orders of {} plans",
        plans.len()
    );
}

#[test]
fn every_order_the_conflicts_admit_answers_as_the_plan_does_over_four_relations_sampled() {
    let toy = tables();
    let mut draw = Draw(12);
    let sampled = draw.sample(&plans(4), 60);
    let orders: usize = sampled
        .iter()
        .map(|plan| checked(&toy, plan, &mut draw))
        .sum();
    assert!(orders > 60, "{orders}");
}

#[test]
fn every_order_the_conflicts_admit_answers_as_the_plan_does_with_residuals_sampled() {
    let toy = tables();
    let mut draw = Draw(21);
    let sampled = draw.sample(&plans(3), 150);
    let trees: Vec<Plan> = sampled
        .iter()
        .map(|plan| with_residuals(plan, &mut draw))
        .collect();
    let with_residual: Vec<&Plan> = trees.iter().filter(|plan| has_residual(plan)).collect();
    let orders: usize = with_residual
        .iter()
        .map(|plan| checked(&toy, plan, &mut draw))
        .sum();
    assert!(with_residual.len() > 100, "{}", with_residual.len());
    assert!(orders > with_residual.len(), "{orders}");
}
