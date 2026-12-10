//! The optimizer: a written tree in, a better one or none out, and a decision log saying why.
//!
//! It runs inside planning, on the tree that runs and before `checked` prices it
//! (`planner::pipeline`); an error from it, or from `checked` on its tree, plans the written tree
//! instead and is logged. It never panics. Its switches are `planner::OptimizerKnobs`, off by
//! default. No rule is written yet, so every switch keeps the written tree. The design is
//! `llm-wiki/tasks/optimizer-port-design.md`; the log's text is section 3.4 there.

mod knobs;
mod log;

#[cfg(test)]
mod tests;

use crate::plan::{GpuNode, PlanError};
use crate::planner::OptimizerKnobs;

/// A new tree for `written`, `None` to keep it, or the error that plans `written` instead.
/// No rule is written yet, so it keeps the tree whatever `knobs` say, and writes nothing to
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
}
