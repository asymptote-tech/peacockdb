//! One case per shape of design section 8 that a new order meets: the cluster each forms, and
//! how its columns lift. Each plans its query at `tp1-single` unless named, with no statistics,
//! so each condition line is `- -`.

use datafusion::common::JoinType;

use super::rc;
use crate::optimizer::cluster::indexed::Indexed;
use crate::optimizer::{Clusters, RelColumn, clusters};
use crate::plan::{GpuNode, NodeRef, PlanError};
use crate::planner;
use crate::test_support::{data_dir_for, mode_named, queries_dir_for};

async fn planned(dataset: &str, sql: &str, mode: &str) -> Result<Box<dyn GpuNode>, PlanError> {
    let mode = mode_named(mode);
    let knobs = mode.knobs_for(dataset);
    let ctx = crate::register_tables_for(
        crate::build_session_state(knobs.target_partitions),
        &data_dir_for(dataset, "1"),
    )
    .await
    .expect("register the tables");
    let root = (ctx.sql(sql).await.expect("DataFusion plans it"))
        .create_physical_plan()
        .await
        .expect("a physical plan");
    planner::plan(&root, knobs).map(|(tree, _)| tree)
}

fn query(dataset: &str, name: &str) -> String {
    std::fs::read_to_string(queries_dir_for(dataset).join(format!("{name}.sql")))
        .expect("the query")
}

fn clusters_of(tree: &dyn GpuNode) -> Clusters {
    clusters(tree).expect("the clusters")
}

async fn corpus(dataset: &str, name: &str, mode: &str) -> Box<dyn GpuNode> {
    (planned(dataset, &query(dataset, name), mode).await).expect("a plan")
}

/// Each edge's keys, per cluster.
fn keys(found: &Clusters) -> Vec<Vec<Vec<(RelColumn, RelColumn)>>> {
    (found.clusters.iter())
        .map(|cluster| cluster.edges.iter().map(|edge| edge.keys.clone()).collect())
        .collect()
}

fn block(id: usize, relations: &[&str], order: &str) -> String {
    let lines: String = (relations.iter())
        .map(|relation| format!("  relation {relation}\n"))
        .collect();
    format!("cluster MJ{id} written\n{lines}  condition - -\n  order {order}\n")
}

