//! Disassembly (`test_disassembly.py`): a chosen tree back into GpuNodes, its keys, residuals and
//! projections from the cluster's edges and its wiring the planner's. A one-row relation is a
//! `LIMIT 1`, which the finder reads as one row and the CPU runs.

use std::sync::Arc;

use datafusion::common::JoinType;

use super::super::disassembly::disassemble;
use super::super::orient::planned_lanes;
use super::super::rebuild::{carried, rebuilt};
use super::super::seed::hash_of;
use super::{answer, copied, emit, reordered, scan_with};
use crate::executor::PlanIndex;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::tests::toy::{Table, Toy, arithmetic, binary, coalesced, col, cross_join};
use crate::optimizer::tests::toy::{fields_of, fields_schema, grouped, hash_join, int, ints};
use crate::optimizer::tests::toy::{project, unload};
use crate::optimizer::{Chosen, LoaderOrdinals, Tree, clusters};
use crate::plan::{BinaryOp, Expr, GpuHashJoin, GpuLimit, GpuMergePartitions, GpuNode};
use crate::plan::{GpuUnion, JoinFilterColumn, JoinSide, NodeRef, PlanError, RowInterval};
use crate::plan::{as_node_ref, lanes, null_key_droppable};
use crate::plan_text::{node_line_of, render_plan};

fn relation(index: usize) -> Tree {
    Tree::Relation(index)
}

fn join(build: Tree, probe: Tree) -> Tree {
    Tree::Join(Box::new(build), Box::new(probe))
}

/// `FRAMES`, two rows to a row group.
fn frames() -> Toy {
    let table = |name, columns: Vec<(&'static str, Vec<i64>)>| -> Table {
        let rows = columns[0].1.len();
        (
            name,
            columns.into_iter().map(|(c, v)| (c, ints(v))).collect(),
            rows.min(2),
        )
    };
    Toy::new(
        "disassembly_frames",
        vec![
            table("t1", vec![("a", vec![1, 2, 3, 4])]),
            table("t2", vec![("b", vec![1, 2, 2, 3, 9])]),
            table("t3", vec![("c", vec![2, 3, 3, 4])]),
            table("ms", vec![("a", vec![1, 2, 3])]),
            table("cust", vec![("c", vec![1, 2, 3])]),
            table(
                "ss",
                vec![("sc", vec![1, 2, 2, 5]), ("q", vec![10, 20, 30, 40])],
            ),
        ],
        &[],
    )
}

/// `(build ⋈ probe on keys)` of `join_type` with `filter` over `columns`, projected.
fn filtered_join(
    keys: Vec<(u32, u32)>,
    sides: (Box<dyn GpuNode>, Box<dyn GpuNode>),
    filter: Expr,
    columns: Vec<JoinFilterColumn>,
    projection: Option<Vec<u32>>,
) -> Box<dyn GpuNode> {
    let fields = [fields_of(sides.0.as_ref()), fields_of(sides.1.as_ref())].concat();
    let picked = match &projection {
        Some(p) => p.iter().map(|&i| Arc::clone(&fields[i as usize])).collect(),
        None => fields,
    };
    Box::new(GpuHashJoin::new(
        sides.0,
        sides.1,
        JoinType::Inner,
        keys,
        Some(filter),
        columns,
        false,
        projection,
        fields_schema(picked),
    ))
}

/// A join as `hash_join` builds it, holding NULL equal to NULL.
fn null_equal_join(
    keys: Vec<(u32, u32)>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    let fields = [fields_of(build.as_ref()), fields_of(probe.as_ref())].concat();
    Box::new(GpuHashJoin::new(
        build,
        probe,
        JoinType::Inner,
        keys,
        None,
        Vec::new(),
        true,
        None,
        fields_schema(fields),
    ))
}

/// `a + c > 4` over the build's `a` and the probe's `c`.
fn a_plus_c() -> (Expr, Vec<JoinFilterColumn>) {
    let filter = binary(
        arithmetic(col(0, "a"), BinaryOp::Plus, col(1, "c")),
        BinaryOp::Gt,
        int(4),
    );
    let columns = vec![
        JoinFilterColumn {
            side: JoinSide::Build,
            index: 0,
        },
        JoinFilterColumn {
            side: JoinSide::Probe,
            index: 0,
        },
    ];
    (filter, columns)
}

/// `CHAIN`: t1(a) ⋈ t2(b) on a = b, coalesced, then ⋈ t3(c) on b = c, projected to (a, c); the
/// upper join carries `residual` where given.
fn chain(toy: &Toy, residual: Option<(Expr, Vec<JoinFilterColumn>)>) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(toy.scan_per_group("t1", &["a"])),
        toy.scan_per_group("t2", &["b"]),
        None,
    );
    let sides = (coalesced(lower), toy.scan_per_group("t3", &["c"]));
    match residual {
        None => hash_join(
            JoinType::Inner,
            vec![(1, 0)],
            sides.0,
            sides.1,
            Some(vec![0, 2]),
        ),
        Some((filter, columns)) => {
            filtered_join(vec![(1, 0)], sides, filter, columns, Some(vec![0, 2]))
        }
    }
}

