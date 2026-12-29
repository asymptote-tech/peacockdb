//! What DPhyp is asked of a set (`test_join_order.py`): the set's rows by the estimator's
//! formulas, the columns the joins above need of it, its bytes, which side of each join builds,
//! and the numbering DPhyp's relations and edges take. A one-row relation is a `LIMIT 1`.

use std::collections::{BTreeSet, HashMap};

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use super::super::orient::{orient, planned_lanes};
use super::super::seed::batch_count;
use super::super::sets::{SetEstimates, bytes};
use super::super::solve::{dphyp_edges, numbering, order};
use super::{UNBOUNDED, emit, logged, scan_on};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::tests::toy::unload;
use crate::optimizer::tests::toy::{Table, Toy, arithmetic, binary, coalesced, col, cross_join};
use crate::optimizer::tests::toy::{empty, fields_of, filter, hash_join, int, ints, project};
use crate::optimizer::{Estimator, PlanningCounts, Tree, clusters, joining};
use crate::optimizer::{RelColumn, whole};
use crate::plan::{BinaryOp, GpuHashJoin, GpuLimit, GpuMergePartitions, GpuNode, JoinFilterColumn};
use crate::plan::{JoinSide, RowInterval};

/// A tree as the decision log writes it: `((0,1),2)`.
fn tree(text: &str) -> Tree {
    fn parse(text: &[u8], at: &mut usize) -> Tree {
        if text[*at] == b'(' {
            *at += 1;
            let build = parse(text, at);
            *at += 1;
            let probe = parse(text, at);
            *at += 1;
            return Tree::Join(Box::new(build), Box::new(probe));
        }
        let start = *at;
        while text[*at].is_ascii_digit() {
            *at += 1;
        }
        let digits = std::str::from_utf8(&text[start..*at]).expect("digits");
        Tree::Relation(digits.parse().expect("a relation"))
    }
    parse(text.as_bytes(), &mut 0)
}

/// The masks a tree joins, whichever side of each builds.
fn joined_sets(tree: &Tree) -> BTreeSet<u64> {
    fn walk(tree: &Tree, found: &mut BTreeSet<u64>) -> u64 {
        match tree {
            Tree::Relation(index) => 1 << index,
            Tree::Join(build, probe) => {
                let mask = walk(build, found) | walk(probe, found);
                found.insert(mask);
                mask
            }
        }
    }
    let mut found = BTreeSet::new();
    walk(tree, &mut found);
    found
}

fn table(name: &'static str, columns: Vec<(&'static str, Vec<i64>)>, per_group: usize) -> Table {
    (
        name,
        columns.into_iter().map(|(c, v)| (c, ints(v))).collect(),
        per_group,
    )
}

/// `TABLES` of the prototype's estimator tests, the orders three times: in one, five and forty
/// batches.
fn tables() -> Toy {
    let orders = |name, per_group| {
        table(
            name,
            vec![("ok", (0..40).map(|i| i % 5).collect())],
            per_group,
        )
    };
    Toy::new(
        "join_order_tables",
        vec![
            table("dates", vec![("dk", (0..1000).collect())], 1000),
            table(
                "sales",
                vec![("sk", (0..1000).map(|i| 500 + i / 10).collect())],
                1000,
            ),
            table(
                "spread",
                vec![("pk", (0..1000).map(|i| (i / 10) * 10).collect())],
                1000,
            ),
            table("cust", vec![("ck", (0..10).collect())], 10),
            orders("orders1", 40),
            orders("orders5", 8),
            orders("orders40", 1),
        ],
        &[],
    )
}

/// The `TABLES` of the non-inner cases: 25 nations; 1000 customers, 40 a nation; 10,000 orders
/// for the first 667 customers alone.
fn non_inner_tables() -> Toy {
    Toy::new(
        "join_order_non_inner",
        vec![
            table(
                "nat",
                vec![("nk", (0..25).collect()), ("nm", (0..25).collect())],
                25,
            ),
            table(
                "cus",
                vec![
                    ("ck", (0..1000).collect()),
                    ("cn", (0..1000).map(|k| k % 25).collect()),
                ],
                1000,
            ),
            table(
                "ord",
                vec![
                    ("ok", (0..10_000).collect()),
                    ("oc", (0..10_000).map(|i| i % 667).collect()),
                ],
                10_000,
            ),
        ],
        &[],
    )
}

