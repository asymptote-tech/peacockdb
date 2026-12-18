//! Which nodes make a cluster and which root a relation, and every key, residual and output
//! column lifted to the relation column it is (`test_multijoin.py`).

use datafusion::common::JoinType;

use super::{Join, coalesce, computing, counted, cross, distinct, edge, emit, found, inner, int64};
use super::{kept, kinds, merge, not_null, only, picking, rc, scan, scan_on, tables};
use crate::optimizer::Cluster;
use crate::optimizer::cluster::indexed::Indexed;
use crate::optimizer::tests::toy::{binary, col, int, loop_join};
use crate::plan::{AggregateBody, BinaryOp, Expr, GpuAggregate, GpuNode, JoinFilterColumn};
use crate::plan::{JoinSide, NodeRef, UnaryOp};

/// t1(a) ⋈ t2(b) on a = b, under `middle`, then ⋈ t3(c) on b = c, projected to (a, c).
fn chain_with(middle: impl FnOnce(Box<dyn GpuNode>) -> Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    let lower = inner((0, 0), coalesce(scan("t1", &["a"])), scan("t2", &["b"]));
    (Join::on(JoinType::Inner, &[(1, 0)]).projected(&[0, 2]))
        .over(middle(lower), scan("t3", &["c"]))
}

fn chain() -> Box<dyn GpuNode> {
    chain_with(coalesce)
}

#[test]
fn a_chain_lifts_every_key_and_output_to_its_relation() {
    let tree = chain();
    let cluster = only(tree.as_ref());
    assert_eq!(tables(&cluster, tree.as_ref()), ["t1", "t2", "t3"]);
    assert_eq!(
        cluster.edges,
        [
            edge(0b001, 0b010, &[(rc(0, 0), rc(1, 0))]),
            edge(0b010, 0b100, &[(rc(1, 0), rc(2, 0))]),
        ]
    );
    assert_eq!(cluster.output, [rc(0, 0), rc(2, 0)]);
}

/// tpch q5's shape: supplier joins lineitem on the supplier and customer on the nation.
fn q5_shape(keys: &[(u32, u32)]) -> Box<dyn GpuNode> {
    let lower = (Join::on(JoinType::Inner, &[(0, 0)]).projected(&[1, 3]))
        .over(scan("cust", &["ck", "cn"]), scan("line", &["lk", "ls"]));
    Join::on(JoinType::Inner, keys).over(scan("sup", &["s", "sn"]), lower)
}

#[test]
fn keys_between_one_pair_of_relations_are_one_edge_and_others_their_own() {
    let edges = only(q5_shape(&[(0, 1), (1, 0)]).as_ref()).edges;
    assert_eq!(
        edges[1..],
        [
            edge(0b001, 0b100, &[(rc(0, 0), rc(2, 1))]),
            edge(0b001, 0b010, &[(rc(0, 1), rc(1, 1))]),
        ]
    );
    let edges = only(q5_shape(&[(0, 1), (1, 1)]).as_ref()).edges;
    assert_eq!(edges.len(), 2);
    assert_eq!(edges[1].keys, [(rc(0, 0), rc(2, 1)), (rc(0, 1), rc(2, 1))]);
}

fn greater(left: &str, right: &str) -> Expr {
    binary(col(0, left), BinaryOp::Gt, col(1, right))
}

#[test]
fn a_residual_is_an_edge_over_the_relations_it_reads() {
    let lower = inner((0, 0), coalesce(scan("t1", &["a"])), scan("t2", &["b"]));
    let tree = (Join::on(JoinType::Inner, &[(1, 0)]).projected(&[0, 2]))
        .residual(
            greater("a", "c"),
            &[(JoinSide::Build, 0), (JoinSide::Probe, 0)],
        )
        .over(coalesce(lower), scan("t3", &["c"]));
    let cluster = only(tree.as_ref());
    let residual = cluster.edges.last().expect("an edge");
    assert_eq!((residual.left, residual.right), (0b001, 0b100));
    assert!(residual.keys.is_empty());
    let read = residual.residual.as_ref().expect("a residual");
    assert_eq!(read.filter, greater("a", "c"));
    assert_eq!(
        read.columns,
        [(rc(0, 0), JoinSide::Build), (rc(2, 0), JoinSide::Probe)]
    );
}

/// The cluster at the root, as the prototype's `assemble` gives it.
fn outer(tree: &dyn GpuNode) -> Cluster {
    found(tree).remove(0)
}

