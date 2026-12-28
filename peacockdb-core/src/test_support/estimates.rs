//! Every query of a bench planned at one mode with the written knobs and estimated, each node as
//! stage F of the exec-model prototype prints it: the parity target's renderer, and the sweep's.
//! `ordered` renders stage O's text the same way, over the plan with the order on.

use std::path::PathBuf;
use std::time::Instant;

use crate::optimizer::{Estimate, Estimator, Inputs, clusters, whole};
use crate::plan::{GpuNode, PlanError, node_name};
use crate::planner::{self, PlanStatistics};
use crate::stats::{FooterCache, StatisticsCatalog};

use super::committed::committed_samples;
use super::corpus::session_for;
use super::{Counts, EstimatedPlan, EstimatedTree, mode_named, queries_dir_for, testdata_root};

mod ordered;
#[cfg(test)]
mod tests;

pub(crate) async fn estimated_plans(
    dataset: &str,
    sf: &str,
    mode: &str,
    counts: Counts,
    samples: bool,
) -> Vec<(String, EstimatedPlan)> {
    let mode = mode_named(&mode.replace('-', "_"));
    let catalog = opened(dataset, sf, counts);
    let footers = FooterCache::new();
    let statistics = PlanStatistics {
        catalog: &catalog,
        footers: &footers,
        samples: samples.then(|| committed_samples(dataset, sf)),
    };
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
        let tree = match planner::plan(&plan, mode.knobs_for(dataset)) {
            Ok((tree, _)) => tree,
            Err(e) => {
                found.push((query, EstimatedPlan::Refused(e.to_string())));
                continue;
            }
        };
        let start = Instant::now();
        let estimated = Estimator::new(tree.as_ref(), Inputs { statistics });
        let micros = start.elapsed().as_micros();
        let plan = match estimated.and_then(|planned| {
            let text = cluster_text(tree.as_ref(), &planned, statistics)?;
            Ok((planned, text))
        }) {
            Ok((estimator, text)) => rendered(tree.as_ref(), &estimator, micros, text),
            Err(e) => EstimatedPlan::Unestimated(e.to_string()),
        };
        found.push((query, plan));
    }
    found
}

/// Stage O's text of every query of `dataset` at `mode`, over the `counts` sidecar and the samples
/// (`ordered.rs`).
pub(crate) async fn ordered_plans(
    dataset: &str,
    sf: &str,
    mode: &str,
    counts: Counts,
) -> Vec<(String, EstimatedPlan)> {
    ordered::ordered_plans(dataset, sf, mode, counts).await
}

/// The `counts` sidecar of `dataset` opened against its data. A HyperLogLog sidecar lists nothing.
fn opened(dataset: &str, sf: &str, counts: Counts) -> StatisticsCatalog {
    let data = super::data_dir_for(dataset, sf);
    let suffix = match counts {
        Counts::Exact => "json",
        Counts::Estimated => "hll.json",
    };
    let sidecar = testdata_root().join(format!("stats/{dataset}.sf{sf}.{suffix}"));
    let catalog = StatisticsCatalog::open(&sidecar, &data)
        .unwrap_or_else(|e| panic!("{}: {e}", sidecar.display()));
    if let Counts::Estimated = counts {
        assert!(
            catalog.listed().is_empty(),
            "{}: the sidecar lists {:?}",
            sidecar.display(),
            catalog.listed()
        );
    }
    catalog
}

fn queries(dataset: &str) -> Vec<(String, PathBuf)> {
    let dir = queries_dir_for(dataset);
    let entries = std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    let mut found: Vec<(String, PathBuf)> = (entries.filter_map(|entry| entry.ok()))
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "sql"))
        .filter_map(|path| Some((path.file_stem()?.to_str()?.to_string(), path)))
        .collect();
    found.sort();
    found
}

/// The cluster text of `tree`: rule R over `planned`, and with samples the condition over a
/// second estimate without them.
fn cluster_text(
    tree: &dyn GpuNode,
    planned: &Estimator<'_>,
    statistics: PlanStatistics<'_>,
) -> Result<String, PlanError> {
    let mut found = clusters(tree)?;
    found.pin(planned);
    if statistics.samples.is_some() {
        let statistics = PlanStatistics {
            samples: None,
            ..statistics
        };
        let bare = Estimator::new(tree, Inputs { statistics })?;
        found.condition(planned, &bare);
    }
    Ok(found.text())
}