/// tpcds q23's best_ss_customer cut by a hundred: 1,000 customers and 27,500 store sales in 40
/// row groups; the one-row relations' tables; `ONE_ROW_STAR`'s and `ONE_ROW_CHAIN`'s.
fn one_row_tables() -> Toy {
    let one = |name| table(name, vec![("a", vec![1])], 1);
    Toy::new(
        "join_order_one_row",
        vec![
            table("ms", vec![("a", vec![1, 2, 3])], 3),
            table("cust", vec![("c", (0..1000).collect())], 1000),
            table(
                "ss",
                vec![
                    ("sc", (0..27_500).map(|i| i % 1000).collect()),
                    ("q", (0..27_500).collect()),
                ],
                688,
            ),
            one("t1"),
            one("t2"),
            one("r"),
            table("ta", vec![("a", vec![1])], 1),
            table("tb", vec![("b", vec![1])], 1),
            table("da", vec![("a", vec![0, 1])], 2),
            table("dc", vec![("c", vec![0, 1])], 2),
            table(
                "fact",
                vec![
                    ("ka", (0..1000).map(|i| i % 100).collect()),
                    ("kc", (0..1000).map(|i| i / 10).collect()),
                ],
                1000,
            ),
            table("xa", vec![("a", (0..100).collect())], 100),
            table("xb", vec![("b", (0..100).collect())], 100),
            table("xc", vec![("c", (0..100).collect())], 100),
        ],
        &[],
    )
}

/// `f` over the sets of `tree`'s first cluster, estimated on `toy`.
fn with_sets<R>(toy: &Toy, tree: &dyn GpuNode, f: impl FnOnce(&SetEstimates<'_, '_>) -> R) -> R {
    let planned = toy.estimate(tree);
    let found = clusters(tree).expect("the clusters");
    let seed = Indexed::of(tree);
    let sets = SetEstimates::new(&found.clusters[0], &seed, &planned);
    f(&sets)
}

fn rows(sets: &SetEstimates<'_, '_>, mask: u64) -> f64 {
    sets.rows(mask).expect("the rows")
}

fn cost(sets: &SetEstimates<'_, '_>, mask: u64) -> f64 {
    sets.cost(mask).expect("the cost")
}

/// `text` oriented at `lanes` lanes with no lanes the plan had.
fn oriented(sets: &SetEstimates<'_, '_>, text: &str, lanes: usize) -> Tree {
    orient(&tree(text), sets, lanes, &HashMap::new()).expect("the orientation")
}

/// The estimate's width of `columns`, each an output column of a relation root.
fn width(sets: &SetEstimates<'_, '_>, columns: &[RelColumn]) -> f64 {
    let fields: Vec<_> = columns.iter().map(|c| sets.field(*c)).collect();
    let estimates: Vec<_> = (columns.iter())
        .map(|c| {
            sets.planned
                .at(sets.cluster.relations[c.relation].root)
                .columns[c.ordinal as usize]
                .clone()
        })
        .collect();
    Estimator::row_width(&fields, &estimates).expect("a width")
}

fn rel(relation: usize, ordinal: u32) -> RelColumn {
    RelColumn { relation, ordinal }
}

/// `STAR`: dates joined to sales and then to spread, each on the date key.
fn star(toy: &Toy) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("dates", &["dk"]),
        toy.scan("sales", &["sk"]),
        None,
    );
    let top = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        lower,
        toy.scan("spread", &["pk"]),
        Some(vec![0, 1]),
    );
    unload(top)
}