/// `CHAIN` with no file at `lanes` lanes, `b` nullable where `nullable_b`, and `c` where
/// `nullable_c`.
fn chain_on(lanes: u32, nullable_b: bool, nullable_c: bool) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(scan_with("t1", &["a"], lanes, false)),
        scan_with("t2", &["b"], lanes, nullable_b),
        None,
    );
    let probe = scan_with("t3", &["c"], lanes, nullable_c);
    hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        coalesced(lower),
        probe,
        Some(vec![0, 2]),
    )
}

/// Cluster `id`'s root of `tree` disassembled in `order` at `lanes`, its relations copied.
fn disassembled(
    tree: &dyn GpuNode,
    id: usize,
    order: &Tree,
    lanes: usize,
) -> Result<Box<dyn GpuNode>, PlanError> {
    let seed = Indexed::of(tree);
    let found = clusters(tree)?;
    let cluster = &found.clusters[id - 1];
    let relations = (cluster.relations.iter())
        .map(|r| (copied(seed.nodes[r.root]), Vec::new()))
        .collect();
    disassemble(cluster, order, &seed, relations, lanes).map(|part| part.node)
}

fn swapped(tree: &Tree) -> Tree {
    match tree {
        Tree::Join(build, probe) => Tree::Join(probe.clone(), build.clone()),
        Tree::Relation(_) => tree.clone(),
    }
}

/// Each node's name, indented by its depth, in preorder.
fn kinds(node: &dyn GpuNode) -> Vec<String> {
    let text = render_plan(node);
    text.lines()
        .map(|line| line.split(':').next().unwrap_or(line).to_string())
        .collect()
}

fn line(node: &dyn GpuNode) -> String {
    node_line_of(node)
}

fn child(node: &dyn GpuNode, path: &[usize]) -> String {
    let mut at = node;
    for &slot in path {
        at = at.children()[slot];
    }
    line(at)
}

fn table_under(node: &dyn GpuNode) -> String {
    match as_node_ref(node) {
        NodeRef::LoadParquet(load) => load.table.clone(),
        _ => table_under(node.children()[0]),
    }
}

/// The hash joins of `node` in preorder.
fn hash_joins(node: &dyn GpuNode) -> Vec<&GpuHashJoin> {
    let mut found = Vec::new();
    if let NodeRef::Join(join) = as_node_ref(node) {
        found.push(join);
    }
    for child in node.children() {
        found.extend(hash_joins(child));
    }
    found
}

fn invalid(found: Result<Box<dyn GpuNode>, PlanError>, says: &str) {
    match found {
        Err(PlanError::Invalid(what)) => assert!(what.contains(says), "{what}"),
        Err(other) => panic!("{other:?}"),
        Ok(tree) => panic!("disassembled:\n{}", render_plan(tree.as_ref())),
    }
}

#[test]
fn the_written_order_disassembles_to_the_written_tree() {
    let toy = frames();
    let tree = chain(&toy, None);
    let found = clusters(tree.as_ref()).expect("the clusters");
    let written = join(join(relation(0), relation(1)), relation(2));
    assert_eq!(found.clusters[0].written, written);
    let rebuilt = disassembled(tree.as_ref(), 1, &written, 1).expect("the disassembly");
    assert_eq!(kinds(rebuilt.as_ref()), kinds(tree.as_ref()));
    assert_eq!(rebuilt.kind().schema(), tree.kind().schema());
    let root = line(rebuilt.as_ref());
    assert!(
        root.contains("on=[(b@1, c@0)]") && root.contains("projection=[a@0, c@2]"),
        "{root}"
    );
}

#[test]
fn another_order_answers_the_same() {
    let toy = frames();
    let tree = unload(chain(&toy, None));
    let (rows, written) = answer(tree.as_ref());
    assert_eq!(rows, 4);
    let orders = [
        join(join(relation(0), relation(1)), relation(2)),
        join(relation(0), join(relation(1), relation(2))),
        join(join(relation(1), relation(2)), relation(0)),
        join(relation(2), join(relation(0), relation(1))),
    ];
    for order in orders {
        let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
        assert_eq!(answer(ordered.as_ref()).1, written, "{order:?}");
    }
}

