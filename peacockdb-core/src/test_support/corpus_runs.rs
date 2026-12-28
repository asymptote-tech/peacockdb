//! A planned corpus tree run on the CPU: the run with its two accounting assertions, the run
//! logged into the decision log, and the run observed by the optimizer's observer where a switch
//! makes one.

use datafusion::execution::context::SessionContext;

use crate::executor::{
    Backend, Batch, CpuBackend, ObserverCounts, OutputHook, RunObserver, RunReport, run_observed,
};
use crate::optimizer::{self, BuildRows, DecisionLog, Fact, InFlight, LoaderOrdinals};
use crate::plan::GpuNode;
use crate::planner::{OptimizerKnobs, PlanStatistics};
use crate::stats::FooterCache;

use super::committed::{committed_catalog, committed_samples};
use super::corpus::{CpuRun, plan_variant_at};
use super::{Mode, SwitchedRun};

/// Run a planned `tree` on the CPU backend in `ctx`, with the two accounting assertions every
/// run makes.
pub(crate) fn run_planned(ctx: &SessionContext, tree: Box<dyn GpuNode>, what: &str) -> CpuRun {
    run_hooked(ctx, tree, what, None, None)
}

/// `tree` run as [`run_planned`] runs it, with `observe`'s facts on every batch a node emits
/// recorded into `log`: the log planning returned, so the case writes one text for both.
pub(crate) fn run_logged(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    log: &mut DecisionLog,
    observe: impl FnMut(usize, usize, usize) -> Vec<Fact>,
) -> CpuRun {
    run_hooked(
        ctx,
        tree,
        what,
        Some(logging_hook::<CpuBackend>(log, None, observe)),
        None,
    )
}

/// `tree` run as [`run_logged`] runs it with [`optimizer::run_facts`], watched by `observer` where
/// there is one, which comes back with it. Its facts must agree with the run's counts, and go
/// into `log` after the run.
pub(crate) fn run_switched(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    log: &mut DecisionLog,
    observer: Option<InFlight>,
) -> (CpuRun, Option<InFlight>) {
    let Some(mut observer) = observer else {
        return (run_logged(ctx, tree, what, log, optimizer::run_facts), None);
    };
    let hook = logging_hook::<CpuBackend>(log, None, optimizer::run_facts);
    let run = run_hooked(ctx, tree, what, Some(hook), Some(&mut observer));
    observer
        .agrees(&run.report.observed)
        .unwrap_or_else(|said| panic!("{what}: {said}"));
    for fact in observer.facts() {
        log.record(fact);
    }
    (run, Some(observer))
}

/// `query` planned at `mode` with `switches` and run on the CPU by [`run_switched`], over a
/// `FooterCache` of its own and, where `order` is on, the committed statistics. It is what the
/// device's opt entry gives, for the same knobs.
#[cfg_attr(feature = "rust-only", allow(dead_code))] // callers: the device cells and tests
pub(crate) async fn switched_on_the_cpu(
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &Mode,
    switches: OptimizerKnobs,
) -> SwitchedRun {
    let what = format!("{dataset}/{query} at {} on the cpu", mode.name);
    let footers = FooterCache::new();
    let statistics = ordering_statistics(dataset, sf, switches, &footers);
    let (ctx, tree, mut log, ordinals) =
        plan_variant_at(dataset, sf, query, mode, switches, statistics).await;
    let estimated = build_rows_of(tree.as_ref(), statistics, &what);
    let observer = in_flight_of(
        tree.as_ref(),
        &footers,
        switches,
        ordinals,
        estimated,
        &what,
    );
    let (run, observer) = run_switched(&ctx, tree, &what, &mut log, observer);
    SwitchedRun {
        tree: run.tree,
        report: run.report,
        batches: run.batches,
        log,
        observer,
    }
}