/// NOT IN's rewrite: three `RightAnti` joins, each edge on its TES, and the top one's residual.
#[tokio::test]
async fn not_in_s_anti_joins_form_one_cluster_whose_keys_lift_to_the_probe() {
    let tree = corpus("pbench", "not-in-correlated", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    let relations = ["0 sub", "1 sub (f)", "2 sub", "3 fact"];
    assert_eq!(found.text(), block(1, &relations, "(0 (1 (2 3)))"));
    let masks: Vec<(u64, u64, bool)> = (found.clusters[0].edges.iter())
        .map(|edge| (edge.left, edge.right, edge.residual.is_some()))
        .collect();
    assert_eq!(
        masks,
        [
            (0b1000, 0b0100, false),
            (0b1000, 0b0010, false),
            (0b1100, 0b0001, true)
        ]
    );
    assert!(
        found.clusters[0]
            .edges
            .iter()
            .all(|edge| edge.kind == JoinType::LeftAnti)
    );
    assert_eq!(
        keys(&found),
        [vec![
            vec![(rc(3, 2), rc(2, 0)), (rc(3, 1), rc(2, 1))],
            vec![(rc(3, 2), rc(1, 0))],
            vec![(rc(3, 2), rc(0, 0))],
        ]]
    );
    let tree = corpus("pbench", "not-in-uncorrelated", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    assert_eq!(found.text(), block(1, &["2 sub", "3 fact"], "(2 3)"));
    assert_eq!(keys(&found), [vec![vec![(rc(1, 1), rc(0, 0))]]]);
    let sql = query("pbench", "not-in-uncorrelated");
    assert!(planned("pbench", &sql, "tp4_single").await.is_err());
}

/// Promoted `IS NOT DISTINCT FROM`: a NULL-equal `Full` join, not strong, and no null-key filter.
#[tokio::test]
async fn a_null_equal_full_join_forms_a_cluster_with_no_null_key_filter() {
    let tree = corpus("pbench", "indf-full-join", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    assert_eq!(found.text(), block(1, &["0 tiny", "1 dim"], "(0 1)"));
    let edge = &found.clusters[0].edges[0];
    assert_eq!((edge.kind, edge.null_equals_null), (JoinType::Full, true));
    assert!(found.clusters[0].nullable_keys.is_empty());
    assert_eq!(keys(&found), [vec![vec![(rc(0, 1), rc(1, 1))]]]);
}

/// `count(*)`'s `__rowmarker__` project sits above the cluster and is no part of it.
#[tokio::test]
async fn the_rowmarker_project_is_above_the_cluster() {
    let tree = corpus("tpcds", "q96", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    let relations = [
        "0 store (f)",
        "1 time_dim (f)",
        "2 household_demographics (f)",
        "3 store_sales",
    ];
    assert_eq!(found.text(), block(1, &relations, "(0 (1 (2 3)))"));
    let nodes = Indexed::of(tree.as_ref()).nodes;
    let root = found.clusters[0].root;
    assert_eq!(
        (nodes[root - 1].name(), nodes[root].name()),
        ("GpuProject", "GpuHashJoin")
    );
    assert_eq!(
        keys(&found),
        [vec![
            vec![(rc(2, 0), rc(3, 1))],
            vec![(rc(1, 0), rc(3, 0))],
            vec![(rc(0, 0), rc(3, 2))],
        ]]
    );
}

/// A limited scan under a join roots a relation; a cross join with no one-row side forms none.
#[tokio::test]
async fn a_limit_roots_a_relation() {
    let sql =
        "SELECT d.d_id, f.f_id FROM dim d JOIN (SELECT * FROM fact LIMIT 10) f ON d.d_k = f.f_k";
    let tree = planned("pbench", sql, "tp1_single").await.expect("a plan");
    let found = clusters_of(tree.as_ref());
    assert_eq!(found.text(), block(1, &["0 limit(fact)", "1 dim"], "(0 1)"));
    assert_eq!(keys(&found), [vec![vec![(rc(0, 1), rc(1, 1))]]]);
    let tree = corpus("tpch", "nested-limits", "tp1_single").await;
    assert!(found_none(tree.as_ref()));
}

fn found_none(tree: &dyn GpuNode) -> bool {
    clusters_of(tree).clusters.is_empty()
}

/// A `LeftMark` join is a wall, and a cluster forms under its build.
#[tokio::test]
async fn a_mark_join_is_a_wall_with_a_cluster_under_its_build() {
    let tree = corpus("tpcds", "q45", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    let relations = [
        "0 item",
        "1 date_dim (f)",
        "2 customer_address",
        "3 customer",
        "4 web_sales",
    ];
    assert_eq!(found.text(), block(1, &relations, "(0 (1 (2 (3 4))))"));
    let ix = Indexed::of(tree.as_ref());
    let mark = (0..ix.nodes.len())
        .find(|at| matches!(ix.node(*at), NodeRef::Join(j) if j.join_type == JoinType::LeftMark))
        .expect("the mark join");
    let build = ix.child(mark, 0);
    let root = found.clusters[0].root;
    assert!(
        build < root && root < ix.ends[build],
        "MJ1 at {root} under the build at {build}"
    );
    assert_eq!(
        keys(&found),
        [vec![
            vec![(rc(3, 0), rc(4, 2))],
            vec![(rc(2, 0), rc(3, 1))],
            vec![(rc(1, 0), rc(4, 0))],
            vec![(rc(0, 0), rc(4, 1))],
        ]]
    );
    let tree = corpus("pbench", "exists-or-mark", "tp1_single").await;
    assert!(found_none(tree.as_ref()));
}

/// An interleave sits above two clusters, each null-key filter unwired at four lanes.
#[tokio::test]
async fn an_interleave_sits_above_two_clusters_at_four_lanes_as_at_one() {
    let tree = corpus("pbench", "topk-over-joined-union", "tp4_sized").await;
    let four = clusters_of(tree.as_ref());
    let one = clusters_of(
        corpus("pbench", "topk-over-joined-union", "tp1_single")
            .await
            .as_ref(),
    );
    let text = block(1, &["0 dim (f)", "1 fact (f)"], "(0 1)")
        + &block(2, &["2 dim (f)", "3 fact (f)"], "(2 3)");
    assert_eq!((four.text(), one.text()), (text.clone(), text));
    for cluster in &four.clusters {
        let tested: Vec<RelColumn> = cluster.nullable_keys.iter().copied().collect();
        assert_eq!(tested, [rc(0, 0), rc(1, 1)], "MJ{}", cluster.id);
    }
    assert_eq!(
        keys(&four),
        [
            vec![vec![(rc(0, 0), rc(1, 1))]],
            vec![vec![(rc(0, 0), rc(1, 1))]]
        ]
    );
}

/// A grouping-sets aggregate sits above its cluster; `DISTINCT`'s aggregates are relations.
#[tokio::test]
async fn grouping_sets_and_distinct_aggregates_sit_above_their_clusters() {
    let tree = corpus("tpch", "rollup-over-join", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    assert_eq!(found.text(), block(1, &["0 nation", "1 customer"], "(0 1)"));
    assert_eq!(keys(&found), [vec![vec![(rc(0, 0), rc(1, 0))]]]);
    let tree = corpus("tpcds", "q38", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    let text = [
        block(1, &["0 agg(MJ2)", "3 agg(MJ3)"], "(0 3)"),
        block(
            2,
            &["0 customer", "1 date_dim (f)", "2 web_sales"],
            "(0 (1 2))",
        ),
        block(3, &["3 agg(MJ4)", "6 agg(MJ5)"], "(3 6)"),
        block(
            4,
            &["3 customer", "4 date_dim (f)", "5 catalog_sales"],
            "(3 (4 5))",
        ),
        block(
            5,
            &["6 customer", "7 date_dim (f)", "8 store_sales"],
            "(6 (7 8))",
        ),
    ]
    .concat();
    assert_eq!(found.text(), text);
    let semi = vec![
        (rc(1, 0), rc(0, 0)),
        (rc(1, 1), rc(0, 1)),
        (rc(1, 2), rc(0, 2)),
    ];
    let sales = vec![vec![(rc(1, 0), rc(2, 0))], vec![(rc(0, 0), rc(2, 1))]];
    assert_eq!(
        keys(&found),
        [
            vec![semi.clone()],
            sales.clone(),
            vec![semi],
            sales.clone(),
            sales
        ]
    );
}

/// A `GpuEmpty` build is relation `-`; a cross join with an empty build has no one-row side.
#[tokio::test]
async fn an_empty_side_is_a_relation_of_no_load() {
    let tree = corpus("pbench", "empty-side-left-join", "tp1_single").await;
    let found = clusters_of(tree.as_ref());
    assert_eq!(found.text(), block(1, &["- empty()", "0 tiny"], "(- 0)"));
    let edge = &found.clusters[0].edges[0];
    assert_eq!((edge.kind, edge.builds_left), (JoinType::Left, false));
    assert_eq!(keys(&found), [vec![vec![(rc(1, 1), rc(0, 1))]]]);
    let tree = corpus("pbench", "cross-empty-build", "tp1_single").await;
    assert!(found_none(tree.as_ref()));
}
