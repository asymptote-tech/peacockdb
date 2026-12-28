//! The hash a node above a cluster reads (`test_multijoin.py`), and rule R's step 3 over the sets
//! the order asked (`test_rule_r.py`): an unknown set walls its cluster and is asked, counted sets
//! leave it ordered with nothing asked, and a key within the slack leaves it ordered and asked.

use datafusion::common::JoinType;

use super::{Join, coalesce, computing, emit, found, inner, merge, scan_on};
use crate::optimizer::tests::toy::{Table, Toy, arithmetic, col, hash_join, int, ints, unload};
use crate::optimizer::{Cluster, Lack, PlanningCounts, clusters};
use crate::plan::{BinaryOp, GpuNode};

/// t1 joined to a computing project over t2 ⋈ t3 at four lanes, the join hashed on `b`: the
/// project keeps `b` first where `b_first`, else puts its computed column first. A merge above
/// reads no hash of the outer join.
fn nested(b_first: bool) -> Box<dyn GpuNode> {
    let lower = inner(
        (0, 0),
        coalesce(emit(scan_on("t2", &["b"], 1, false), &[0])),
        emit(scan_on("t3", &["c"], 1, false), &[0]),
    );
    let computed = (arithmetic(col(1, "c"), BinaryOp::Plus, int(1)), "c");
    let exprs = match b_first {
        true => vec![(col(0, "b"), "b"), computed],
        false => vec![computed, (col(0, "b"), "b")],
    };
    let build = coalesce(emit(scan_on("t1", &["a"], 1, false), &[0]));
    merge(inner((0, 0), build, computing(lower, exprs)))
}

#[test]
fn a_cluster_inside_a_relation_reads_its_hash_where_the_enclosing_join_may_key_on_it() {
    let read = |tree: Box<dyn GpuNode>| -> Vec<bool> {
        found(tree.as_ref())
            .iter()
            .map(|c| c.hash_read_above)
            .collect()
    };
    assert_eq!(read(nested(true)), [false, true]);
    assert_eq!(read(nested(false)), [false, false]);
}

/// A probe plan is a build side: the join its build feeds reads the hash its root declares.
#[test]
fn the_hash_a_plan_s_root_declares_is_read_by_what_consumes_the_plan() {
    let joined = |lanes| {
        let sides = match lanes {
            1 => (
                scan_on("t2", &["b"], 1, false),
                scan_on("t3", &["c"], 1, false),
            ),
            _ => (
                coalesce(emit(scan_on("t2", &["b"], 1, false), &[0])),
                emit(scan_on("t3", &["c"], 1, false), &[0]),
            ),
        };
        coalesce(Join::on(JoinType::Inner, &[(0, 0)]).over(sides.0, sides.1))
    };
    let read = |tree: Box<dyn GpuNode>| -> Vec<bool> {
        found(tree.as_ref())
            .iter()
            .map(|c| c.hash_read_above)
            .collect()
    };
    assert_eq!(read(joined(4)), [true]);
    assert_eq!(read(joined(1)), [false]);
}

const N: i64 = 1000;

fn table(name: &'static str, columns: Vec<(&'static str, Vec<i64>)>) -> Table {
    (
        name,
        columns.into_iter().map(|(c, v)| (c, ints(v))).collect(),
        N as usize,
    )
}

/// `TABLES`: fact and dim over c and d, 97 × 89 combinations of 1,000 rows, more than the rows,
/// so the set is unknown; small keyed 0..9. The composites `composites` names are counted.
fn rule_r_tables(name: &str, composites: &[&str]) -> Toy {
    let modulo = |m: i64| (0..N).map(|i| i % m).collect::<Vec<_>>();
    Toy::new(
        name,
        vec![
            table(
                "fact",
                vec![("c", modulo(97)), ("d", modulo(89)), ("k", modulo(10))],
            ),
            table("dim", vec![("c", modulo(97)), ("d", modulo(89))]),
            ("small", vec![("k", ints(0..10)), ("v", ints(0..10))], 10),
        ],
        composites,
    )
}