/// `CHAIN` rebuilt as `(2, (0, 1))`: t3's load comes first, and each load keeps the ordinal of
/// the seed load of its table, not its rank in the new tree.
#[test]
fn a_rebuilt_load_carries_its_seed_load_s_ordinal() {
    let toy = frames();
    let tree = unload(chain(&toy, None));
    let seed = Indexed::of(tree.as_ref());
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    let order = join(relation(2), join(relation(0), relation(1)));
    found.clusters[0].chosen = Some(Chosen {
        tree: order,
        pairs: Some(1),
    });
    let (rebuilt, ordinals) = rebuilt(&seed, &found, 1)
        .expect("the rebuild")
        .expect("a reordered cluster");
    let index = PlanIndex::build(rebuilt.as_ref()).expect("an index");
    let tables = |loads: &[usize], index: &PlanIndex<'_>| -> Vec<String> {
        loads
            .iter()
            .map(|&at| match as_node_ref(index.nodes[at].node) {
                NodeRef::LoadParquet(load) => load.table.clone(),
                _ => unreachable!("a load"),
            })
            .collect()
    };
    let loads: Vec<usize> = (0..index.len())
        .filter(|&at| matches!(as_node_ref(index.nodes[at].node), NodeRef::LoadParquet(_)))
        .collect();
    assert_eq!(tables(&loads, &index), ["t3", "t1", "t2"]);
    let carried: Vec<Option<usize>> = loads.iter().map(|&at| ordinals.of(at)).collect();
    assert_eq!(carried, [Some(2), Some(0), Some(1)]);
    let written = LoaderOrdinals::written(&index);
    let ranks: Vec<Option<usize>> = loads.iter().map(|&at| written.of(at)).collect();
    assert_eq!(ranks, [Some(0), Some(1), Some(2)]);
}

/// A rebuilt tree whose loads and carried ordinals differ in count is refused.
#[test]
fn a_rebuilt_tree_with_a_load_short_of_an_ordinal_is_invalid() {
    assert!(matches!(
        carried(vec![1, 4], vec![0]),
        Err(PlanError::Invalid(_))
    ));
    let ordinals = carried(vec![1, 4], vec![0, 1]).expect("the ordinals");
    assert_eq!([ordinals.of(1), ordinals.of(4)], [Some(0), Some(1)]);
}

/// In `(0, (1, 2))` the residual over t1 and t3 rides the root, and the join below holds none.
#[test]
fn a_residual_goes_on_the_first_join_that_has_both_its_relations() {
    let toy = frames();
    let tree = unload(chain(&toy, Some(a_plus_c())));
    let order = join(relation(0), join(relation(1), relation(2)));
    let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
    let joins = hash_joins(ordered.as_ref());
    assert_eq!(joins.len(), 2);
    assert!(joins[0].filter.is_some() && joins[1].filter.is_none());
    let root = child(ordered.as_ref(), &[0]);
    assert!(
        root.contains("filter=(a@build:0 + c@probe:0) > 4"),
        "{root}"
    );
    let (rows, text) = answer(ordered.as_ref());
    assert_eq!((rows, text), answer(tree.as_ref()));
    assert_eq!(rows, 2);
}

/// `CHAIN` with `a + b > 4` on the lower join and `a + c > 4` on the upper: in `(0, (1, 2))` both
/// ride the root as one conjunction, the lower join's first, the second's filter columns after
/// the first's.
#[test]
fn two_residuals_on_one_join_are_one_conjunction_in_edge_order() {
    let toy = frames();
    let a_plus_b = binary(
        arithmetic(col(0, "a"), BinaryOp::Plus, col(1, "b")),
        BinaryOp::Gt,
        int(4),
    );
    let on_both = |index| {
        vec![
            JoinFilterColumn {
                side: JoinSide::Build,
                index,
            },
            JoinFilterColumn {
                side: JoinSide::Probe,
                index: 0,
            },
        ]
    };
    let lower = filtered_join(
        vec![(0, 0)],
        (
            coalesced(toy.scan_per_group("t1", &["a"])),
            toy.scan_per_group("t2", &["b"]),
        ),
        a_plus_b,
        on_both(0),
        None,
    );
    let (filter, columns) = a_plus_c();
    let sides = (coalesced(lower), toy.scan_per_group("t3", &["c"]));
    let tree = unload(filtered_join(
        vec![(1, 0)],
        sides,
        filter,
        columns,
        Some(vec![0, 2]),
    ));
    let order = join(relation(0), join(relation(1), relation(2)));
    let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
    let joins = hash_joins(ordered.as_ref());
    assert!(joins[0].filter.is_some() && joins[1].filter.is_none());
    let sides: Vec<(JoinSide, u32)> = (joins[0].filter_columns.iter())
        .map(|column| (column.side, column.index))
        .collect();
    let (build, probe) = (JoinSide::Build, JoinSide::Probe);
    assert_eq!(sides, [(build, 0), (probe, 1), (build, 0), (probe, 0)]);
    let root = child(ordered.as_ref(), &[0]);
    let both = "filter=((a@build:0 + b@probe:1) > 4) AND ((a@build:0 + c@probe:0) > 4)";
    assert!(root.contains(both), "{root}");
    let (rows, text) = answer(ordered.as_ref());
    assert_eq!((rows, text), answer(tree.as_ref()));
    assert_eq!(rows, 2);
}