#[test]
fn the_whole_set_in_the_plan_s_own_order_is_the_plan_s_estimate() {
    let toy = tables();
    let tree = star(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        let names: Vec<String> = sets
            .cluster
            .relations
            .iter()
            .map(|r| r.name.clone())
            .collect();
        assert_eq!(names, ["dates", "sales", "spread"]);
        let root = sets.cluster.root;
        assert!((rows(sets, 0b111) - sets.planned.at(root).rows).abs() < 1e-6);
        let lower = sets.seed.child(root, 0);
        assert!((rows(sets, 0b011) - sets.planned.at(lower).rows).abs() < 1e-6);
    });
}

#[test]
fn a_set_needs_the_cluster_s_output_and_the_keys_of_every_edge_that_leaves_it() {
    let toy = tables();
    let tree = star(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        // The cluster outputs dates.dk and sales.sk; dates also keys the edge to spread.
        assert_eq!(sets.needed(0b011), [rel(0, 0), rel(1, 0)]);
        // Dates and spread pass on dates.dk: the output and the key to sales are one column.
        assert_eq!(sets.needed(0b101), [rel(0, 0)]);
        assert_eq!(sets.needed(0b111), [rel(0, 0), rel(1, 0)]);
    });
}

/// Past the output and the keys, a residual's columns come in the order it reads them: t1's `y`
/// before its `x`, though its filter columns list `x` first.
#[test]
fn a_set_needs_a_residual_s_columns_in_the_order_it_reads_them() {
    let toy = Toy::new(
        "join_order_residual",
        vec![
            table(
                "t1",
                vec![("a", vec![1, 2]), ("x", vec![1, 2]), ("y", vec![1, 2])],
                2,
            ),
            table("t2", vec![("b", vec![1, 2])], 2),
            table("t3", vec![("c", vec![1, 2])], 2),
        ],
        &[],
    );
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("t1", &["a", "x", "y"]),
        toy.scan("t2", &["b"]),
        None,
    );
    let probe = toy.scan("t3", &["c"]);
    let fields = [fields_of(lower.as_ref()), fields_of(probe.as_ref())].concat();
    let reads = binary(
        arithmetic(col(1, "y"), BinaryOp::Plus, col(0, "x")),
        BinaryOp::Gt,
        col(2, "c"),
    );
    let tree = Box::new(GpuHashJoin::new(
        lower,
        probe,
        JoinType::Inner,
        vec![(3, 0)],
        Some(reads),
        vec![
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
        ],
        false,
        Some(vec![4]),
        crate::optimizer::tests::toy::fields_schema(vec![fields[4].clone()]),
    ));
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(sets.needed(0b001), [rel(0, 0), rel(0, 2), rel(0, 1)]);
    });
}

#[test]
fn a_set_costs_its_rows_times_the_width_of_what_it_passes_on() {
    let toy = tables();
    let tree = star(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        let wide = width(sets, &[rel(0, 0), rel(1, 0)]);
        assert_eq!(cost(sets, 0b011), bytes(rows(sets, 0b011), wide));
    });
}

/// σ(nat) ⋈ (cus `join_type` ord): the lower join outputs `columns` of (ck, cn, ok), the upper
/// all of them but the nation key.
fn under_nation(toy: &Toy, join_type: JoinType, columns: &[u32]) -> Box<dyn GpuNode> {
    let nation = coalesced(filter(
        toy.scan("nat", &["nk", "nm"]),
        binary(col(1, "nm"), BinaryOp::Eq, int(6)),
        Some(vec![0]),
    ));
    let customers = coalesced(toy.scan("cus", &["ck", "cn"]));
    let lower = hash_join(
        join_type,
        vec![(0, 1)],
        customers,
        toy.scan("ord", &["ok", "oc"]),
        Some(columns.to_vec()),
    );
    let outer: Vec<u32> = (0..columns.len() as u32)
        .filter(|&i| i != 1)
        .map(|i| i + 1)
        .collect();
    unload(hash_join(
        JoinType::Inner,
        vec![(0, 1)],
        nation,
        lower,
        Some(outer),
    ))
}