/// The committed exact sidecar and samples over `footers` where `switches` turn `order` on, which
/// reads them; else none.
#[cfg_attr(feature = "rust-only", allow(dead_code))] // callers: the device cells and tests
pub(crate) fn ordering_statistics<'a>(
    dataset: &str,
    sf: &str,
    switches: OptimizerKnobs,
    footers: &'a FooterCache,
) -> Option<PlanStatistics<'a>> {
    switches.order.then(|| PlanStatistics {
        catalog: committed_catalog(dataset, sf),
        footers,
        samples: Some(committed_samples(dataset, sf)),
    })
}

/// The estimate of each join's build in `tree` where `statistics` are given, for the `build`
/// facts' `estimated=`. An error fails the case before the run.
pub(crate) fn build_rows_of(
    tree: &dyn GpuNode,
    statistics: Option<PlanStatistics<'_>>,
    what: &str,
) -> Option<BuildRows> {
    statistics.map(|statistics| {
        optimizer::build_rows(tree, statistics).unwrap_or_else(|e| panic!("{what}: {e}"))
    })
}

/// The observer of a run of `tree`, its loads named by `ordinals`: the filter in flight over
/// `footers` where `filters` is on, the builds alone where only `order` is on, else none.
/// `estimated` gives its `build` facts their estimates. An observer that cannot be made fails the
/// case here, before the run.
pub(crate) fn in_flight_of(
    tree: &dyn GpuNode,
    footers: &FooterCache,
    switches: OptimizerKnobs,
    ordinals: LoaderOrdinals,
    estimated: Option<BuildRows>,
    what: &str,
) -> Option<InFlight> {
    let observer = match (switches.filters, switches.order) {
        (true, _) => InFlight::new(tree, footers, ordinals),
        (false, true) => InFlight::builds_only(tree, ordinals),
        (false, false) => return None,
    }
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    Some(match estimated {
        Some(estimated) => observer.with_estimates(estimated),
        None => observer,
    })
}

/// A hook that runs `inner` and then records into `log` the facts `observe` draws from the
/// emitting node's index, the lane and the batch's rows.
pub(crate) fn logging_hook<'a, B: Backend<Batch: 'a>>(
    log: &'a mut DecisionLog,
    mut inner: Option<OutputHook<'a, B>>,
    mut observe: impl FnMut(usize, usize, usize) -> Vec<Fact> + 'a,
) -> OutputHook<'a, B> {
    Box::new(move |node, lane, batch| {
        if let Some(inner) = inner.as_mut() {
            inner(node, lane, batch)?;
        }
        for fact in observe(node, lane, batch.num_rows()) {
            log.record(fact);
        }
        Ok(())
    })
}

/// The run with `observer` watching it, or with none, whose counts must then be zero.
fn run_hooked(
    ctx: &SessionContext,
    tree: Box<dyn GpuNode>,
    what: &str,
    hook: Option<OutputHook<'_, CpuBackend>>,
    observer: Option<&mut InFlight>,
) -> CpuRun {
    let observed = observer.is_some();
    let observer = observer.map(|o| o as &mut dyn RunObserver<CpuBackend>);
    let report = run_observed::<CpuBackend>(tree.as_ref(), &ctx.task_ctx(), None, hook, observer)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let batches = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    assert_eq!(report.in_flight_bytes, 0, "{what} ended holding batches");
    assert_eq!(
        report.holds, report.releases,
        "{what} held {} batches and released {}",
        report.holds, report.releases
    );
    if !observed {
        observed_nothing(&report).unwrap_or_else(|said| panic!("{what}: {said}"));
    }
    CpuRun {
        tree,
        report,
        batches,
    }
}

/// `Err` where `report` counts an event, a prune or a dropped row group. A run with no observer
/// counts none, so a count that is not zero is one that turned itself on.
pub(crate) fn observed_nothing(report: &RunReport) -> Result<(), String> {
    match report.observed == ObserverCounts::default() {
        true => Ok(()),
        false => Err(format!(
            "the run observed its builds: {:?}",
            report.observed
        )),
    }
}