/// A residual reading t1's `y` before its `x`, its filter columns listing `x` first: in
/// `((1, 0), 2)` the join below outputs the key, then `y`, then `x`, as the residual reads them.
#[test]
fn a_side_outputs_a_residual_s_columns_in_the_order_the_residual_reads_them() {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(scan_with("t1", &["a", "x", "y"], 1, false)),
        scan_with("t2", &["b"], 1, false),
        None,
    );
    let sum = arithmetic(col(1, "y"), BinaryOp::Plus, col(0, "x"));
    let filter = binary(sum, BinaryOp::Gt, col(2, "c"));
    let columns = vec![
        JoinFilterColumn {
            side: JoinSide::Build,
            index: 1,
        },
        JoinFilterColumn {
            side: JoinSide::Build,
            index: 2,
        },
        JoinFilterColumn {
            side: JoinSide::Probe,
            index: 0,
        },
    ];
    let sides = (coalesced(lower), scan_with("t3", &["c"], 1, false));
    let tree = unload(filtered_join(
        vec![(3, 0)],
        sides,
        filter,
        columns,
        Some(vec![4]),
    ));
    let order = join(join(relation(1), relation(0)), relation(2));
    let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
    let joins = hash_joins(ordered.as_ref());
    // Below: t2 (b) builds and t1 (a, x, y) probes, so its own output is b, a, x, y.
    assert_eq!(joins[1].projection, Some(vec![0, 3, 2]));
}

/// Two clusters under a union, the second with a third inside its aggregate: each comes back with
/// its sides swapped, so each builds from t3 and the inner one from t2.
#[test]
fn every_cluster_is_reassembled_side_by_side_and_nested() {
    let toy = frames();
    let nested = {
        let lower = hash_join(
            JoinType::Inner,
            vec![(0, 0)],
            coalesced(toy.scan_per_group("t1", &["a"])),
            toy.scan_per_group("t2", &["b"]),
            None,
        );
        let sides = (grouped(lower, &[0, 1]), toy.scan_per_group("t3", &["c"]));
        hash_join(
            JoinType::Inner,
            vec![(1, 0)],
            sides.0,
            sides.1,
            Some(vec![0, 2]),
        )
    };
    let first = chain(&toy, None);
    let schema = first.kind().schema().cloned().expect("a schema");
    let union: Box<dyn GpuNode> = Box::new(GpuUnion::new(vec![first, nested], schema));
    assert_eq!(
        clusters(union.as_ref())
            .expect("the clusters")
            .clusters
            .len(),
        3
    );
    let rebuilt = reordered(union.as_ref(), 1, swapped);
    let (first, second) = (rebuilt.children()[0], rebuilt.children()[1]);
    let builds = [first.children()[0], second.children()[0]];
    assert_eq!(builds.map(table_under), ["t3", "t3"]);
    let inner = hash_joins(second)[1];
    assert_eq!(table_under(inner.children()[0]), "t2");
}

#[test]
fn a_join_that_only_a_residual_connects_is_refused() {
    let toy = frames();
    let tree = chain(&toy, Some(a_plus_c()));
    let order = join(join(relation(0), relation(2)), relation(1));
    invalid(disassembled(tree.as_ref(), 1, &order, 1), "no key");
}

#[test]
fn a_join_that_no_edge_crosses_is_refused() {
    let toy = frames();
    let tree = chain(&toy, None);
    let order = join(join(relation(0), relation(2)), relation(1));
    invalid(disassembled(tree.as_ref(), 1, &order, 1), "no key");
}

/// At four lanes t3 builds shuffled on `c` and coalesced, and t1 ⋈ t2 probes shuffled on `b`.
#[test]
fn at_four_lanes_each_side_is_shuffled_on_its_keys_and_the_build_coalesced() {
    let tree = chain_on(4, false, false);
    let order = join(relation(2), join(relation(0), relation(1)));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    let build = kinds(rebuilt.children()[0]);
    assert_eq!(build[..2], ["GpuCoalesceAllBatches", "  GpuEmitPartitions"]);
    assert!(child(rebuilt.as_ref(), &[0, 0]).contains("hash=[c@0]"));
    let probe = child(rebuilt.as_ref(), &[1]);
    assert!(
        probe.starts_with("GpuEmitPartitions: hash=[b@1]"),
        "{probe}"
    );
    assert_eq!(lanes(rebuilt.as_ref()), 4);
}

