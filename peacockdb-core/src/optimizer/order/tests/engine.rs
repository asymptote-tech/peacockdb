//! The engine's own cases: what DPhyp's errors and budget become, a non-inner cluster's one edge
//! per join, the asks of a set priced infinite, the batch counts and wiring at four lanes, the
//! guard, the planning budget, the facts held back on an error, and the facts read back.

use std::collections::HashMap;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Time32SecondArray};
use datafusion::common::JoinType;
use peacockdb_dphyp::Unsolved;

use super::super::disassembly::wired_side;
use super::super::optimize::{is_dearer, ordered};
use super::super::orient::orient;
use super::super::seed::{batch_count, hash_of};
use super::super::sets::SetEstimates;
use super::super::solve::{order, unsolved};
use super::{UNBOUNDED, emit, keyed, logged, null_equal, scan_on, star};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::tests::toy::{Toy, binary, col, fields_of, fields_schema, hash_join, ints};
use crate::optimizer::tests::toy::{filter, unload};
use crate::optimizer::{DecisionLog, Fact, PlanningBounds, PlanningCounts, Tree, clusters};
use crate::plan::as_node_ref;
use crate::plan::{BinaryOp, Expr, GpuHashJoin, GpuNode, JoinFilterColumn, JoinSide, NodeRef};
use crate::plan::{PlanError, UnaryOp};
use crate::planner::OptimizerKnobs;