#[test]
fn a_set_made_by_a_left_semi_or_anti_join_is_estimated_as_the_estimator_estimates_that_join() {
    let toy = non_inner_tables();
    let plans = [
        under_nation(&toy, JoinType::Left, &[0, 1, 2]),
        under_nation(&toy, JoinType::LeftSemi, &[0, 1]),
        under_nation(&toy, JoinType::LeftAnti, &[0, 1]),
    ];
    let mut whole_sets = Vec::new();
    for plan in &plans {
        with_sets(&toy, plan.as_ref(), |sets| {
            // nation r0, customers r1, orders r2: the plan's own lower join is customers with
            // orders.
            let lower = sets.seed.child(sets.cluster.root, 1);
            assert!((rows(sets, 0b110) - sets.planned.at(lower).rows).abs() < 1e-6);
            whole_sets.push((rows(sets, 0b111), rows(sets, 0b011)));
        });
    }
    let [(left, left_pair), (semi, semi_pair), (anti, _)] = whole_sets[..] else {
        panic!("three plans")
    };
    // A left join keeps every row of the one nation's customers, a semi or an anti join some.
    assert!(left >= left_pair);
    assert!(semi + anti <= semi_pair * (1.0 + 1e-9));
}

/// customers (10 rows) and orders (40), the orders built as the plan has it, its scan emitting
/// the batches of `orders`.
fn pair(toy: &Toy, orders: &str) -> Box<dyn GpuNode> {
    let built = toy.scan_per_group(orders, &["ok"]);
    unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        built,
        toy.scan("cust", &["ck"]),
        None,
    ))
}

#[test]
fn the_smaller_side_builds_where_the_probe_s_batches_cost_nothing_more() {
    let toy = tables();
    let tree = pair(&toy, "orders1");
    with_sets(&toy, tree.as_ref(), |sets| {
        // 10 customers build, 40 orders probe.
        assert_eq!(oriented(sets, "(0,1)", 1), tree_of("(1,0)"));
        assert_eq!(oriented(sets, "(1,0)", 1), tree_of("(1,0)"));
    });
}

fn tree_of(text: &str) -> Tree {
    tree(text)
}

/// 40 order batches: the customers' build is priced at 1 + 40 times its bytes, the orders' at
/// 1 + 1, per the customers' single batch (#294).
#[test]
fn the_probe_s_batches_can_make_the_larger_side_the_cheaper_build() {
    let toy = tables();
    let tree = pair(&toy, "orders40");
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(oriented(sets, "(1,0)", 1), tree_of("(0,1)"));
    });
}

/// 5 order batches. At one lane the customers build: 81 · (1 + 5) against 325 · (1 + 1). At four
/// each probe is shuffled first, every batch cut into four up to one a row: building the
/// customers pays for min(5 · 4, 40) = 20 order batches, 81 · 21, and building the orders for
/// min(1 · 4, 10) = 4 customer batches, 325 · 5.
#[test]
fn a_probe_shuffled_onto_the_join_s_lanes_is_cut_into_as_many_batches_as_it_has_rows_for() {
    let toy = tables();
    let tree = pair(&toy, "orders5");
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(oriented(sets, "(0,1)", 1), tree_of("(1,0)"));
        assert_eq!(oriented(sets, "(0,1)", 4), tree_of("(0,1)"));
    });
}

#[test]
fn a_join_emits_a_batch_per_probe_batch_and_a_single_batch_node_one_per_lane() {
    let toy = tables();
    let tree = pair(&toy, "orders40");
    with_sets(&toy, tree.as_ref(), |sets| {
        let node = |at: usize| batch_count(sets.seed.nodes[at]);
        let [orders, cust] = [0, 1].map(|r| node(sets.cluster.relations[r].root));
        assert_eq!((orders, cust, node(sets.cluster.root)), (40, 1, 1));
    });
    assert_eq!(
        batch_count(coalesced(scan_on("cust", &["ck"], 4)).as_ref()),
        4
    );
}

/// `table`'s first row: a one-row relation, its column named `name`.
fn one_row(toy: &Toy, table: &str, name: &str) -> Box<dyn GpuNode> {
    let interval = RowInterval {
        skip: 0,
        fetch: Some(1),
    };
    let limited = Box::new(GpuLimit::new(coalesced(toy.scan(table, &["a"])), interval));
    project(limited, vec![(col(0, "a"), name, DataType::Int64)])
}