#[test]
fn a_join_holding_null_equal_to_null_is_rebuilt_holding_it() {
    let toy = frames();
    let lower = null_equal_join(
        vec![(0, 0)],
        coalesced(toy.scan_per_group("t1", &["a"])),
        toy.scan_per_group("t2", &["b"]),
    );
    let probe = toy.scan_per_group("t3", &["c"]);
    let tree = hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        coalesced(lower),
        probe,
        Some(vec![0, 2]),
    );
    let written = clusters(tree.as_ref()).expect("the clusters").clusters[0]
        .written
        .clone();
    let rebuilt = disassembled(tree.as_ref(), 1, &written, 1).expect("the disassembly");
    let joins = hash_joins(rebuilt.as_ref());
    assert!(!joins[0].null_equals_null && joins[1].null_equals_null);
}

/// t3 joins t1 and t2 both, and t1 and t2 hold NULL equal: joining t1 to t3 first leaves both
/// rules to the second join.
#[test]
fn edges_that_disagree_on_null_equality_are_not_joined_as_one() {
    let toy = frames();
    let lower = null_equal_join(
        vec![(0, 0)],
        coalesced(toy.scan_per_group("t1", &["a"])),
        toy.scan_per_group("t2", &["b"]),
    );
    let probe = toy.scan_per_group("t3", &["c"]);
    let keys = vec![(1, 0), (0, 0)];
    let tree = hash_join(
        JoinType::Inner,
        keys,
        coalesced(lower),
        probe,
        Some(vec![0, 2]),
    );
    let order = join(join(relation(0), relation(2)), relation(1));
    invalid(disassembled(tree.as_ref(), 1, &order, 1), "NULL");
}

/// t3 builds and t1 ⋈ t2 probes on `b`: the probe is shuffled on `b`, which can hold a NULL, so
/// the filter goes below that shuffle; t3's `c` holds none, so its shuffle has no filter.
#[test]
fn reassembly_puts_the_null_key_filter_below_each_shuffle_of_a_key_that_can_hold_a_null() {
    let tree = chain_on(4, true, false);
    let order = join(relation(2), join(relation(0), relation(1)));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    assert!(child(rebuilt.as_ref(), &[1]).starts_with("GpuEmitPartitions"));
    let filter = child(rebuilt.as_ref(), &[1, 0]);
    assert!(
        filter.starts_with("GpuFilter: predicate=b@1 IS NOT NULL"),
        "{filter}"
    );
    assert!(!render_plan(rebuilt.children()[0]).contains("GpuFilter"));
}

/// A Left join keeps its build's unmatched rows, so its build is shuffled with no filter, though
/// `b` can hold a NULL; its probe goes through the filter on `c`.
#[test]
fn a_side_whose_unmatched_rows_are_emitted_gets_no_null_key_filter() {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(scan_with("t1", &["a"], 4, false)),
        scan_with("t2", &["b"], 4, true),
        None,
    );
    let probe = scan_with("t3", &["c"], 4, true);
    let tree = hash_join(
        JoinType::Left,
        vec![(1, 0)],
        coalesced(lower),
        probe,
        Some(vec![0, 2]),
    );
    let written = clusters(tree.as_ref()).expect("the clusters").clusters[0]
        .written
        .clone();
    let rebuilt = disassembled(tree.as_ref(), 1, &written, 4).expect("the disassembly");
    assert!(child(rebuilt.as_ref(), &[0, 0]).starts_with("GpuEmitPartitions"));
    assert!(!child(rebuilt.as_ref(), &[0, 0, 0]).starts_with("GpuFilter"));
    assert!(child(rebuilt.as_ref(), &[1, 0]).starts_with("GpuFilter: predicate=c@0 IS NOT NULL"));
}

/// Each join type rebuilt at four lanes over two sides that can hold a NULL filters the NULL
/// keys of the sides `null_key_droppable` names, and no other.
#[test]
fn the_null_key_drop_table_is_the_planner_s() {
    let types = [
        JoinType::Inner,
        JoinType::Left,
        JoinType::Right,
        JoinType::Full,
        JoinType::LeftSemi,
        JoinType::LeftAnti,
        JoinType::RightSemi,
        JoinType::RightAnti,
    ];
    for join_type in types {
        let build = coalesced(scan_with("t1", &["a"], 4, true));
        let tree = hash_join(
            join_type,
            vec![(0, 0)],
            build,
            scan_with("t2", &["b"], 4, true),
            None,
        );
        let written = join(relation(0), relation(1));
        let rebuilt = disassembled(tree.as_ref(), 1, &written, 4).expect("the disassembly");
        let filtered = |side: usize| render_plan(rebuilt.children()[side]).contains("IS NOT NULL");
        assert_eq!(
            (filtered(0), filtered(1)),
            null_key_droppable(join_type),
            "{join_type:?}"
        );
    }
}