#[test]
fn a_filter_a_mark_join_and_a_computing_project_each_root_a_relation() {
    let is_null = |input| kept(input, Expr::unary(UnaryOp::IsNull, col(0, "a")));
    let filtered = chain_with(is_null);
    let cluster = outer(filtered.as_ref());
    assert_eq!(
        kinds(&cluster, filtered.as_ref()),
        ["GpuFilter", "GpuLoadParquet"]
    );
    // A mark join's mark column is no relation's.
    let marked = (Join::on(JoinType::Inner, &[(1, 0)]).projected(&[0, 2])).over(
        coalesce(
            Join::on(JoinType::LeftMark, &[(0, 0)])
                .over(coalesce(scan("t1", &["a"])), scan("t2", &["b"])),
        ),
        scan("t3", &["c"]),
    );
    let cluster = only(marked.as_ref());
    assert_eq!(
        kinds(&cluster, marked.as_ref()),
        ["GpuHashJoin", "GpuLoadParquet"]
    );
    let nodes = Indexed::of(marked.as_ref()).nodes;
    let NodeRef::Join(mark) = crate::plan::as_node_ref(nodes[cluster.relations[0].root]) else {
        panic!("a join");
    };
    assert_eq!(mark.join_type, JoinType::LeftMark);
    let plus_one = |input| {
        let b = binary(col(1, "b"), BinaryOp::Plus, int(1));
        computing(input, vec![(col(0, "a"), "a"), (b, "b")])
    };
    let computed = chain_with(plus_one);
    let cluster = outer(computed.as_ref());
    assert_eq!(
        kinds(&cluster, computed.as_ref()),
        ["GpuProject", "GpuLoadParquet"]
    );
}

#[test]
fn a_non_inner_join_with_a_residual_joins_the_cluster_its_residual_on_its_edge() {
    let less = binary(col(0, "a"), BinaryOp::Lt, col(1, "b"));
    let semi = Join::on(JoinType::LeftSemi, &[(0, 0)])
        .residual(less.clone(), &[(JoinSide::Build, 0), (JoinSide::Probe, 0)])
        .over(coalesce(scan("t1", &["a"])), scan("t2", &["b"]));
    let tree = inner((0, 0), coalesce(semi), scan("t3", &["c"]));
    let cluster = only(tree.as_ref());
    assert_eq!(tables(&cluster, tree.as_ref()), ["t1", "t2", "t3"]);
    let with: Vec<_> = (cluster.edges.iter())
        .filter(|edge| edge.residual.is_some())
        .collect();
    assert_eq!(with.len(), 1);
    assert_eq!((with[0].left, with[0].right), (0b001, 0b010));
    assert_eq!(with[0].residual.as_ref().map(|r| &r.filter), Some(&less));
}

/// The chain at four lanes as the planner lays it out: every side shuffled on its key, and b,
/// which can hold a NULL, through the null-key filter below each shuffle on it. `upper` is the
/// top join.
fn shuffled_chain(upper: Join) -> Box<dyn GpuNode> {
    let lower = inner(
        (0, 0),
        coalesce(emit(scan("t1", &["a"]), &[0])),
        emit(not_null(scan_on("t2", &["b"], 1, true), 0), &[0]),
    );
    upper.over(
        coalesce(emit(not_null(merge(lower), 1), &[1])),
        emit(scan("t3", &["c"]), &[0]),
    )
}

fn upper(join_type: JoinType) -> Join {
    Join::on(join_type, &[(1, 0)]).projected(&[0, 2])
}

#[test]
fn a_null_key_filter_under_a_shuffle_is_wiring_the_cluster_reads_through() {
    let tree = shuffled_chain(upper(JoinType::Inner));
    let cluster = only(tree.as_ref());
    assert_eq!(tables(&cluster, tree.as_ref()), ["t1", "t2", "t3"]);
    assert_eq!(
        cluster.nullable_keys.into_iter().collect::<Vec<_>>(),
        [rc(1, 0)]
    );
}

#[test]
fn a_filter_below_a_shuffle_on_a_column_it_does_not_hash_roots_a_relation() {
    let tree = inner(
        (0, 0),
        coalesce(emit(scan("t1", &["a"]), &[0])),
        emit(not_null(scan_on("t2", &["k", "w"], 1, true), 1), &[0]),
    );
    let cluster = only(tree.as_ref());
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuLoadParquet", "GpuFilter"]
    );
}