/// (q, c) of cust ⋈ ss on c = sc.
fn picked(joined: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    project(
        joined,
        vec![
            (col(2, "q"), "q", DataType::Int64),
            (col(0, "c"), "c", DataType::Int64),
        ],
    )
}

/// `Q23`: max_store_sales r0, customer r1, store_sales r2.
fn q23(toy: &Toy) -> Box<dyn GpuNode> {
    let joined = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        coalesced(toy.scan("cust", &["c"])),
        toy.scan("ss", &["sc", "q"]),
        None,
    );
    unload(cross_join(one_row(toy, "ms", "m"), picked(joined), None))
}

/// `Q23` at four lanes, store sales in its 40 batches.
fn q23_four(toy: &Toy) -> Box<dyn GpuNode> {
    let build = coalesced(emit(toy.scan("cust", &["c"]), &[0]));
    let probe = emit(toy.scan_per_group("ss", &["sc", "q"]), &[0]);
    let joined = hash_join(JoinType::Inner, vec![(0, 0)], build, probe, None);
    let merged = Box::new(GpuMergePartitions::new(picked(joined)));
    unload(cross_join(one_row(toy, "ms", "m"), merged, None))
}

#[test]
fn a_one_row_relation_multiplies_the_rows_of_the_set_it_joins() {
    let toy = one_row_tables();
    let tree = q23(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(
            [0, 1, 2].map(|r| rows(sets, 1 << r)),
            [1.0, 1000.0, 27_500.0]
        );
        assert_eq!(rows(sets, 0b110), 27_500.0);
        assert_eq!(rows(sets, 0b011), 1000.0);
        assert_eq!(rows(sets, 0b111), rows(sets, 0b110));
        assert_eq!(sets.needed(0b011), [rel(0, 0), rel(1, 0)]);
        let wide = width(sets, &[rel(0, 0), rel(1, 0)]);
        assert_eq!(cost(sets, 0b011), bytes(1000.0, wide));
    });
}

/// `tree`'s clusters ordered at `lanes` on `toy`, each's chosen tree.
fn chosen(toy: &Toy, tree: &dyn GpuNode, lanes: usize) -> Vec<Tree> {
    let planned = toy.estimate(tree);
    let mut found = clusters(tree).expect("the clusters");
    found.pin(&planned);
    let mut counts = PlanningCounts::new(&toy.footers, None);
    order(&mut found, tree, &planned, lanes, &mut counts).expect("the order");
    found
        .clusters
        .into_iter()
        .map(|c| c.chosen.expect("a chosen tree").tree)
        .collect()
}

/// The guard's two figures in the log of `tree`'s order.
fn guard(toy: &Toy, tree: &dyn GpuNode) -> (f64, f64) {
    let (_, text) = logged(toy, tree, 1, UNBOUNDED);
    let line = text
        .lines()
        .find(|l| l.starts_with("guard "))
        .expect("a guard fact");
    let figure = |key: &str| -> f64 {
        let field = line
            .split(' ')
            .find_map(|f| f.strip_prefix(key))
            .expect("the figure");
        field.parse().expect("a number")
    };
    (figure("written="), figure("ordered="))
}

#[test]
fn dphyp_crosses_the_one_row_relation_onto_the_smaller_side() {
    let toy = one_row_tables();
    let tree = q23(&toy);
    let [order] = &chosen(&toy, tree.as_ref(), 1)[..] else {
        panic!("one cluster")
    };
    assert_eq!(joined_sets(order), joined_sets(&tree_of("((0,1),2)")));
    let (written, ordered) = guard(&toy, tree.as_ref());
    assert!(ordered < written, "{ordered} against {written}");
}

