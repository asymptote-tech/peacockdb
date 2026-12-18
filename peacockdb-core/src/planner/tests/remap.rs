//! The remap of the loaders against what it replaced: the budgeted arm translating a second
//! time at the sizes the estimator solved for. Over every corpus query at `tp4-sized`, the
//! plan is the second translation's, as debug and as text, and a refusal is the same refusal.
//!
//! Debug as well as text because the rendering prints neither a loader's survivors nor
//! `can_be_null` (`plan/tests/layout_injection.rs`).

use std::sync::Arc;

use datafusion::physical_plan::ExecutionPlan;

use super::plan_goldens::queries;
use crate::plan::{Batching, GpuNode, PlanError, check_output_schema, validate};
use crate::plan_text::render_plan;
use crate::planner::translator::Translator;
use crate::planner::{self, MIN_TARGET_BATCH_BYTES, MemoryModel, PlanKnobs, estimate};
use crate::test_support::{CORPUS_DATASETS, data_dir_for, mode_named};

/// The budgeted arm as it was: the seed pass priced, then the translator's own entry again
/// at the targets, held to reach as many sources as the first.
fn translated_twice(
    root: &Arc<dyn ExecutionPlan>,
    knobs: PlanKnobs,
) -> Result<(Box<dyn GpuNode>, MemoryModel), PlanError> {
    let translator = || {
        Translator::new(
            knobs.target_partitions,
            Batching::Sized {
                target_batch_bytes: MIN_TARGET_BATCH_BYTES as usize,
            },
        )
        .with_small_table_bytes(knobs.small_table_bytes)
    };
    let first = translator().translate(root)?;
    validate(first.as_ref())?;
    let targets: Vec<u64> = estimate(first.as_ref(), knobs.budget)?
        .sources
        .iter()
        .map(|source| source.target_batch_bytes)
        .collect();
    let second = translator().with_source_targets(targets.clone());
    let tree = second.translate(root)?;
    assert_eq!(
        second.sources_reached(),
        targets.len(),
        "the passes reach the same sources"
    );
    validate(tree.as_ref())?;
    check_output_schema(tree.as_ref(), &root.schema())?;
    let model = estimate(tree.as_ref(), knobs.budget)?;
    Ok((tree, model))
}

#[tokio::test]
async fn the_remap_is_the_second_translation_at_every_tp4_sized_query() {
    let mode = mode_named("tp4_sized");
    let mut counts = Vec::new();
    for (dataset, sf) in CORPUS_DATASETS {
        let knobs = mode.knobs_for(dataset);
        let ctx = crate::register_tables_for(
            crate::build_session_state(knobs.target_partitions),
            &data_dir_for(dataset, sf),
        )
        .await
        .expect("register the tables");
        let (mut planned, mut refused) = (0, 0);
        for (name, path) in queries(dataset) {
            let sql = std::fs::read_to_string(&path).expect("the query text");
            let root = match ctx.sql(&sql).await {
                Ok(frame) => frame.create_physical_plan().await,
                Err(e) => Err(e),
            };
            // DataFusion's own refusal reaches neither pass.
            let Ok(root) = root else {
                refused += 1;
                continue;
            };
            let what = format!("{dataset}/{name}");
            match (planner::plan(&root, knobs), translated_twice(&root, knobs)) {
                (Ok((remapped, model)), Ok((twice, twice_model))) => {
                    assert_eq!(
                        format!("{remapped:#?}"),
                        format!("{twice:#?}"),
                        "{what}: as debug"
                    );
                    assert_eq!(
                        render_plan(remapped.as_ref()),
                        render_plan(twice.as_ref()),
                        "{what}: as text"
                    );
                    assert_eq!(model, twice_model, "{what}: the memory model");
                    planned += 1;
                }
                (Err(remapped), Err(twice)) => {
                    assert_eq!(remapped, twice, "{what}: the refusal");
                    refused += 1;
                }
                (remapped, twice) => panic!(
                    "{what}: the remap {} and the second translation {}",
                    outcome(&remapped),
                    outcome(&twice)
                ),
            }
        }
        counts.push((*dataset, planned, refused));
    }
    assert_eq!(
        counts,
        [("tpch", 48, 0), ("tpcds", 82, 17), ("pbench", 82, 2)],
        "(dataset, planned, refused)"
    );
}

fn outcome(result: &Result<(Box<dyn GpuNode>, MemoryModel), PlanError>) -> String {
    match result {
        Ok(_) => "plans".to_string(),
        Err(e) => format!("refuses: {e:?}"),
    }
}