#[test]
fn a_key_filter_on_a_side_whose_unmatched_rows_are_emitted_roots_a_relation() {
    let tree = shuffled_chain(upper(JoinType::Left));
    let [outer, nested] = <[_; 2]>::try_from(found(tree.as_ref())).expect("two clusters");
    assert_eq!(
        kinds(&outer, tree.as_ref()),
        ["GpuFilter", "GpuLoadParquet"]
    );
    assert_eq!(tables(&nested, tree.as_ref()), ["t1", "t2"]);
}

#[test]
fn a_key_filter_under_a_join_that_equates_nulls_roots_a_relation() {
    let tree = shuffled_chain(upper(JoinType::Inner).null_equal());
    let [outer, nested] = <[_; 2]>::try_from(found(tree.as_ref())).expect("two clusters");
    assert_eq!(
        kinds(&outer, tree.as_ref()),
        ["GpuFilter", "GpuLoadParquet"]
    );
    assert!(outer.nullable_keys.is_empty());
    assert_eq!(tables(&nested, tree.as_ref()), ["t1", "t2"]);
}

#[test]
fn a_null_key_filter_on_a_column_the_join_does_not_key_roots_a_relation() {
    // The join keys its build on a; the filter tests b, which a shuffle further down hashes, so a
    // row it drops for a NULL b is one the join could emit.
    let below = emit(not_null(scan_on("t1", &["a", "b"], 1, true), 1), &[1]);
    let tree = inner(
        (0, 0),
        coalesce(emit(merge(below), &[0])),
        emit(scan("t3", &["c"]), &[0]),
    );
    let cluster = only(tree.as_ref());
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuFilter", "GpuLoadParquet"]
    );
}

#[test]
fn a_cluster_inside_a_relation_is_found_on_its_own() {
    let tree = chain_with(|lower| distinct(lower, &[0, 1]));
    let [outer, nested] = <[_; 2]>::try_from(found(tree.as_ref())).expect("two clusters");
    assert_eq!(
        kinds(&outer, tree.as_ref()),
        ["GpuAggregateBatches", "GpuLoadParquet"]
    );
    assert_eq!(tables(&nested, tree.as_ref()), ["t1", "t2"]);
}

/// The chain with t1 an aggregate over t1 ⋈ t4: two clusters, the outer one of two joins.
fn two() -> Box<dyn GpuNode> {
    let t1 = (Join::on(JoinType::Inner, &[(0, 0)]).projected(&[0]))
        .over(scan("t1", &["a"]), scan("t4", &["d"]));
    let lower = inner((0, 0), distinct(t1, &[0]), scan("t2", &["b"]));
    (Join::on(JoinType::Inner, &[(1, 0)]).projected(&[0, 2]))
        .over(coalesce(lower), scan("t3", &["c"]))
}

/// Each join's preorder index.
fn joins(tree: &dyn GpuNode) -> Vec<usize> {
    let nodes = Indexed::of(tree).nodes;
    (0..nodes.len())
        .filter(|at| nodes[*at].name().ends_with("Join"))
        .collect()
}

#[test]
fn each_cluster_is_named_in_plan_order_outermost_first_on_every_join_it_holds() {
    let tree = two();
    let all = joins(tree.as_ref());
    let found = found(tree.as_ref());
    let ids: Vec<(usize, Vec<usize>)> = (found.iter())
        .map(|cluster| (cluster.id, cluster.joins.clone()))
        .collect();
    assert_eq!(ids, [(1, vec![all[0], all[1]]), (2, vec![all[2]])]);
}

#[test]
fn a_cross_join_a_nested_loop_join_and_a_mark_join_carry_no_id_and_a_filtered_semi_join_one() {
    let less = binary(col(0, "a"), BinaryOp::Lt, col(1, "b"));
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
    let looped = loop_join(less, columns, scan("t1", &["a"]), scan("t2", &["b"]));
    let mark = (Join::on(JoinType::LeftMark, &[(0, 0)]).projected(&[0]))
        .over(scan("t4", &["d"]), scan("t5", &["e"]));
    let semi = Join::on(JoinType::LeftSemi, &[(0, 0)])
        .residual(
            binary(col(0, "c"), BinaryOp::Lt, col(1, "d")),
            &[(JoinSide::Build, 0), (JoinSide::Probe, 0)],
        )
        .over(scan("t3", &["c"]), mark);
    let tree = cross(looped, semi, None);
    let all = joins(tree.as_ref());
    let names: Vec<&str> = {
        let nodes = Indexed::of(tree.as_ref()).nodes;
        all.iter().map(|at| nodes[*at].name()).collect()
    };
    assert_eq!(
        names,
        [
            "GpuCrossJoin",
            "GpuNestedLoopJoin",
            "GpuHashJoin",
            "GpuHashJoin"
        ]
    );
    let cluster = only(tree.as_ref());
    assert_eq!((cluster.id, cluster.joins), (1, vec![all[2]]));
}