/// Either side's key is NULL where a full join padded it, so neither hashes its output.
#[test]
fn a_full_join_s_output_is_hashed_on_neither_side() {
    let build = coalesced(emit(scan_with("t1", &["a"], 1, false), &[0]));
    let probe = emit(scan_with("t2", &["b"], 1, false), &[0]);
    let tree = hash_join(JoinType::Full, vec![(0, 0)], build, probe, None);
    let written = join(relation(0), relation(1));
    let rebuilt = disassembled(tree.as_ref(), 1, &written, 4).expect("the disassembly");
    assert!(line(rebuilt.as_ref()).contains("join_type=Full"));
    assert_eq!(hash_of(rebuilt.as_ref()), None);
}

/// `ms` cut to one row: the one-row relation of q23's shape.
fn one_row(toy: &Toy) -> Box<dyn GpuNode> {
    let interval = RowInterval {
        skip: 0,
        fetch: Some(1),
    };
    let limited = Box::new(GpuLimit::new(
        coalesced(toy.scan_per_group("ms", &["a"])),
        interval,
    ));
    project(
        limited,
        vec![(
            col(0, "a"),
            "m",
            datafusion::arrow::datatypes::DataType::Int64,
        )],
    )
}

/// cust ⋈ ss on c = sc, picked to (q, c) by a project or by the join.
fn customers(toy: &Toy, folded: bool) -> Box<dyn GpuNode> {
    let build = coalesced(toy.scan_per_group("cust", &["c"]));
    let probe = toy.scan_per_group("ss", &["sc", "q"]);
    match folded {
        true => hash_join(
            JoinType::Inner,
            vec![(0, 0)],
            build,
            probe,
            Some(vec![2, 0]),
        ),
        false => {
            let joined = hash_join(JoinType::Inner, vec![(0, 0)], build, probe, None);
            let int64 = datafusion::arrow::datatypes::DataType::Int64;
            project(
                joined,
                vec![(col(2, "q"), "q", int64.clone()), (col(0, "c"), "c", int64)],
            )
        }
    }
}

/// `Q23`: the one-row `m` crossed onto customers' sales.
fn q23(toy: &Toy) -> Box<dyn GpuNode> {
    cross_join(one_row(toy), customers(toy, false), None)
}

/// `Q23` at four lanes: the hash join on four lanes, merged onto one for the cross join.
fn q23_four(toy: &Toy) -> Box<dyn GpuNode> {
    let build = coalesced(emit(toy.scan_per_group("cust", &["c"]), &[0]));
    let probe = emit(toy.scan_per_group("ss", &["sc", "q"]), &[0]);
    let joined = hash_join(JoinType::Inner, vec![(0, 0)], build, probe, None);
    let int64 = datafusion::arrow::datatypes::DataType::Int64;
    let picked = project(
        joined,
        vec![(col(2, "q"), "q", int64.clone()), (col(0, "c"), "c", int64)],
    );
    cross_join(
        one_row(toy),
        Box::new(GpuMergePartitions::new(picked)),
        None,
    )
}

/// The written order of a one-row cluster disassembles to the plan, the project's pick folded
/// into the join as every rebuilt join takes it.
#[test]
fn the_written_order_of_a_one_row_cluster_is_the_plan_order() {
    let toy = frames();
    let tree = q23(&toy);
    let written = join(relation(0), join(relation(1), relation(2)));
    assert_eq!(
        clusters(tree.as_ref()).expect("the clusters").clusters[0].written,
        written
    );
    let rebuilt = disassembled(tree.as_ref(), 1, &written, 1).expect("the disassembly");
    let folded = cross_join(one_row(&toy), customers(&toy, true), None);
    assert_ne!(render_plan(folded.as_ref()), render_plan(tree.as_ref()));
    assert_eq!(render_plan(rebuilt.as_ref()), render_plan(folded.as_ref()));
}

