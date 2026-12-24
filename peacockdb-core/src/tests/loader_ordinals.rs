//! The written plan's loader ordinals against the plan goldens. A load's ordinal is its position
//! among the `GpuLoadParquet` lines of its query's section in `<mode>.plans.txt`. Stage F numbers
//! its loads the same way.

use crate::executor::PlanIndex;
use crate::optimizer::LoaderOrdinals;
use crate::plan::{GpuLoadParquet, GpuNode, NodeRef, as_node_ref};
use crate::planner;
use crate::planner::PlanKnobs;
use crate::test_support::{MODES, data_dir_for, golden_dir_for, ordered_sections, queries_dir_for};

/// The words of a load's node line that name it: its table, its columns and its mapping.
fn named(load: &GpuLoadParquet) -> [String; 3] {
    let schema = load.kind().schema().expect("a load declares its schema");
    let projected: Vec<String> = load
        .projection
        .iter()
        .enumerate()
        .map(|(at, ordinal)| format!("{}@{ordinal}", schema.fields.field(at).name()))
        .collect();
    let lanes: Vec<String> = load
        .partition_groups
        .iter()
        .map(|lane| {
            let batches: Vec<String> = lane
                .iter()
                .map(|batch| {
                    let groups: Vec<String> = batch.iter().map(u32::to_string).collect();
                    format!("[{}]", groups.join(","))
                })
                .collect();
            format!("[{}]", batches.join(","))
        })
        .collect();
    [
        format!("table={}, ", load.table),
        format!("projections=[{}]", projected.join(", ")),
        format!("partition_groups=[{}]", lanes.join(",")),
    ]
}

/// The written plan of `sql`, or `None` where DataFusion or the planner refuses it.
async fn written(
    ctx: &datafusion::prelude::SessionContext,
    sql: &str,
    knobs: PlanKnobs,
) -> Option<Box<dyn GpuNode>> {
    let plan = ctx.sql(sql).await.ok()?.create_physical_plan().await.ok()?;
    planner::plan(&plan, knobs).ok().map(|(tree, _)| tree)
}

async fn holds_for(dataset: &str) {
    let mut compared = 0;
    for mode in &MODES {
        let golden = golden_dir_for(dataset, "1").join(format!("{}.plans.txt", mode.name));
        let text = std::fs::read_to_string(&golden).expect("a plan golden");
        let ctx = crate::register_tables_for(
            crate::build_session_state(mode.target_partitions),
            &data_dir_for(dataset, "1"),
        )
        .await
        .expect("register the tables");
        for (query, section) in ordered_sections(&text) {
            let lines: Vec<&str> = section
                .lines()
                .filter(|line| line.trim_start().starts_with("GpuLoadParquet: table="))
                .collect();
            let sql =
                std::fs::read_to_string(queries_dir_for(dataset).join(format!("{query}.sql")))
                    .expect("the query text");
            let what = format!("{dataset}/{query} at {}", mode.name);
            let Some(tree) = written(&ctx, &sql, mode.knobs_for(dataset)).await else {
                assert!(
                    lines.is_empty(),
                    "{what} does not plan, yet its golden prints loads"
                );
                continue;
            };
            let index = PlanIndex::build(tree.as_ref()).expect("an index");
            let ordinals = LoaderOrdinals::written(&index);
            let mut loads = 0;
            for (at, indexed) in index.nodes.iter().enumerate() {
                let NodeRef::LoadParquet(load) = as_node_ref(indexed.node) else {
                    continue;
                };
                let ordinal = ordinals.of(at).expect("every load has an ordinal");
                let line = lines
                    .get(ordinal)
                    .unwrap_or_else(|| panic!("{what}: no load line {ordinal}"));
                for word in named(load) {
                    assert!(
                        line.contains(&word),
                        "{what}: load {ordinal} is not `{word}`: {line}"
                    );
                }
                loads += 1;
            }
            assert_eq!(loads, lines.len(), "{what}: the loads and the load lines");
            compared += 1;
        }
    }
    assert!(compared > 0, "{dataset}: no plan compared");
}

#[tokio::test]
async fn tpch_loads_are_numbered_as_the_plan_text_prints_them() {
    holds_for("tpch").await;
}

#[tokio::test]
async fn tpcds_loads_are_numbered_as_the_plan_text_prints_them() {
    holds_for("tpcds").await;
}

#[tokio::test]
async fn pbench_loads_are_numbered_as_the_plan_text_prints_them() {
    holds_for("pbench").await;
}