/// tpcds q23's `max_store_sales`: one row, a final aggregate over one batch, its column renamed.
fn max_store_sales() -> Box<dyn GpuNode> {
    let body = AggregateBody {
        group_by: Vec::new(),
        grouping_sets: Vec::new(),
        null_exprs: Vec::new(),
        aggs: Vec::new(),
        finalize: Some(Vec::new()),
    };
    let schema = int64(&["n"]);
    let aggregate: Box<dyn GpuNode> = Box::new(GpuAggregate::new(
        coalesce(scan("ms", &["a"])),
        body,
        schema.clone(),
        schema,
    ));
    computing(aggregate, vec![(col(0, "n"), "m")])
}

/// tpcds q23's `best_ss_customer` at tp1: the one-row `max_store_sales` crossed onto
/// customer ⋈ store_sales.
fn q23(projection: Option<Vec<u32>>) -> Box<dyn GpuNode> {
    let joined = inner(
        (0, 0),
        coalesce(scan("cust", &["c"])),
        scan("ss", &["sc", "q"]),
    );
    cross(max_store_sales(), picking(joined, &[2, 0]), projection)
}

#[test]
fn a_one_row_cross_join_joins_the_cluster_below_it() {
    let tree = q23(None);
    let cluster = only(tree.as_ref());
    assert_eq!((cluster.root, cluster.relations[0].root), (0, 1));
    assert_eq!(tables(&cluster, tree.as_ref())[1..], ["cust", "ss"]);
    assert_eq!(cluster.one_row_relations, 0b001);
    assert_eq!(
        cluster.edges,
        [
            edge(0b010, 0b100, &[(rc(1, 0), rc(2, 0))]),
            edge(0b001, 0b010, &[]),
            edge(0b001, 0b100, &[]),
        ]
    );
    assert_eq!(cluster.output, [rc(0, 0), rc(2, 1), rc(1, 0)]);
}

#[test]
fn a_one_row_cross_join_below_a_hash_join_is_in_its_cluster() {
    let tree = inner(
        (0, 1),
        scan("t1", &["a"]),
        cross(counted("t"), scan("t2", &["b"]), None),
    );
    let cluster = only(tree.as_ref());
    assert_eq!(cluster.relations.len(), 3);
    assert_eq!(kinds(&cluster, tree.as_ref())[1], "GpuAggregateBatches");
    assert_eq!(cluster.one_row_relations, 0b010);
    assert_eq!(
        cluster.edges,
        [
            edge(0b001, 0b100, &[(rc(0, 0), rc(2, 0))]),
            edge(0b010, 0b001, &[]),
            edge(0b010, 0b100, &[]),
        ]
    );
}

#[test]
fn a_cross_join_s_projection_is_lifted_through() {
    let tree = q23(Some(vec![2, 0]));
    assert_eq!(only(tree.as_ref()).output, [rc(1, 0), rc(0, 0)]);
}

/// A key join of ta and tb.
fn ab() -> Box<dyn GpuNode> {
    inner((0, 0), scan("ta", &["a"]), scan("tb", &["b"]))
}

#[test]
fn two_one_row_relations_crossed_in_one_after_the_other_share_one_edge() {
    let tree = cross(counted("t1"), cross(counted("t2"), ab(), None), None);
    let cluster = only(tree.as_ref());
    assert_eq!(
        (cluster.relations.len(), cluster.one_row_relations),
        (4, 0b0011)
    );
    assert_eq!(
        cluster.edges[1..],
        [
            edge(0b0001, 0b0010, &[]),
            edge(0b0001, 0b0100, &[]),
            edge(0b0001, 0b1000, &[]),
            edge(0b0010, 0b0100, &[]),
            edge(0b0010, 0b1000, &[]),
        ]
    );
}