/// A column of a type the estimate has no width for, in the cluster's output: the first set
/// DPhyp prices errs, and the error comes back once DPhyp returns, with no fact logged.
#[test]
fn a_pricing_error_is_held_through_dphyp_and_returned_once_it_returns() {
    let clock = Arc::new(Time32SecondArray::from_iter_values(0..10)) as ArrayRef;
    let toy = Toy::new(
        "pricing_error",
        vec![
            ("r", vec![("a", ints(0..10)), ("t", clock)], 10),
            keyed("s", &["b"], 20, 10),
        ],
        &[],
    );
    let join = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("r", &["a", "t"]),
        toy.scan("s", &["b"]),
        None,
    );
    let (found, log) = logged(&toy, unload(join).as_ref(), 1, UNBOUNDED);
    match found {
        Err(PlanError::Unsupported(what)) => assert!(what.contains("no width"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(log, "rules=order\n");
}

/// A hub joined to eleven tables on one key, a star of twelve relations, ordered: past DPhyp's
/// 10,000 pairs, with a `refused` fact after it.
fn budget_order_log() -> String {
    let leaves: [&'static str; 11] = [
        "l0", "l1", "l2", "l3", "l4", "l5", "l6", "l7", "l8", "l9", "la",
    ];
    let mut tables = vec![keyed("hub", &["k"], 10, 10)];
    tables.extend(leaves.iter().map(|leaf| keyed(leaf, &["k"], 20, 10)));
    let toy = Toy::new("budget_order", tables, &[]);
    let mut tree = toy.scan("hub", &["k"]);
    for leaf in leaves {
        tree = hash_join(
            JoinType::Inner,
            vec![(0, 0)],
            tree,
            toy.scan(leaf, &["k"]),
            Some(vec![0]),
        );
    }
    let mut log = DecisionLog::new(super::ORDER);
    let statistics = toy.statistics(None);
    ordered(unload(tree).as_ref(), 1, statistics, &mut log, UNBOUNDED).expect("the budget order");
    log.record(Fact::refused());
    log.text()
}

/// Past DPhyp's budget the budget order plans: the written order, the hub's chain joined leaf by
/// leaf, and its fact says `pairs=over`. It is oriented so that each leaf from l2 on builds: the
/// first join keeps the hub as its build, and the second keeps its sides on a tie. Nine joins flip,
/// so its verdict is `reordered`.
#[test]
fn at_the_dphyp_budget_the_budget_order_plans() {
    let text = budget_order_log();
    let cluster = text
        .lines()
        .find(|l| l.starts_with("cluster "))
        .expect("a cluster fact");
    let oriented = "(11,(10,(9,(8,(7,(6,(5,(4,(3,((0,1),2))))))))))";
    let wanted = format!("lacks=- verdict=reordered order={oriented} pairs=over");
    assert!(cluster.ends_with(&wanted), "{cluster}");
}

/// The `cluster`, `guard`, `budget` and `refused` facts read back through `DecisionLog::parse`:
/// a two-digit ordinal, `lacks=-` and `pairs=over` among the values, the kinds in `order_key`'s
/// order.
#[test]
fn the_order_s_facts_read_back() {
    let text = budget_order_log();
    let read = DecisionLog::parse(&text).expect("the facts read back");
    assert_eq!(read.text(), text);
    let cluster = (read.text().lines())
        .find(|l| l.starts_with("cluster "))
        .map(str::to_owned)
        .expect("a cluster fact");
    assert!(cluster.starts_with("cluster id=MJ1 relations=0,1,2,3,4,5,6,7,8,9,10,11 lacks=- "));
    assert!(cluster.ends_with(" pairs=over"), "{cluster}");
    let kinds: Vec<&str> = (text.lines().skip(1))
        .map(|l| l.split(' ').next().unwrap())
        .collect();
    assert_eq!(kinds, ["budget", "cluster", "guard", "refused"]);
}

/// Any refusal of DPhyp's but the budget is one the order cannot plan past.
#[test]
fn another_unsolved_is_invalid() {
    for other in [
        Unsolved::Disconnected,
        Unsolved::RelationCount(65),
        Unsolved::Edge(0),
    ] {
        match unsolved(3, other) {
            PlanError::Invalid(what) => assert!(what.contains("cluster MJ3"), "{what}"),
            refused => panic!("{refused:?}"),
        }
    }
}

/// `STAR` with its edge to spread taken out: DPhyp finds no tree that joins every relation, and
/// the order refuses the cluster.
#[test]
fn a_cluster_dphyp_cannot_connect_is_invalid() {
    let (toy, tree) = star("disconnected");
    let planned = toy.estimate(tree.as_ref());
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    found.pin(&planned);
    let spread = 1 << 2;
    (found.clusters[0].edges).retain(|edge| (edge.left | edge.right) & spread == 0);
    let mut counts = PlanningCounts::new(&toy.footers, None);
    match order(&mut found, tree.as_ref(), &planned, 1, &mut counts) {
        Err(PlanError::Invalid(what)) => {
            assert!(what.ends_with("cluster MJ1: Disconnected"), "{what}")
        }
        other => panic!("{other:?}"),
    }
}

/// A cluster holding a non-inner join has one edge per join, its whole predicate, so each join
/// DPhyp makes has one edge across it. With the inner join's edge given twice, orientation refuses
/// the join that two edges cross.
#[test]
fn an_inner_join_two_edges_cross_in_a_non_inner_cluster_is_invalid() {
    let toy = Toy::new(
        "two_edges",
        vec![
            keyed("a", &["x"], 10, 10),
            keyed("b", &["x", "j"], 20, 10),
            keyed("c", &["j"], 30, 10),
        ],
        &[],
    );
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("a", &["x"]),
        toy.scan("b", &["x", "j"]),
        None,
    );
    let top = hash_join(
        JoinType::Left,
        vec![(2, 0)],
        lower,
        toy.scan("c", &["j"]),
        None,
    );
    let tree = unload(top);
    let planned = toy.estimate(tree.as_ref());
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    found.pin(&planned);
    let mut cluster = found.clusters.remove(0);
    let inner = (cluster.edges.iter())
        .find(|edge| edge.kind == JoinType::Inner)
        .cloned()
        .expect("the inner join's edge");
    cluster.edges.push(inner);
    let seed = Indexed::of(tree.as_ref());
    let sets = SetEstimates::new(&cluster, &seed, &planned);
    match orient(&cluster.written, &sets, 1, &HashMap::new()) {
        Err(PlanError::Invalid(what)) => assert!(what.contains("2 edges cross"), "{what}"),
        other => panic!("{other:?}"),
    }
}

/// A dimension keyed to a fact on two of its columns, a third table keyed to a fourth, and a
/// residual alone between the fact and the third: their set with the dimension is priced
/// infinite, and its estimate still asks rule 3 the fact's key set.
#[test]
fn a_set_priced_infinite_still_records_its_asks() {
    let toy = Toy::new(
        "infinite_asks",
        vec![
            keyed("dim", &["a", "c"], 10, 10),
            keyed("fact", &["ka", "kc"], 100, 10),
            keyed("x", &["k"], 10, 10),
            keyed("other", &["o"], 10, 10),
        ],
        &[],
    );
    let left = hash_join(
        JoinType::Inner,
        vec![(0, 0), (1, 1)],
        toy.scan("dim", &["a", "c"]),
        toy.scan("fact", &["ka", "kc"]),
        None,
    );
    let right = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("x", &["k"]),
        toy.scan("other", &["o"]),
        None,
    );
    let filter = binary(col(0, "kc"), BinaryOp::Lt, col(1, "k"));
    let columns = vec![
        JoinFilterColumn {
            side: JoinSide::Build,
            index: 3,
        },
        JoinFilterColumn {
            side: JoinSide::Probe,
            index: 0,
        },
    ];
    let fields = [fields_of(left.as_ref()), fields_of(right.as_ref())].concat();
    let top = GpuHashJoin::new(
        left,
        right,
        JoinType::Inner,
        vec![(0, 1)],
        Some(filter),
        columns,
        false,
        None,
        fields_schema(fields),
    );
    let tree = unload(Box::new(top));
    let planned = toy.estimate(tree.as_ref());
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    found.pin(&planned);
    let seed = Indexed::of(tree.as_ref());
    let sets = SetEstimates::new(&found.clusters[0], &seed, &planned);
    planned.record_asks();
    assert_eq!(sets.cost(0b0111).expect("a cost"), f64::INFINITY);
    let asks = planned.asks();
    assert!(asks.iter().any(|ask| ask.table == "fact"), "{asks:?}");
}