pub(crate) fn rendered(
    tree: &dyn GpuNode,
    estimator: &Estimator,
    micros: u128,
    clusters: String,
) -> EstimatedPlan {
    let mut nodes = Vec::new();
    preorder(tree, &mut nodes);
    let mut posts = vec![0; nodes.len()];
    post_order(tree, &mut 0, &mut 0, &mut posts);
    let mut lines = Vec::with_capacity(nodes.len());
    let mut marks = Vec::with_capacity(nodes.len());
    let mut problems = Vec::new();
    for (at, node) in nodes.into_iter().enumerate() {
        let here = estimator.at(at);
        let fields = node
            .kind()
            .schema()
            .map_or(&[][..], |s| s.fields.fields().as_ref());
        let width = match Estimator::row_width(fields, &here.columns) {
            Ok(width) => width,
            Err(e) => return EstimatedPlan::Unestimated(format!("node {at}: {e}")),
        };
        let kind = node_name(node.as_any());
        problems.extend(
            unsound(here, width)
                .into_iter()
                .map(|p| format!("node {at} {kind}: {p}")),
        );
        let ndv: Vec<String> = here.columns.iter().map(|c| figure(c.ndv)).collect();
        let ppm: Vec<String> = (here.columns.iter())
            .map(|c| figure(c.null_share * 1_000_000.0))
            .collect();
        lines.push(format!(
            "node {at} {kind} rows={} width={} ndv={} null_ppm={}",
            figure(here.rows),
            figure(width),
            listed(&ndv),
            listed(&ppm)
        ));
        marks.push(here.marks.len());
    }
    let join_bytes = match estimator.join_bytes() {
        Ok(bytes) => bytes,
        Err(e) => return EstimatedPlan::Unestimated(e.to_string()),
    };
    EstimatedPlan::Estimated(EstimatedTree {
        lines,
        marks,
        posts,
        join_bytes,
        problems,
        micros,
        clusters,
        guard: None,
        plan: None,
    })
}

fn preorder<'t>(node: &'t dyn GpuNode, into: &mut Vec<&'t dyn GpuNode>) {
    into.push(node);
    for child in node.children() {
        preorder(child, into);
    }
}

/// Fills `posts`, by preorder place, with each node's post-order place.
fn post_order(node: &dyn GpuNode, pre: &mut usize, post: &mut usize, posts: &mut [usize]) {
    let here = *pre;
    *pre += 1;
    for child in node.children() {
        post_order(child, pre, post, posts);
    }
    posts[here] = *post;
    *post += 1;
}

/// `x` whole, printed as the integer it is: no `-0`, every digit of a large one.
fn figure(x: f64) -> String {
    let x = whole(x);
    match x == 0.0 {
        true => "0".to_string(),
        false => format!("{x:.0}"),
    }
}

fn listed(figures: &[String]) -> String {
    match figures.is_empty() {
        true => "-".to_string(),
        false => figures.join(","),
    }
}

/// What no estimate may hold: a figure that is not finite or is negative, an NDV over the rows, a
/// NULL share outside [0, 1].
fn unsound(estimate: &Estimate, width: f64) -> Vec<String> {
    let mut found = Vec::new();
    if !width.is_finite() || width < 0.0 {
        found.push(format!("width {width}"));
    }
    if !estimate.rows.is_finite() || estimate.rows < 0.0 {
        found.push(format!("rows {}", estimate.rows));
    }
    for (i, column) in estimate.columns.iter().enumerate() {
        if !column.ndv.is_finite() || column.ndv < 0.0 || column.ndv > estimate.rows {
            found.push(format!(
                "column {i} ndv {} of {} rows",
                column.ndv, estimate.rows
            ));
        }
        if !(0.0..=1.0).contains(&column.null_share) {
            found.push(format!("column {i} null share {}", column.null_share));
        }
    }
    found
}