#[test]
fn a_cross_join_of_two_one_row_relations_is_one_relation() {
    let tree = cross(cross(counted("t1"), counted("t2"), None), ab(), None);
    let cluster = only(tree.as_ref());
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuCrossJoin", "GpuLoadParquet", "GpuLoadParquet"]
    );
    assert_eq!(cluster.one_row_relations, 0b001);
    assert_eq!(
        cluster.edges,
        [
            edge(0b010, 0b100, &[(rc(1, 0), rc(2, 0))]),
            edge(0b001, 0b010, &[]),
            edge(0b001, 0b100, &[]),
        ]
    );
}

#[test]
fn cross_joins_of_one_row_relations_alone_form_no_cluster() {
    // tpcds q88's shape: a cluster needs a hash join.
    let tree = cross(
        counted("t1"),
        cross(counted("t2"), counted("t3"), None),
        None,
    );
    assert!(found(tree.as_ref()).is_empty());
}

#[test]
fn a_one_row_cross_join_beside_a_non_inner_join_stays_a_wall() {
    let semi = Join::on(JoinType::LeftSemi, &[(0, 0)])
        .over(coalesce(scan("cust", &["c"])), scan("ss", &["sc", "q"]));
    let tree = cross(max_store_sales(), picking(semi, &[0]), None);
    let cluster = only(tree.as_ref());
    let semi_at = joins(tree.as_ref())[1];
    assert_eq!(
        (cluster.root, cluster.joins.clone()),
        (semi_at, vec![semi_at])
    );
    assert_eq!(cluster.one_row_relations, 0);
    assert_eq!(tables(&cluster, tree.as_ref()), ["cust", "ss"]);
    // Under the semi join the cross join roots a relation.
    let above = Join::on(JoinType::LeftSemi, &[(0, 1)]).over(
        scan("t1", &["a"]),
        cross(counted("t"), scan("t2", &["b"]), None),
    );
    let cluster = only(above.as_ref());
    assert_eq!(
        kinds(&cluster, above.as_ref()),
        ["GpuLoadParquet", "GpuCrossJoin"]
    );
    assert_eq!(
        (cluster.joins.clone(), cluster.one_row_relations),
        (vec![0], 0)
    );
    assert_eq!(cluster.edges[0].keys, [(rc(0, 0), rc(1, 1))]);
}

/// q23's shape with a join filter on `max_store_sales`' m: a cross join carries no residual.
fn filtered() -> Box<dyn GpuNode> {
    Join::on(JoinType::Inner, &[(0, 1)])
        .residual(
            greater("c", "m"),
            &[(JoinSide::Build, 0), (JoinSide::Probe, 0)],
        )
        .over(
            coalesce(scan("cust", &["c"])),
            cross(max_store_sales(), scan("ss", &["sc", "q"]), None),
        )
}

#[test]
fn a_residual_reading_a_one_row_relation_keeps_the_wall() {
    let tree = filtered();
    let cluster = only(tree.as_ref());
    assert_eq!(
        (cluster.joins.clone(), cluster.one_row_relations),
        (vec![0], 0)
    );
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuLoadParquet", "GpuCrossJoin"]
    );
}

#[test]
fn a_key_reading_a_one_row_relation_keeps_the_wall() {
    // Admitted, t2 would join t1 only through the one-row count, and every order of the three
    // would cross the two.
    let tree = inner(
        (1, 0),
        coalesce(cross(scan("t1", &["a"]), counted("t"), None)),
        scan("t2", &["b"]),
    );
    let cluster = only(tree.as_ref());
    assert_eq!(
        (cluster.joins.clone(), cluster.one_row_relations),
        (vec![0], 0)
    );
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuCrossJoin", "GpuLoadParquet"]
    );
}

#[test]
fn only_the_cross_join_whose_one_row_relation_a_residual_reads_is_a_wall() {
    let tree = cross(counted("t"), filtered(), None);
    let cluster = only(tree.as_ref());
    let all = joins(tree.as_ref());
    assert_eq!(
        (cluster.joins.clone(), cluster.one_row_relations),
        (vec![all[0], all[1]], 0b001)
    );
    assert_eq!(
        kinds(&cluster, tree.as_ref()),
        ["GpuAggregateBatches", "GpuLoadParquet", "GpuCrossJoin"]
    );
}

#[test]
fn named_gives_the_cross_join_its_cluster_id() {
    let tree = q23(None);
    let cluster = only(tree.as_ref());
    assert_eq!((cluster.id, cluster.joins), (1, joins(tree.as_ref())));
}