/// t1's one row two columns wide and t2's one, crossed onto ta ⋈ tb, one row each.
fn two_one_row(toy: &Toy) -> Box<dyn GpuNode> {
    let n = col(0, "n");
    let wide = project(
        one_row(toy, "t1", "n"),
        vec![
            (n.clone(), "n", DataType::Int64),
            (arithmetic(n, BinaryOp::Plus, int(1)), "w", DataType::Int64),
        ],
    );
    let ab = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("ta", &["a"]),
        toy.scan("tb", &["b"]),
        None,
    );
    let inner = cross_join(one_row(toy, "t2", "n"), ab, None);
    unload(cross_join(wide, inner, None))
}

#[test]
fn the_one_row_side_builds() {
    let toy = one_row_tables();
    let tree = q23(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        let both = [
            oriented(sets, "((1,0),2)", 1),
            oriented(sets, "(2,(1,0))", 1),
        ];
        assert_eq!(both, [tree_of("((0,1),2)"), tree_of("((0,1),2)")]);
        let both = [
            oriented(sets, "(0,(1,2))", 1),
            oriented(sets, "((2,1),0)", 1),
        ];
        assert_eq!(both, [tree_of("(0,(1,2))"), tree_of("(0,(1,2))")]);
    });
    // Two one-row sides: the first given builds. The one-row pair over ta ⋈ tb, and t2 over ta.
    let tree = two_one_row(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(sets.cluster.one_row_relations, 0b0011);
        assert_eq!(oriented(sets, "(0,1)", 1), tree_of("(0,1)"));
        assert_eq!(oriented(sets, "(1,0)", 1), tree_of("(1,0)"));
        assert_eq!(oriented(sets, "((2,3),(0,1))", 1), tree_of("((0,1),(2,3))"));
        assert_eq!(oriented(sets, "(2,1)", 1), tree_of("(1,2)"));
    });
}

/// Store sales in 40 batches. On one lane max_store_sales ⋈ customer builds, 16,250 bytes · (1 +
/// 40) against 446,875 · (1 + 1). On the hash join's four lanes each probe batch is cut in four:
/// 16,250 · (1 + 160) against 446,875 · (1 + 4), and store sales builds. The cross join runs on
/// one lane, its customer batch merged, not cut: at four lanes too the hash join above sees 4 of
/// them, and store sales still builds.
#[test]
fn lanes_of_a_join_ignore_its_one_row_relations() {
    let toy = one_row_tables();
    let tree = q23_four(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        let planned = planned_lanes(sets.cluster, sets.seed);
        assert_eq!(
            planned.clone().into_iter().collect::<Vec<_>>(),
            [(0b110, 4)]
        );
        let given = tree_of("((0,1),2)");
        assert_eq!(oriented(sets, "((0,1),2)", 1), given);
        let with = |lanes| orient(&given, sets, lanes, &planned).expect("the orientation");
        assert_eq!(
            [with(1), with(4)],
            [tree_of("(2,(0,1))"), tree_of("(2,(0,1))")]
        );
    });
}

/// r one row over xa ⋈ (xb ⋈ xc), all three keys of one class.
fn one_row_chain(toy: &Toy) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("xb", &["b"]),
        toy.scan("xc", &["c"]),
        None,
    );
    let upper = hash_join(
        JoinType::Inner,
        vec![(0, 1)],
        toy.scan("xa", &["a"]),
        lower,
        None,
    );
    unload(cross_join(one_row(toy, "r", "n"), upper, None))
}

#[test]
fn a_one_row_relation_multiplies_every_set_it_joins() {
    let toy = one_row_tables();
    let tree = one_row_chain(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(sets.cluster.one_row_relations, 0b0001);
        for joined in [0b0010, 0b0100, 0b1000, 0b0110, 0b1010, 0b1100, 0b1110] {
            assert_eq!(
                rows(sets, joined | 1),
                rows(sets, joined) * rows(sets, 1),
                "{joined:#b}"
            );
        }
    });
}

