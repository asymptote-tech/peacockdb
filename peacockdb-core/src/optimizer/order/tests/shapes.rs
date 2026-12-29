//! Each shape of design section 8 that a new order meets (`optimizer/cluster/tests/shapes.rs`),
//! answered under orders of its cluster: every order its TES admits, each way round, at most 16
//! drawn by a fixed seed, disassembled and run on the CPU against the written answer by the
//! answer rule. The order is given, not chosen: pbench orders nothing, so the statistics alone
//! would test no new order.

use datafusion::arrow::array::RecordBatch;
use datafusion::prelude::SessionContext;

use super::super::rebuild::rebuilt;
use super::{Draw, admitted, orientations};
use crate::executor::{CpuBackend, run_observed};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{Chosen, Edge, Tree, clusters};
use crate::plan::GpuNode;
use crate::planner;
use crate::test_support::queries_dir_for;
use crate::test_support::{answers_meet, batches_to_sorted_str, data_dir_for, mode_named};

fn run(ctx: &SessionContext, tree: &dyn GpuNode) -> Vec<RecordBatch> {
    let report =
        run_observed::<CpuBackend>(tree, &ctx.task_ctx(), None, None, None).expect("the run");
    report
        .batches
        .iter()
        .map(|b| b.record_batch().clone())
        .collect()
}

/// `query` of `dataset` planned at `mode`, its largest cluster's orders drawn and each answered
/// as the written tree; the count of orders run, the written one not among them. A cluster of
/// two relations runs one, its swap.
async fn answered(dataset: &str, query: &str, mode: &str) -> usize {
    let sql = std::fs::read_to_string(queries_dir_for(dataset).join(format!("{query}.sql")))
        .expect("the query");
    answered_sql(dataset, Some(query), &sql, mode).await
}

/// [`answered`] over `sql`, held to the written answer by the answer rule where `query` names it
/// and row for row where it is none of the corpus's.
async fn answered_sql(dataset: &str, query: Option<&str>, sql: &str, mode: &str) -> usize {
    let knobs = mode_named(mode).knobs_for(dataset);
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
    let (written, _) = planner::plan(&root, knobs).expect("a plan");
    let want = run(&ctx, written.as_ref());
    let found = clusters(written.as_ref()).expect("the clusters");
    let at = (0..found.clusters.len())
        .max_by_key(|&i| (found.clusters[i].relations.len(), usize::MAX - i))
        .expect("a cluster");
    let cluster = &found.clusters[at];
    // DPhyp's edges: those with keys, and the one-row ones.
    let edges: Vec<Edge> = (cluster.edges.iter())
        .filter(|e| !e.keys.is_empty() || e.residual.is_none())
        .cloned()
        .collect();
    let every: Vec<Tree> = (admitted(&edges, (1 << cluster.relations.len()) - 1).iter())
        .flat_map(orientations)
        .collect();
    let drawn = Draw(8).sample(&every, every.len().min(16));
    let lanes = knobs.target_partitions;
    let mut ran = 0;
    for order in &drawn {
        let mut chosen = found.clone();
        chosen.clusters[at].chosen = Some(Chosen {
            tree: order.clone(),
            pairs: Some(1),
        });
        let ordered =
            match rebuilt(&Indexed::of(written.as_ref()), &chosen, lanes).expect("the rebuild") {
                Some((tree, _)) => tree,
                None => continue,
            };
        let got = run(&ctx, ordered.as_ref());
        ran += 1;
        match query {
            Some(query) => {
                let met = answers_meet(dataset, "1", query, &want, &got).await;
                met.unwrap_or_else(|said| panic!("{query} in {order:?}: {said}"));
            }
            None => assert_eq!(
                batches_to_sorted_str(&got),
                batches_to_sorted_str(&want),
                "{order:?}"
            ),
        }
    }
    ran
}

/// NOT IN's rewrite: three anti joins on their TES, the top one's residual.
#[tokio::test]
async fn not_in_s_anti_joins_answer_under_every_order_their_tes_admits() {
    assert_eq!(
        answered("pbench", "not-in-correlated", "tp1_single").await,
        15
    );
}

#[tokio::test]
async fn a_null_equal_full_join_answers_under_every_order() {
    assert_eq!(answered("pbench", "indf-full-join", "tp1_single").await, 1);
}

#[tokio::test]
async fn a_cluster_under_the_rowmarker_project_answers_under_its_orders() {
    assert_eq!(answered("tpcds", "q96", "tp1_single").await, 15);
}

/// A limited scan under a join roots a relation, which every order copies whole.
#[tokio::test]
async fn a_cluster_with_a_limit_relation_answers_under_its_orders() {
    let sql =
        "SELECT d.d_id, f.f_id FROM dim d JOIN (SELECT * FROM fact LIMIT 10) f ON d.d_k = f.f_k";
    assert_eq!(answered_sql("pbench", None, sql, "tp1_single").await, 1);
}

#[tokio::test]
async fn a_cluster_under_a_mark_join_s_build_answers_under_its_orders() {
    assert_eq!(answered("tpcds", "q45", "tp1_single").await, 16);
}

/// At four lanes, as the `clusters` case plans it: the interleave above two clusters.
#[tokio::test]
async fn a_cluster_under_an_interleave_answers_under_its_orders_at_four_lanes() {
    assert_eq!(
        answered("pbench", "topk-over-joined-union", "tp4_sized").await,
        1
    );
}

#[tokio::test]
async fn a_cluster_under_grouping_sets_answers_under_its_orders() {
    assert_eq!(answered("tpch", "rollup-over-join", "tp1_single").await, 1);
}

#[tokio::test]
async fn a_cluster_with_an_empty_relation_answers_under_its_orders() {
    assert_eq!(
        answered("pbench", "empty-side-left-join", "tp1_single").await,
        1
    );
}