#[test]
fn a_cross_join_is_rebuilt_on_one_lane() {
    let toy = frames();
    let tree = unload(q23(&toy));
    let order = join(join(relation(0), relation(1)), relation(2));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 1).expect("the disassembly");
    let root = line(rebuilt.as_ref());
    assert!(
        root.starts_with("GpuHashJoin") && root.contains("on=[(c@1, sc@0)]"),
        "{root}"
    );
    assert_eq!(rebuilt.kind().schema(), tree.children()[0].kind().schema());
    assert!(child(rebuilt.as_ref(), &[0]).starts_with("GpuCoalesceAllBatches"));
    let cross = child(rebuilt.as_ref(), &[0, 0]);
    assert!(
        cross.starts_with("GpuCrossJoin: lanes=1, batches=multiple"),
        "{cross}"
    );
    assert!(
        !cross.contains("hashed_on") && !cross.contains("projection"),
        "{cross}"
    );
    let cross_node = rebuilt.children()[0].children()[0];
    assert_eq!(line(cross_node.children()[0]), line(one_row(&toy).as_ref()));
    assert_eq!(table_under(cross_node.children()[1]), "cust");
    let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
    let (rows, text) = answer(ordered.as_ref());
    assert_eq!((rows, text), answer(tree.as_ref()));
    assert_eq!(rows, 3);
}

#[test]
fn at_four_lanes_the_cross_join_merges_and_the_root_comes_back_to_one_lane() {
    let toy = frames();
    let tree = unload(q23_four(&toy));
    let order = join(join(relation(0), relation(1)), relation(2));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    assert!(line(rebuilt.as_ref()).starts_with("GpuMergePartitions"));
    assert_eq!(lanes(rebuilt.as_ref()), 1);
    assert_eq!(rebuilt.kind().schema(), tree.children()[0].kind().schema());
    let joined = rebuilt.children()[0];
    assert!(line(joined).starts_with("GpuHashJoin") && lanes(joined) == 4);
    assert!(child(joined, &[0]).starts_with("GpuCoalesceAllBatches"));
    assert!(child(joined, &[0, 0]).starts_with("GpuEmitPartitions: hash=[c@1]"));
    let cross = joined.children()[0].children()[0].children()[0];
    assert!(line(cross).starts_with("GpuCrossJoin") && lanes(cross) == 1);
    assert_eq!(
        cross.children().into_iter().map(lanes).collect::<Vec<_>>(),
        [1, 1]
    );
    let ordered = reordered(tree.as_ref(), 4, |_| order.clone());
    assert_eq!(answer(ordered.as_ref()), answer(tree.as_ref()));
}

/// The one-row relation emitted onto four lanes: the cross join merges each side onto one.
#[test]
fn a_cross_join_merges_sides_on_more_lanes_onto_one() {
    let toy = frames();
    let build = coalesced(emit(toy.scan_per_group("cust", &["c"]), &[0]));
    let probe = emit(toy.scan_per_group("ss", &["sc", "q"]), &[0]);
    let joined = hash_join(JoinType::Inner, vec![(0, 0)], build, probe, None);
    let int64 = datafusion::arrow::datatypes::DataType::Int64;
    let picked = project(
        joined,
        vec![(col(2, "q"), "q", int64.clone()), (col(0, "c"), "c", int64)],
    );
    let one_row = Box::new(GpuMergePartitions::new(emit(one_row(&toy), &[0])));
    let tree = unload(cross_join(
        one_row,
        Box::new(GpuMergePartitions::new(picked)),
        None,
    ));
    let order = join(join(relation(0), relation(1)), relation(2));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    let joined = rebuilt.children()[0];
    let cross = joined.children()[0].children()[0].children()[0];
    assert!(
        line(cross).starts_with("GpuCrossJoin"),
        "{}",
        render_plan(rebuilt.as_ref())
    );
    assert_eq!(
        cross.children().into_iter().map(lanes).collect::<Vec<_>>(),
        [1, 1]
    );
    let ordered = reordered(tree.as_ref(), 4, |_| order.clone());
    assert_eq!(answer(ordered.as_ref()), answer(tree.as_ref()));
}

/// customer builds on c; the cross join of the one-row relation onto store_sales probes on sc.
#[test]
fn a_key_edge_makes_a_hash_join_whatever_one_row_edges_cross() {
    let toy = frames();
    let tree = unload(q23(&toy));
    let order = join(relation(1), join(relation(0), relation(2)));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 1).expect("the disassembly");
    let root = line(rebuilt.as_ref());
    assert!(
        root.starts_with("GpuHashJoin") && root.contains("on=[(c@0, sc@2)]"),
        "{root}"
    );
    let cross = child(rebuilt.as_ref(), &[1]);
    assert!(
        cross.starts_with("GpuCrossJoin") && cross.contains("projection=[m@0, q@2, sc@1]"),
        "{cross}"
    );
    let ordered = reordered(tree.as_ref(), 1, |_| order.clone());
    assert_eq!(answer(ordered.as_ref()), answer(tree.as_ref()));
}

/// At four lanes the planner kept customer ⋈ store_sales on one lane.
#[test]
fn a_join_crossing_in_a_one_row_relation_keeps_the_lanes_the_plan_had() {
    let toy = frames();
    let tree = q23(&toy);
    let order = join(join(relation(0), relation(1)), relation(2));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    assert!(line(rebuilt.as_ref()).starts_with("GpuHashJoin") && lanes(rebuilt.as_ref()) == 1);
}