/// r one row; dimensions da and dc two rows each, keyed to the fact on ka and kc; the upper join
/// filtered by `residual` where given.
fn one_row_star(toy: &Toy, residual: bool) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("da", &["a"]),
        toy.scan("fact", &["ka", "kc"]),
        None,
    );
    let probe = toy.scan("dc", &["c"]);
    let fields = [fields_of(lower.as_ref()), fields_of(probe.as_ref())].concat();
    let (filter, columns) = match residual {
        false => (None, Vec::new()),
        true => (
            Some(binary(col(0, "a"), BinaryOp::Lt, col(1, "c"))),
            vec![
                JoinFilterColumn {
                    side: JoinSide::Build,
                    index: 0,
                },
                JoinFilterColumn {
                    side: JoinSide::Probe,
                    index: 0,
                },
            ],
        ),
    };
    let upper = Box::new(GpuHashJoin::new(
        lower,
        probe,
        JoinType::Inner,
        vec![(2, 0)],
        filter,
        columns,
        false,
        None,
        crate::optimizer::tests::toy::fields_schema(fields),
    ));
    unload(cross_join(one_row(toy, "r", "n"), upper, None))
}

/// r0, da r1, fact r2, dc r3. Crossing da with dc makes 4 rows where da ⋈ fact makes 20, so
/// without the rule DPhyp would join them across r's edges alone.
#[test]
fn one_row_edges_never_cross_two_larger_relations() {
    let toy = one_row_tables();
    let tree = one_row_star(&toy, false);
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(sets.cluster.one_row_relations, 0b0001);
        assert_eq!(cost(sets, 0b1011), f64::INFINITY);
        assert!(cost(sets, 0b0011).is_finite() && cost(sets, 0b0111).is_finite());
    });
    let [order] = &chosen(&toy, tree.as_ref(), 1)[..] else {
        panic!("one cluster")
    };
    let found = clusters(tree.as_ref()).expect("the clusters");
    let cluster = &found.clusters[0];
    fn joins(tree: &Tree, found: &mut Vec<(u64, u64)>) -> u64 {
        match tree {
            Tree::Relation(index) => 1 << index,
            Tree::Join(build, probe) => {
                let pair = (joins(build, found), joins(probe, found));
                found.push(pair);
                pair.0 | pair.1
            }
        }
    }
    let mut pairs = Vec::new();
    joins(order, &mut pairs);
    for (build, probe) in pairs {
        let larger = !cluster.one_row_relations;
        if build & larger != 0 && probe & larger != 0 {
            let across = joining(&cluster.edges, build, probe).unwrap_or_default();
            assert!(
                across.iter().any(|e| !e.keys.is_empty()),
                "{build:#b} {probe:#b}"
            );
        }
    }
    let (written, ordered) = guard(&toy, tree.as_ref());
    assert!(written.is_finite() && ordered.is_finite());
    // A residual between da and dc is no key.
    let filtered = one_row_star(&toy, true);
    with_sets(&toy, filtered.as_ref(), |sets| {
        let edges = &sets.cluster.edges;
        assert!(
            edges
                .iter()
                .any(|e| e.residual.is_some() && e.left | e.right == 0b1010)
        );
        assert_eq!(cost(sets, 0b1011), f64::INFINITY);
    });
}

#[test]
fn a_whole_number_rounds_a_half_away_from_zero() {
    let found = [2.5, -2.5, 3.5, 0.499_999_999_999_999_94, 1e17 + 2.0].map(whole);
    assert_eq!(found, [3.0, -3.0, 4.0, 0.0, 1e17 + 2.0]);
    assert_eq!(
        (whole(f64::INFINITY), whole(f64::NEG_INFINITY)),
        (f64::INFINITY, f64::NEG_INFINITY)
    );
}

#[test]
fn a_set_costs_whole_bytes_of_whole_rows() {
    let toy = tables();
    let tree = star(&toy);
    with_sets(&toy, tree.as_ref(), |sets| {
        let wide = width(sets, &[rel(0, 0), rel(1, 0)]);
        // The width holds an eighth of a byte of validity a column, so it is not whole.
        assert_ne!(wide % 1.0, 0.0);
        assert_eq!(cost(sets, 0b111), whole(whole(rows(sets, 0b111)) * wide));
    });
}

#[test]
fn an_unconnected_set_is_infinite() {
    let toy = tables();
    let tree = star(&toy);
    // Sales and spread share no edge: only dates joins them.
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(cost(sets, 0b110), f64::INFINITY)
    });
}