/// dates (10 rows) joined to sales (100), then to spread (50, two columns), all on the date key,
/// oriented at four lanes as written. Spread is a filter that keeps every row over an emit, a
/// relation root that keeps the emit's hash, 813 bytes in 4 batches:
/// - hashed on its key it keeps its 4 batches. The join output, hashed on the key the join to
///   spread reads, still counts as shuffled, fed 16 batches, and builds: 1,625 · (1 + 4) against
///   813 · (1 + 16). Taken as kept, the output's 4 batches would make spread build;
/// - hashed on its other column it is cut to 16 batches, and spread builds.
///
/// On one lane spread builds.
#[test]
fn at_four_lanes_a_relation_on_its_keys_keeps_its_batches_and_a_join_output_does_not() {
    let hashed = emit(scan_on("t", &["k"], 1), &[0]);
    assert_eq!(batch_count(hashed.as_ref()), 4);
    assert_eq!(hash_of(hashed.as_ref()), Some(vec![0]));
    let join = |a: Tree, b: Tree| Tree::Join(Box::new(a), Box::new(b));
    let written = join(
        join(Tree::Relation(0), Tree::Relation(1)),
        Tree::Relation(2),
    );
    let spread_builds = join(
        Tree::Relation(2),
        join(Tree::Relation(0), Tree::Relation(1)),
    );
    let oriented = |spread_hash: Option<u32>, lanes: usize| {
        let toy = Toy::new(
            "fed_at_four_lanes",
            vec![
                keyed("dates", &["dk"], 10, 10),
                keyed("sales", &["sk"], 100, 10),
                keyed("spread", &["pk", "px"], 50, 10),
            ],
            &[],
        );
        let lower = hash_join(
            JoinType::Inner,
            vec![(0, 0)],
            toy.scan("dates", &["dk"]),
            toy.scan("sales", &["sk"]),
            None,
        );
        let spread = toy.scan("spread", &["pk", "px"]);
        let spread = match spread_hash {
            Some(column) => {
                let present = Expr::Unary {
                    op: UnaryOp::IsNotNull,
                    arg: Box::new(col(1, "px")),
                };
                filter(emit(spread, &[column]), present, None)
            }
            None => spread,
        };
        let top = hash_join(
            JoinType::Inner,
            vec![(0, 0)],
            lower,
            spread,
            Some(vec![0, 1]),
        );
        let tree = unload(top);
        let planned = toy.estimate(tree.as_ref());
        let found = clusters(tree.as_ref()).expect("the clusters");
        let seed = Indexed::of(tree.as_ref());
        let sets = SetEstimates::new(&found.clusters[0], &seed, &planned);
        orient(&written, &sets, lanes, &HashMap::new()).expect("the orientation")
    };
    assert_eq!(oriented(Some(0), 4), written);
    assert_eq!(oriented(Some(1), 4), spread_builds);
    assert_eq!(oriented(None, 1), spread_builds);
}

/// A join on one lane over a four-lane side merges it, with no shuffle.
#[test]
fn a_join_on_one_lane_merges_a_four_lane_side() {
    let side = wired_side(scan_on("t", &["k"], 4), &[0], 1);
    assert!(matches!(
        as_node_ref(side.as_ref()),
        NodeRef::MergePartitions(_)
    ));
    assert!(!holds_emit(side.as_ref()));
}

/// At four lanes a side hashed on `(k2, k1)` is shuffled again under a join on `(k1, k2)`: the
/// same set in another key order puts rows on other lanes.
#[test]
fn a_side_hashed_on_its_keys_in_another_order_is_shuffled() {
    let side = emit(scan_on("t", &["k1", "k2"], 1), &[1, 0]);
    let wired = wired_side(side, &[0, 1], 4);
    assert_eq!(hash_of(wired.as_ref()), Some(vec![0, 1]));
    let same = emit(scan_on("t", &["k1", "k2"], 1), &[0, 1]);
    let kept = wired_side(same, &[0, 1], 4);
    assert!(matches!(
        as_node_ref(kept.as_ref().children()[0]),
        NodeRef::LoadParquet(_)
    ));
}

