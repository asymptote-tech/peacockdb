//! The optimizer: a written tree in, a better one or none out, and a decision log saying why.
//!
//! It runs inside planning, on the tree that runs and before `checked` prices it
//! (`planner::pipeline`); an error from it, or from `checked` on its tree, plans the written tree
//! instead and is logged. It never panics. Its switches are `planner::OptimizerKnobs`, off by
//! default. No rule changes the tree yet, so every switch keeps the written tree. `filters` acts
//! in the run, through the observer [`InFlight`], which the run's caller makes. The design is
//! `llm-wiki/tasks/optimizer-port-design.md`; the log's text is section 3.4 there.

mod filters;
mod knobs;
mod log;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::executor::{ObserverCounts, PlanIndex};
use crate::plan::{GpuNode, PlanError};
use crate::planner::OptimizerKnobs;
use crate::stats::FooterCache;

/// A new tree for `written`, `None` to keep it, or the error that plans `written` instead.
/// No rule changes the tree yet, so it keeps the tree whatever `knobs` say. It writes nothing to
/// `log` past the header the log was opened with.
pub(crate) fn optimize(
    _written: &dyn GpuNode,
    _knobs: OptimizerKnobs,
    _log: &mut DecisionLog,
) -> Result<Option<Box<dyn GpuNode>>, PlanError> {
    Ok(None)
}

/// The facts the rules record while the run goes, from each batch a node emits: its index in
/// the plan, the lane and the batch's rows. The run records them into the log planning
/// returned. No rule records any yet.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // caller: the corpus's opt cells
pub(crate) fn run_facts(_node: usize, _lane: usize, _rows: usize) -> Vec<Fact> {
    Vec::new()
}

/// `Err` naming what `knobs` lack: `probe_first` reads what `order` and `filters` make, so it is
/// refused without them.
pub(crate) fn check_knobs(knobs: OptimizerKnobs) -> Result<(), PlanError> {
    knobs::check(knobs)
}

/// The switches a comma-separated list names, `filters,order` as `PCK_OPT_KNOBS` spells it. An
/// unknown, empty or repeated name is refused.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // caller: the corpus's dark run
pub(crate) fn knobs_named(list: &str) -> Result<OptimizerKnobs, String> {
    knobs::named(list)
}

/// One optimized run's decisions, as text the same on every backend. The header names the
/// switches that were on; each fact is a line `<kind> key=value …`, kept in the order the text
/// prints them — by kind, then by the scan's loader ordinal, then by the line — never in the
/// order they were made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DecisionLog {
    rules: Vec<String>,
    facts: Vec<Fact>,
}

/// One line of a [`DecisionLog`] past its header. A scan is named by a `scan=` field holding its
/// loader ordinal, and a number is a rounded integer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fact {
    kind: String,
    fields: Vec<(String, String)>,
}

// The CLI plans through `planner::plan`, which drops the log; its readers are the corpus's opt
// cells until `gpu-session` gives the CLI its flags.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
impl DecisionLog {
    /// A log holding only its header: the switches `knobs` turn on.
    pub(crate) fn new(knobs: OptimizerKnobs) -> Self {
        log::opened(knobs)
    }

    /// `fact`, at its place in the text's order.
    pub(crate) fn record(&mut self, fact: Fact) {
        log::record(self, fact)
    }

    /// `fallback error=<variant>`: the written tree was planned because of `error`.
    pub(crate) fn record_fallback(&mut self, error: &PlanError) {
        log::record_fallback(self, error)
    }

    /// The switches the header names, in its order.
    pub(crate) fn rules(&self) -> &[String] {
        &self.rules
    }

    pub(crate) fn text(&self) -> String {
        log::text(self)
    }

    /// A text [`Self::text`] wrote, read back; `Err` names the first line it could not have.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        log::parse(text)
    }

    /// The sets the `asked` lines name, each as its table and columns; `Err` names a line that
    /// lacks either or names one column.
    pub(crate) fn asked(&self) -> Result<Vec<(String, Vec<String>)>, String> {
        log::asked_sets(self)
    }
}

#[cfg_attr(not(feature = "test-support"), allow(dead_code))]
impl Fact {
    #[allow(dead_code)] // callers: the rules, which later tasks write
    pub(crate) fn new(kind: &str) -> Self {
        log::fact(kind)
    }