/// t1 keys the one-row relation's row, so only that relation's edge joins t1 to t2. The finder
/// walls such a cross join; built by hand, the cluster admits it, and the disassembly refuses it.
#[test]
fn a_cross_join_of_two_larger_sides_is_refused() {
    let toy = frames();
    let crossed = cross_join(one_row(&toy), toy.scan_per_group("t2", &["b"]), None);
    let tree = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(toy.scan_per_group("t1", &["a"])),
        crossed,
        None,
    );
    let seed = Indexed::of(tree.as_ref());
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    let cluster = &mut found.clusters[0];
    let rel = |relation, ordinal| crate::optimizer::RelColumn { relation, ordinal };
    let edge = |left, right, keys| crate::optimizer::Edge {
        left,
        right,
        keys,
        null_equals_null: false,
        residual: None,
        kind: JoinType::Inner,
        builds_left: true,
    };
    cluster.relations = vec![seed_relation(2), seed_relation(4), seed_relation(8)];
    cluster.edges = vec![
        edge(0b001, 0b010, vec![(rel(0, 0), rel(1, 0))]),
        edge(0b010, 0b001, Vec::new()),
        edge(0b010, 0b100, Vec::new()),
    ];
    cluster.output = vec![rel(0, 0), rel(1, 0), rel(2, 0)];
    cluster.one_row_relations = 0b010;
    assert_eq!(table_under(seed.nodes[8]), "t2");
    let relations = (cluster.relations.iter())
        .map(|r| (copied(seed.nodes[r.root]), Vec::new()))
        .collect();
    let order = join(join(relation(0), relation(1)), relation(2));
    let found = disassemble(cluster, &order, &seed, relations, 1).map(|part| part.node);
    invalid(found, "more than one row");
}

fn seed_relation(root: usize) -> crate::optimizer::Relation {
    crate::optimizer::Relation {
        root,
        ordinal: None,
        name: String::new(),
    }
}

/// A one-row relation crossed in below a hash join on four lanes, the root's hash read above.
fn crossed_below(toy: &Toy) -> Box<dyn GpuNode> {
    let build = coalesced(emit(toy.scan_per_group("t1", &["a"]), &[0]));
    let crossed = cross_join(one_row(toy), toy.scan_per_group("t2", &["b"]), None);
    hash_join(
        JoinType::Inner,
        vec![(0, 1)],
        build,
        emit(crossed, &[1]),
        None,
    )
}

#[test]
fn planned_lanes_leave_one_row_relations_out() {
    let toy = frames();
    let four = q23_four(&toy);
    let found = clusters(four.as_ref()).expect("the clusters");
    let planned = planned_lanes(&found.clusters[0], &Indexed::of(four.as_ref()));
    assert_eq!(planned.into_iter().collect::<Vec<_>>(), [(0b110, 4)]);
    // Crossed in below the hash join: the join keeps its four lanes under the mask without it.
    let below = crossed_below(&toy);
    let found = clusters(below.as_ref()).expect("the clusters");
    assert_eq!(found.clusters[0].one_row_relations, 0b010);
    let planned = planned_lanes(&found.clusters[0], &Indexed::of(below.as_ref()));
    assert_eq!(planned.into_iter().collect::<Vec<_>>(), [(0b101, 4)]);
}

#[test]
fn a_cross_join_rebuilt_on_top_is_shuffled_back_onto_the_hash_the_root_had() {
    let toy = frames();
    let tree = crossed_below(&toy);
    assert!(clusters(tree.as_ref()).expect("the clusters").clusters[0].hash_read_above);
    let order = join(relation(1), join(relation(0), relation(2)));
    let rebuilt = disassembled(tree.as_ref(), 1, &order, 4).expect("the disassembly");
    let root = line(rebuilt.as_ref());
    assert!(root.starts_with("GpuEmitPartitions: hash=[a@0]"), "{root}");
    assert_eq!(
        (lanes(rebuilt.as_ref()), hash_of(rebuilt.as_ref())),
        (4, Some(vec![0]))
    );
    assert!(child(rebuilt.as_ref(), &[0]).starts_with("GpuCrossJoin"));
    assert_eq!(rebuilt.kind().schema(), tree.kind().schema());
    // Run under a merge onto one lane, which reads no hash.
    let merged = |root: Box<dyn GpuNode>| unload(Box::new(GpuMergePartitions::new(root)));
    let written = merged(crossed_below(&toy));
    let ordered = reordered(written.as_ref(), 4, |_| order.clone());
    let (rows, text) = answer(ordered.as_ref());
    assert_eq!((rows, text), answer(written.as_ref()));
    assert_eq!(rows, 4);
}
