//! Stage O's text of every query of a bench at one mode: the plan with the order alone, over the
//! sidecar and the samples, rendered as stage O of the exec-model prototype prints it. The cluster
//! blocks are those `Clusters::order` chose over the seed, the guard is the log's, and the node
//! lines and the plan text are the tree's that runs.

use std::time::Instant;

use crate::optimizer::{Estimator, Inputs, PlanningCounts, clusters};
use crate::plan::{GpuNode, PlanError};
use crate::plan_text::render_plan;
use crate::planner::{self, PlanStatistics};
use crate::stats::FooterCache;

use super::super::committed::committed_samples;
use super::super::corpus::session_for;
use super::super::{Counts, EstimatedPlan, ORDER_ALONE, mode_named};
use super::{opened, queries, rendered};

pub(crate) async fn ordered_plans(
    dataset: &str,
    sf: &str,
    mode: &str,
    counts: Counts,
) -> Vec<(String, EstimatedPlan)> {
    let mode = mode_named(&mode.replace('-', "_"));
    let catalog = opened(dataset, sf, counts);
    let footers = FooterCache::new();
    let statistics = PlanStatistics {
        catalog: &catalog,
        footers: &footers,
        samples: Some(committed_samples(dataset, sf)),
    };
    let knobs = mode.knobs_for(dataset);
    let ctx = session_for(dataset, sf, mode.target_partitions).await;
    let mut found = Vec::new();
    for (query, path) in queries(dataset) {
        let sql = std::fs::read_to_string(&path).expect("the query text");
        let planned = match ctx.sql(&sql).await {
            Ok(frame) => frame.create_physical_plan().await,
            Err(e) => Err(e),
        };
        let plan = match planned {
            Ok(plan) => plan,
            Err(e) => {
                found.push((query, EstimatedPlan::Refused(format!("by datafusion: {e}"))));
                continue;
            }
        };
        let (seed, ordered) = match (
            planner::plan(&plan, knobs),
            planner::plan_optimized(&plan, knobs, ORDER_ALONE, Some(statistics)),
        ) {
            (Ok((seed, _)), Ok((tree, _, log, _))) => (seed, (tree, log.text())),
            (Err(e), _) | (_, Err(e)) => {
                found.push((query, EstimatedPlan::Refused(e.to_string())));
                continue;
            }
        };
        let (tree, log) = ordered;
        let start = Instant::now();
        let estimated = Estimator::new(tree.as_ref(), Inputs { statistics });
        let micros = start.elapsed().as_micros();
        let text = cluster_text(seed.as_ref(), statistics, mode.target_partitions);
        let plan = match (estimated, text) {
            (Ok(estimator), Ok(text)) => {
                let mut plan = rendered(tree.as_ref(), &estimator, micros, text);
                if let EstimatedPlan::Estimated(rendered) = &mut plan {
                    rendered.guard = guard_line(&log);
                    let (ordered, written) =
                        (render_plan(tree.as_ref()), render_plan(seed.as_ref()));
                    rendered.plan = (ordered != written).then_some(ordered);
                }
                plan
            }
            (Err(e), _) | (_, Err(e)) => EstimatedPlan::Unestimated(e.to_string()),
        };
        found.push((query, plan));
    }
    found
}

/// Stage O's cluster blocks over `seed`: found, pinned and ordered at `lanes` on the seed's
/// estimate, the condition over a second estimate without the samples.
fn cluster_text(
    seed: &dyn GpuNode,
    statistics: PlanStatistics<'_>,
    lanes: usize,
) -> Result<String, PlanError> {
    let planned = Estimator::new(seed, Inputs { statistics })?;
    let mut found = clusters(seed)?;
    found.pin(&planned);
    let mut counts = PlanningCounts::new(statistics.footers, None);
    found.order(seed, &planned, lanes, &mut counts)?;
    let statistics = PlanStatistics {
        samples: None,
        ..statistics
    };
    let bare = Estimator::new(seed, Inputs { statistics })?;
    found.condition(&planned, &bare);
    Ok(found.ordered_text())
}

/// The log's `guard` fact as stage O prints it: `guard <verdict> written=<n> ordered=<n>`.
fn guard_line(log: &str) -> Option<String> {
    let fact = log.lines().find(|line| line.starts_with("guard "))?;
    Some(fact.replacen("guard verdict=", "guard ", 1))
}