/// dim ⋈ (small ⋈ fact), the outer join on c and d.
fn rule_r_plan(toy: &Toy) -> Box<dyn GpuNode> {
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 2)],
        toy.scan("small", &["k", "v"]),
        toy.scan("fact", &["c", "d", "k"]),
        Some(vec![2, 3, 4]),
    );
    let outer = hash_join(
        JoinType::Inner,
        vec![(0, 0), (1, 1)],
        toy.scan("dim", &["c", "d"]),
        lower,
        Some(vec![4]),
    );
    unload(outer)
}

/// `tree`'s clusters, pinned and ordered at one lane on `toy`.
fn ordered(toy: &Toy, tree: &dyn GpuNode) -> Vec<Cluster> {
    let planned = toy.estimate(tree);
    let mut found = clusters(tree).expect("the clusters");
    found.pin(&planned);
    let mut counts = PlanningCounts::new(&toy.footers, None);
    found
        .order(tree, &planned, 1, &mut counts)
        .expect("the order");
    found.clusters
}

fn set(table: &str, columns: &[&str]) -> Lack {
    Lack::Set {
        table: table.to_string(),
        columns: columns.iter().map(|c| c.to_string()).collect(),
    }
}

#[test]
fn an_unknown_set_walls_its_cluster_and_is_asked() {
    let toy = rule_r_tables("step3_unknown", &[]);
    let tree = rule_r_plan(&toy);
    let found = ordered(&toy, tree.as_ref());
    let outer = &found[0];
    let (dim, fact) = (set("dim", &["c", "d"]), set("fact", &["c", "d"]));
    let lack = outer.lack.clone().expect("a lack");
    assert!(lack == dim || lack == fact, "{lack:?}");
    let mut asked = outer.asked.clone();
    asked.sort_by_key(|lack| format!("{lack:?}"));
    assert_eq!(asked, [dim, fact]);
    assert_eq!(
        outer.chosen.as_ref().expect("a chosen tree").tree,
        outer.written
    );
}

#[test]
fn counted_sets_leave_the_cluster_ordered_with_nothing_asked() {
    let toy = rule_r_tables("step3_counted", &["dim(c, d)", "fact(c, d)"]);
    let tree = rule_r_plan(&toy);
    let found = ordered(&toy, tree.as_ref());
    let lacks: Vec<Option<Lack>> = found.iter().map(|c| c.lack.clone()).collect();
    assert_eq!(lacks, [None]);
    assert!(found[0].asked.is_empty());
}

/// dim ⋈ fact on g and c, g holding `distinct` values of 1,000 rows: at 990 a key within the
/// slack, so the set is the rows, ordered and asked; at 970 no key, so the 970 × 97 product is
/// unknown and walls the cluster.
fn slack_plan(name: &str, distinct: i64) -> (Toy, Box<dyn GpuNode>) {
    let g: Vec<i64> = (0..N).map(|i| if i < distinct { i } else { 0 }).collect();
    let c: Vec<i64> = (0..N).map(|i| i % 97).collect();
    let toy = Toy::new(
        name,
        vec![
            table("dim", vec![("g", g.clone()), ("c", c.clone())]),
            table("fact", vec![("g", g), ("c", c)]),
            ("small", vec![("k", ints(0..10))], 10),
        ],
        &[],
    );
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("small", &["k"]),
        toy.scan("fact", &["g", "c"]),
        Some(vec![1, 2]),
    );
    let outer = hash_join(
        JoinType::Inner,
        vec![(0, 0), (1, 1)],
        toy.scan("dim", &["g", "c"]),
        lower,
        Some(vec![0]),
    );
    (toy, unload(outer))
}

#[test]
fn a_key_within_the_slack_leaves_its_cluster_ordered_and_is_asked() {
    let (toy, tree) = slack_plan("slack_within", 990);
    let found = ordered(&toy, tree.as_ref());
    assert_eq!(found[0].lack, None);
    assert!(!found[0].asked.is_empty());
    let (toy, tree) = slack_plan("slack_past", 970);
    let found = ordered(&toy, tree.as_ref());
    assert!(
        matches!(found[0].lack, Some(Lack::Set { .. })),
        "{:?}",
        found[0].lack
    );
}
