//! `order` over one query: the clusters found, pinned and ordered, the tree rebuilt, the guard
//! over the whole written and ordered plans (rule 7, design section 3.5), and the facts recorded
//! once nothing more can fail. The planning budget counts footer reads and estimator calls and
//! falls back past its bounds (design section 6).

use std::collections::BTreeMap;

use super::rebuild::rebuilt;
use crate::optimizer::indexed::Indexed;
use crate::optimizer::{
    BuildRows, DecisionLog, Estimator, Fact, Inputs, Ordered, PlanningBounds, PlanningCounts,
    clusters,
};
use crate::plan::{GpuNode, NodeRef, PlanError, as_node_ref};
use crate::planner::PlanStatistics;
use crate::stats::FooterCache;

/// Ten times the most footer reads any sf1 query's order made over three benchmarks at five
/// modes, tpcds q14's 552 (`llm-wiki/artifacts/join-order/budget.md`).
const MOST_FOOTERS: u64 = 5_520;
/// Ten times the most estimator calls by the same measure, tpcds q64's 13,293.
const MOST_ESTIMATES: u64 = 132_930;

pub(crate) const BOUNDS: PlanningBounds = PlanningBounds {
    footers: MOST_FOOTERS,
    estimates: MOST_ESTIMATES,
};

/// `written` ordered at `lanes` within `bounds`; `None` where no cluster is reordered.
pub(crate) fn ordered(
    written: &dyn GpuNode,
    lanes: usize,
    statistics: PlanStatistics<'_>,
    log: &mut DecisionLog,
    bounds: PlanningBounds,
) -> Result<Option<Ordered>, PlanError> {
    let mut counts = PlanningCounts::new(statistics.footers, Some(bounds));
    let mut found = clusters(written)?;
    let planned = Estimator::new(written, Inputs { statistics })?;
    counts.estimates += 1;
    found.pin(&planned);
    found.order(written, &planned, lanes, &mut counts)?;
    let written_cost = planned.join_bytes()?;
    let tree = rebuilt(&Indexed::of(written), &found, lanes)?;
    let ordered_cost = match &tree {
        None => written_cost,
        Some((tree, _)) => {
            let estimator = Estimator::new(tree.as_ref(), Inputs { statistics })?;
            counts.estimates += 1;
            estimator.join_bytes()?
        }
    };
    counts.check()?;
    let dearer = is_dearer(written_cost, ordered_cost);
    let mut facts = Vec::new();
    for cluster in &found.clusters {
        facts.push(Fact::cluster(cluster));
        for lack in &cluster.asked {
            if let crate::optimizer::Lack::Set { table, columns } = lack {
                let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
                facts.push(Fact::asked(cluster.id, table, &columns));
            }
        }
    }
    facts.push(Fact::guard(dearer, written_cost, ordered_cost));
    facts.push(Fact::budget(counts.footer_reads(), counts.estimates));
    for fact in facts {
        log.record(fact);
    }
    Ok(tree.map(|(tree, ordinals)| Ordered {
        tree,
        ordinals,
        dearer,
    }))
}

/// Whether the guard prices the ordered plan over the written one: strictly, so a tie keeps it.
pub(crate) fn is_dearer(written: u64, ordered: u64) -> bool {
    ordered > written
}

pub(crate) fn counts(footers: &FooterCache, bounds: Option<PlanningBounds>) -> PlanningCounts<'_> {
    PlanningCounts {
        footers,
        start: read(footers),
        estimates: 0,
        bounds,
    }
}

pub(crate) fn footer_reads(counts: &PlanningCounts<'_>) -> u64 {
    read(counts.footers) - counts.start
}

pub(crate) fn check(counts: &PlanningCounts<'_>) -> Result<(), PlanError> {
    let Some(bounds) = counts.bounds else {
        return Ok(());
    };
    let over = |count: u64, bound: u64, what: &str| match count > bound {
        true => Err(PlanError::Unsupported(format!(
            "the order made {count} {what}, over its planning bound of {bound}"
        ))),
        false => Ok(()),
    };
    over(footer_reads(counts), bounds.footers, "footer reads")?;
    over(counts.estimates, bounds.estimates, "estimator calls")
}

fn read(footers: &FooterCache) -> u64 {
    let (decodes, hits) = footers.counts();
    decodes + hits
}

/// Per join of `tree`, by its preorder index, the whole rows of its build side's estimate.
pub(crate) fn build_rows(
    tree: &dyn GpuNode,
    statistics: PlanStatistics<'_>,
) -> Result<BuildRows, PlanError> {
    let estimator = Estimator::new(tree, Inputs { statistics })?;
    let seed = Indexed::of(tree);
    let rows = (0..seed.nodes.len())
        .filter(|&at| {
            matches!(
                as_node_ref(seed.nodes[at]),
                NodeRef::Join(_) | NodeRef::NestedLoopJoin(_) | NodeRef::CrossJoin(_)
            )
        })
        .map(|at| {
            let build = estimator.at(seed.child(at, 0));
            (at, crate::optimizer::whole(build.rows) as u64)
        })
        .collect::<BTreeMap<_, _>>();
    Ok(BuildRows(rows))
}