fn holds_emit(node: &dyn GpuNode) -> bool {
    matches!(as_node_ref(node), NodeRef::EmitPartitions(_))
        || node.children().into_iter().any(holds_emit)
}

/// The guard prices the ordered plan dearer only where it is strictly dearer.
#[test]
fn the_guard_prices_dearer_only_where_strictly_dearer() {
    assert!(is_dearer(3, 4));
    assert!(!is_dearer(4, 4));
    assert!(!is_dearer(4, 3));
}

/// A query with no join has no cluster, and its guard prices both plans equal.
#[test]
fn a_query_with_no_cluster_logs_a_guard_of_two_equal_figures() {
    let toy = Toy::new("no_cluster", vec![keyed("r", &["a"], 10, 10)], &[]);
    let (found, log) = logged(&toy, unload(toy.scan("r", &["a"])).as_ref(), 1, UNBOUNDED);
    assert!(found.expect("no error").is_none());
    assert!(
        log.contains("\nguard verdict=ordered written=0 ordered=0\n"),
        "{log}"
    );
}

/// A bound of no footer read is passed by the first estimator, and the order falls back with no
/// fact.
#[test]
fn a_footer_count_over_its_bound_falls_back() {
    let (toy, tree) = star("footer_bound");
    let bounds = PlanningBounds {
        footers: 0,
        ..UNBOUNDED
    };
    let (found, log) = logged(&toy, tree.as_ref(), 1, bounds);
    match found {
        Err(PlanError::Unsupported(what)) => assert!(what.contains("footer reads"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(log, "rules=order\n");
}

/// A join of 20 rows built over 10 is reordered. Its order makes the written plan's estimator, one
/// `equi_join` call and the guard's estimator of the ordered plan, so a bound of two refuses it
/// after the rebuild, with no fact, and a bound of three plans it.
#[test]
fn an_estimator_count_over_its_bound_falls_back_counting_the_guard_s() {
    let toy = Toy::new(
        "estimate_bound",
        vec![keyed("r", &["a"], 10, 10), keyed("s", &["b"], 20, 10)],
        &[],
    );
    let join = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("s", &["b"]),
        toy.scan("r", &["a"]),
        None,
    );
    let tree = unload(join);
    let bound = |estimates| PlanningBounds {
        estimates,
        ..UNBOUNDED
    };
    let (found, log) = logged(&toy, tree.as_ref(), 1, bound(2));
    match found {
        Err(PlanError::Unsupported(what)) => assert!(what.contains("estimator calls"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(log, "rules=order\n");
    let (found, log) = logged(&toy, tree.as_ref(), 1, bound(3));
    assert!(found.expect("no error").is_some(), "{log}");
    assert!(log.contains("verdict=reordered"), "{log}");
}

/// `a` joined NULL-equal to `b`, then to `c` on keys of both, `a` the largest: DPhyp joins `b`
/// and `c` first, and the join of `a` to them takes keys of both rules, which the rebuild refuses
/// with no fact logged.
#[test]
fn an_error_in_the_rebuild_leaves_no_order_fact() {
    let toy = Toy::new(
        "rebuild_error",
        vec![
            keyed("a", &["k"], 1000, 10),
            keyed("b", &["k"], 10, 10),
            keyed("c", &["k", "m"], 10, 10),
        ],
        &[],
    );
    let lower = null_equal(vec![(0, 0)], toy.scan("b", &["k"]), toy.scan("a", &["k"]));
    let top = hash_join(
        JoinType::Inner,
        vec![(0, 0), (1, 1)],
        lower,
        toy.scan("c", &["k", "m"]),
        None,
    );
    let (found, log) = logged(&toy, unload(top).as_ref(), 1, UNBOUNDED);
    match found {
        Err(PlanError::Invalid(what)) => assert!(what.contains("NULL equals NULL"), "{what}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(log, "rules=order\n");
}

/// A table and columns named with a space, an `=` and a newline: the `asked` fact cleans them, and
/// the log reads back to the set.
#[test]
fn an_asked_fact_with_a_space_an_equals_and_a_newline_reads_back() {
    let knobs = OptimizerKnobs {
        order: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(knobs);
    log.record(Fact::asked(1, "my table", &["a b", "c=d", "e\nf"]));
    let read = DecisionLog::parse(&log.text()).expect("the fact reads back");
    let set = (
        "my_table".to_string(),
        vec!["a_b".to_string(), "c_d".to_string(), "e_f".to_string()],
    );
    assert_eq!(read.asked(), Ok(vec![set]));
}