/// Two builds of equal whole bytes are a tie, and a tie keeps the first side as the build.
#[test]
fn orientation_compares_whole_bytes_and_a_tie_keeps_the_first_side() {
    let toy = tables();
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("cust", &["ck"]),
        toy.scan("cust", &["ck"]),
        None,
    ));
    with_sets(&toy, tree.as_ref(), |sets| {
        assert_eq!(oriented(sets, "(0,1)", 1), tree_of("(0,1)"));
        assert_eq!(oriented(sets, "(1,0)", 1), tree_of("(1,0)"));
    });
}

/// `STAR` with its lower join flipped: sales builds, so it is relation 0 and the first load.
fn flipped(toy: &Toy) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("sales", &["sk"]),
        toy.scan("dates", &["dk"]),
        Some(vec![1, 0]),
    );
    let top = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        lower,
        toy.scan("spread", &["pk"]),
        Some(vec![0, 1]),
    );
    unload(top)
}

#[test]
fn loaders_are_numbered_in_the_order_the_plan_prints_them() {
    let toy = tables();
    let tree = flipped(&toy);
    let seed = Indexed::of(tree.as_ref());
    let loads: Vec<(String, usize)> = (0..seed.nodes.len())
        .filter_map(|at| seed.loaders[at].map(|ordinal| (table_at(&seed, at), ordinal)))
        .collect();
    assert_eq!(
        loads,
        [
            ("sales".to_string(), 0),
            ("dates".to_string(), 1),
            ("spread".to_string(), 2)
        ]
    );
    let found = clusters(tree.as_ref()).expect("the clusters");
    let ordinals: Vec<Option<usize>> = found.clusters[0]
        .relations
        .iter()
        .map(|r| r.ordinal)
        .collect();
    assert_eq!(ordinals, [Some(0), Some(1), Some(2)]);
}

fn table_at(seed: &Indexed<'_>, at: usize) -> String {
    match seed.node(at) {
        crate::plan::NodeRef::LoadParquet(load) => load.table.clone(),
        _ => String::new(),
    }
}

/// `STAR` with dates an empty relation: it holds no load, so DPhyp numbers it last.
fn star_without_dates(toy: &Toy) -> Box<dyn GpuNode> {
    let dates = empty(fields_of(toy.scan("dates", &["dk"]).as_ref()));
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        dates,
        toy.scan("sales", &["sk"]),
        None,
    );
    let top = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        lower,
        toy.scan("spread", &["pk"]),
        Some(vec![0, 1]),
    );
    unload(top)
}

#[test]
fn dphyp_numbers_relations_by_their_loaders_ordinals_those_with_none_last() {
    let toy = tables();
    let found = clusters(star(&toy).as_ref()).expect("the clusters");
    assert_eq!(numbering(&found.clusters[0]), [0, 1, 2]);
    let found = clusters(star_without_dates(&toy).as_ref()).expect("the clusters");
    let ordinals: Vec<Option<usize>> = found.clusters[0]
        .relations
        .iter()
        .map(|r| r.ordinal)
        .collect();
    assert_eq!(ordinals, [None, Some(0), Some(1)]);
    assert_eq!(numbering(&found.clusters[0]), [1, 2, 0]);
}

/// Dates is DPhyp's relation 2: sales-dates is (0, 2) and spread-dates (1, 2), each pair its
/// lower relation first, whichever side builds.
#[test]
fn edges_go_to_dphyp_in_their_relations_order() {
    let toy = tables();
    let found = clusters(star(&toy).as_ref()).expect("the clusters");
    let cluster = &found.clusters[0];
    assert_eq!(
        dphyp_edges(cluster, &numbering(cluster)),
        [(0b001, 0b010), (0b001, 0b100)]
    );
    let found = clusters(star_without_dates(&toy).as_ref()).expect("the clusters");
    let cluster = &found.clusters[0];
    assert_eq!(
        dphyp_edges(cluster, &numbering(cluster)),
        [(0b001, 0b100), (0b010, 0b100)]
    );
}