    /// `asked cluster=<its lowest ordinal> table=<t> columns=<a>,<b>,…`: a set of `table`'s
    /// columns, in schema order, the estimator asked for and the sidecar lacks.
    #[allow(dead_code)] // callers: the estimator, which a later task writes
    pub(crate) fn asked(cluster: usize, table: &str, columns: &[&str]) -> Self {
        log::asked(cluster, table, columns)
    }

    /// The fact with `key=value` after its other fields.
    pub(crate) fn with(self, key: &str, value: &str) -> Self {
        log::with(self, key, value)
    }

    /// `build loaders=<ordinals|-> keys=<names|-> rows=<n> outside_started=<yes|no>`: one
    /// `BuildDone`. It names its build side's loaders and key columns and its rows over every
    /// lane. `outside_started` says whether a node outside the builds had made a call.
    pub(crate) fn build(
        loaders: &[usize],
        keys: &[String],
        rows: u64,
        outside_started: bool,
    ) -> Self {
        log::build(loaders, keys, rows, outside_started)
    }

    /// `scan scan=<ordinal> build=<ordinals|-> started=<yes|no> reached=<yes|no>`, and
    /// `survivors=<groups|->` where a candidate of the build reached the load.
    pub(crate) fn scan(
        scan: usize,
        build: &[usize],
        started: bool,
        survivors: Option<&[u32]>,
    ) -> Self {
        log::scan(scan, build, started, survivors)
    }

    /// `fired filters=<n> pruned=<n>`: the candidates applied and the prunes decided in one run.
    pub(crate) fn fired(filters: usize, pruned: usize) -> Self {
        log::fired(filters, pruned)
    }
}

/// The filter in flight's observer over one run of one tree (`filters`). Its candidates are
/// listed before the run. Per `BuildDone` it decides its prunes and writes its facts. It reads
/// every footer when it is made, so no footer is read in the run.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
pub(crate) struct InFlight {
    candidates: Vec<filters::Candidate>,
    /// Per join of any kind, its build side as its `build` fact names it.
    builds: BTreeMap<usize, filters::BuildSide>,
    ordinals: LoaderOrdinals,
    /// Per load a candidate reaches, its planned row groups less those this observer pruned.
    held: BTreeMap<usize, Vec<u32>>,
    /// The `BuildDone`s answered, each with its `build` fact.
    answered: usize,
    applied: usize,
    pruned: usize,
    facts: Vec<Fact>,
}

#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
impl InFlight {
    /// The observer of `tree`, its loads named by `ordinals`. A footer that does not read, or a
    /// load with no ordinal, is an `Err`, which fails the case before the run.
    pub(crate) fn new(
        tree: &dyn GpuNode,
        footers: &FooterCache,
        ordinals: LoaderOrdinals,
    ) -> Result<Self, String> {
        filters::observer(tree, footers, ordinals)
    }

    /// The facts of every `BuildDone` so far, and the run's `fired` fact.
    pub(crate) fn facts(&self) -> Vec<Fact> {
        let fired = Fact::fired(self.applied, self.pruned);
        self.facts.iter().cloned().chain([fired]).collect()
    }

    /// Per load a candidate reaches, its planned row groups less those this observer pruned.
    #[cfg_attr(not(all(test, feature = "gpu")), allow(dead_code))] // callers: the device tests
    pub(crate) fn held(&self) -> &BTreeMap<usize, Vec<u32>> {
        &self.held
    }

    /// `Err` where the facts disagree with the run's `counts`: a `build` fact per `BuildDone`,
    /// and the `pruned` count the driver's prunes.
    pub(crate) fn agrees(&self, counts: &ObserverCounts) -> Result<(), String> {
        let facts = (self.answered, self.pruned);
        match facts == (counts.build_dones, counts.prunes) {
            true => Ok(()),
            false => Err(format!(
                "the facts hold {} builds and {} prunes, and the run counts {counts:?}",
                facts.0, facts.1
            )),
        }
    }
}

/// Each load's loader ordinal, by its index in the plan: its number in the decision log.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoaderOrdinals(BTreeMap<usize, usize>);

#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
impl LoaderOrdinals {
    /// The written plan's: each load's rank among the plan's loads in pre-order, the order its
    /// plan text prints them.
    pub(crate) fn written(index: &PlanIndex<'_>) -> Self {
        filters::written_ordinals(index)
    }

    pub(crate) fn of(&self, load: usize) -> Option<usize> {
        self.0.get(&load).copied()
    }
}
