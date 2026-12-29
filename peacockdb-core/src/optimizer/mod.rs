//! The optimizer: a written tree in, a better one or none out, and a decision log saying why.
//!
//! It runs inside planning, on the tree that runs and before `checked` prices it
//! (`planner::pipeline`); an error from it, or from sizing or checking its tree, plans the written
//! tree instead and is logged. It never panics. Its switches are `planner::OptimizerKnobs`, off by
//! default. `order` orders each join cluster by DPhyp and rebuilds it over GpuNodes (`order`), and
//! `filters` acts in the run, through the observer [`InFlight`], which the run's caller makes.
//! Design: `llm-wiki/tasks/optimizer-port-design.md`; the log's text is its section 3.4.
//! [`Estimator`] is the rules' cardinality and cost (`llm-wiki/architecture.md`, *The cardinality
//! estimate*); `order` plans by it.

mod cluster;
mod estimate;
mod filters;
mod indexed;
mod knobs;
mod log;
mod order;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use datafusion::arrow::datatypes::FieldRef;
use datafusion::common::JoinType;

use crate::executor::{ObserverCounts, PlanIndex};
use crate::plan::{Expr, GpuNode, JoinSide, PlanError};
use crate::planner::{OptimizerKnobs, PlanStatistics};
use crate::stats::FooterCache;

/// A new tree for `written`, `None` to keep it, or the error that plans `written` instead. With
/// `order` on it orders each join cluster at the mode's `lanes`, guards the whole plan, records
/// its facts, and needs `statistics`; with `order` off it reads nothing and writes nothing to
/// `log` past the header the log was opened with.
pub(crate) fn optimize(
    written: &dyn GpuNode,
    knobs: OptimizerKnobs,
    lanes: usize,
    statistics: Option<PlanStatistics<'_>>,
    log: &mut DecisionLog,
) -> Result<Option<Ordered>, PlanError> {
    match (knobs.order, statistics) {
        (false, _) => Ok(None),
        (true, None) => Err(PlanError::Invalid(
            "`order` reads the dataset's statistics, and none were given".to_string(),
        )),
        (true, Some(statistics)) => order::optimize(written, lanes, statistics, log),
    }
}

/// The optimizer's tree, its loads named by the seed loads they copy (its carried ordinals), and
/// whether the guard prices it over the written plan.
#[derive(Debug)]
pub(crate) struct Ordered {
    pub(crate) tree: Box<dyn GpuNode>,
    pub(crate) ordinals: LoaderOrdinals,
    pub(crate) dearer: bool,
}

/// Per join of a tree, by its index in the plan, the whole rows of its build side's estimate.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct BuildRows(BTreeMap<usize, u64>);

/// The estimate of each join's build in `tree`, the tree that runs, for the `build` facts'
/// `estimated=`. The run's caller calls it, since it holds the statistics.
#[cfg_attr(not(feature = "test-support"), allow(dead_code))] // callers: the corpus's opt cells
pub(crate) fn build_rows(
    tree: &dyn GpuNode,
    statistics: PlanStatistics<'_>,
) -> Result<BuildRows, PlanError> {
    order::build_rows(tree, statistics)
}

/// What one query's order has asked of the footer cache and the estimator, and the bounds it is
/// held to (design section 6). `None` bounds hold it to none.
pub(crate) struct PlanningCounts<'a> {
    footers: &'a FooterCache,
    /// The cache's reads, decodes and hits together, when this was made.
    start: u64,
    /// `Estimator::new` calls and `equi_join` calls.
    estimates: u64,
    bounds: Option<PlanningBounds>,
}

/// The most footer reads and estimator calls one query's order may make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlanningBounds {
    pub(crate) footers: u64,
    pub(crate) estimates: u64,
}

impl<'a> PlanningCounts<'a> {
    pub(crate) fn new(footers: &'a FooterCache, bounds: Option<PlanningBounds>) -> Self {
        order::counts(footers, bounds)
    }

    /// The reads asked of the footer cache since this was made.
    pub(crate) fn footer_reads(&self) -> u64 {
        order::footer_reads(self)
    }

    /// `PlanError::Unsupported` naming the first count over its bound.
    pub(crate) fn check(&self) -> Result<(), PlanError> {
        order::check(self)
    }
}

/// Every join cluster of `tree`, outermost first, those inside a cluster's relations included
/// (design sections 3.1 and 4.4). A cluster of more than 64 relations is
/// `PlanError::Unsupported`.
pub(crate) fn clusters(tree: &dyn GpuNode) -> Result<Clusters, PlanError> {
    cluster::found(tree)
}

/// The join clusters of one tree, in id order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Clusters {
    pub(crate) clusters: Vec<Cluster>,
}

/// A maximal tree of joins whose order may move, as the plan has it. Each node is named by its
/// index in a preorder walk of the tree, children left to right, as [`Estimator::at`] reads it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cluster {
    /// The n of `MJ<n>`, from 1 in the order the finder finds the clusters.
    pub(crate) id: usize,
    /// The cluster root: its topmost join.
    pub(crate) root: usize,
    /// Its joins, cross joins included.
    pub(crate) joins: Vec<usize>,
    /// Depth first, the build side first.
    pub(crate) relations: Vec<Relation>,
    pub(crate) edges: Vec<Edge>,
    /// Each output column of the root, lifted.
    pub(crate) output: Vec<RelColumn>,
    /// The columns a null-key filter the finder read through tested.
    #[allow(dead_code)] // caller: order-on's merge of the null-key tests
    pub(crate) nullable_keys: BTreeSet<RelColumn>,
    /// The mask of the relations a one-row cross join took in.
    pub(crate) one_row_relations: u64,
    /// The order the plan has.
    pub(crate) written: Tree,
    /// Rule R's first lack; `Some` pins the cluster to its written order.
    pub(crate) lack: Option<Lack>,
    /// With samples: whether the condition fired.
    pub(crate) condition: Option<bool>,
    /// A node above reads the cluster root's hash.
    pub(crate) hash_read_above: bool,
    /// `Lack::Set`s asked and not counted, in ask order.
    pub(crate) asked: Vec<Lack>,
    /// Set by the order; `None` until it runs.
    pub(crate) chosen: Option<Chosen>,
    /// Each `GpuFilter` under the relations, in relation order and then in preorder: its input's
    /// index, and the columns its predicate names in ascending order. Rule R's step 2 reads it.
    filters: Vec<(usize, Vec<u32>)>,
}

/// The tree the order chose for a cluster, and DPhyp's pairs, `None` at the budget order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Chosen {
    /// Oriented, build first; the written order where the cluster is walled.
    pub(crate) tree: Tree,
    pub(crate) pairs: Option<u64>,
}

/// What the order did with a cluster: walled by a lack, its order changed, or kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Reordered,
    Kept,
    Walled,
}

impl Cluster {
    /// Rule R's step 3 over the sets the order asked: those not counted are listed, and where
    /// steps 1 and 2 found no lack, the first unknown one is the cluster's lack.
    pub(crate) fn asked_by(&mut self, asks: &[Ask]) {
        cluster::asked_by(self, asks)
    }

    /// `None` until the order has run.
    pub(crate) fn verdict(&self) -> Option<Verdict> {
        self.chosen
            .as_ref()
            .map(|chosen| match (&self.lack, chosen.tree == self.written) {
                (Some(_), _) => Verdict::Walled,
                (None, false) => Verdict::Reordered,
                (None, true) => Verdict::Kept,
            })
    }
}

/// A subtree the cluster does not enter: its root's index, its lowest loader ordinal, `None`
/// where it holds no load, and its name as stage F prints it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Relation {
    pub(crate) root: usize,
    pub(crate) ordinal: Option<usize>,
    pub(crate) name: String,
}

/// Output `ordinal` of the relation at `relation` in the cluster's relations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct RelColumn {
    pub(crate) relation: usize,
    pub(crate) ordinal: u32,
}

/// A predicate between two sets of relations, as masks over the cluster's relations. In a cluster
/// of inner joins it has keys or a residual; with a non-inner join it is one join's whole
/// predicate, its masks the join's TES.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Edge {
    /// The logical left.
    pub(crate) left: u64,
    pub(crate) right: u64,
    /// The left column first.
    pub(crate) keys: Vec<(RelColumn, RelColumn)>,
    pub(crate) null_equals_null: bool,
    pub(crate) residual: Option<Residual>,
    /// The logical type: a `Right…` join is its `Left…` mirror.
    pub(crate) kind: JoinType,
    /// The plan built the logical left.
    pub(crate) builds_left: bool,
}

/// A join's residual: its `filter` unchanged, and per entry of its `filter_columns` the relation
/// column that column lifts to and its plan side.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Residual {
    pub(crate) filter: Expr,
    pub(crate) columns: Vec<(RelColumn, JoinSide)>,
}

impl Residual {
    /// The relation columns the filter reads, in the order it reads them, each time it reads one
    /// (`multijoin.py`, `sided_columns`).
    pub(crate) fn read_order(&self) -> Vec<RelColumn> {
        cluster::read_order(self)
    }
}

/// A join order over a cluster's relations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Tree {
    /// The index in the cluster's relations.
    Relation(usize),
    /// The build first.
    Join(Box<Tree>, Box<Tree>),
}

/// A statistic a cluster's order needs and the sidecar lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Lack {
    Column { table: String, column: String },
    Set { table: String, columns: Vec<String> },
}

impl Clusters {
    /// Rule R's steps 1 and 2 over `planned` (design section 3.5): each cluster whose key or
    /// filter column lacks its NDV is pinned, naming the first.
    pub(crate) fn pin(&mut self, planned: &Estimator<'_>) {
        cluster::pin(self, planned)
    }

    /// Condition 1 (design section 4.3): whether a relation root's default marks differ between
    /// `planned`, with samples, and `bare`, without.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))] // caller: the parity renderer
    pub(crate) fn condition(&mut self, planned: &Estimator<'_>, bare: &Estimator<'_>) {
        cluster::condition(self, planned, bare)
    }

    /// One block per cluster, in id order, as stage F's `.ordered.txt` prints it, less its
    /// `asked` line.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))] // caller: the parity renderer
    pub(crate) fn text(&self) -> String {
        cluster::text(self)
    }

    /// Every cluster, found in `seed`, ordered on `planned` at the mode's `lanes`: DPhyp,
    /// orientation and rule R's step 3 set each chosen tree. `counts` is checked after each.
    pub(crate) fn order(
        &mut self,
        seed: &dyn GpuNode,
        planned: &Estimator<'_>,
        lanes: usize,
        counts: &mut PlanningCounts<'_>,
    ) -> Result<(), PlanError> {
        order::order(self, seed, planned, lanes, counts)
    }

    /// One block per cluster, in id order, as stage O's `.ordered.txt` prints it: the verdict,
    /// the `asked` line and the chosen order.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))] // caller: the parity renderer
    pub(crate) fn ordered_text(&self) -> String {
        cluster::ordered_text(self)
    }
}

/// The edges a join of the sets `left` and `right` applies, those with one side within each, or
/// `None` where there is none.
pub(crate) fn joining(edges: &[Edge], left: u64, right: u64) -> Option<Vec<&Edge>> {
    cluster::joining(edges, left, right)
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

    /// `asked cluster=MJ<cluster> table=<t> columns=<a>,<b>,…`: a set of `table`'s columns, in
    /// schema order, the estimator asked for and the sidecar lacks, under the cluster's id.
    pub(crate) fn asked(cluster: usize, table: &str, columns: &[&str]) -> Self {
        log::asked(cluster, table, columns)
    }

    /// `cluster id=MJ<n> relations=<ordinals> lacks=<lack|->`: the relation ordinals in relation
    /// order, and a pinned cluster's first lack. Once ordered, then `verdict=<verdict>
    /// order=<tree> pairs=<n|over>`: the chosen tree over relation ordinals, and DPhyp's pairs,
    /// `over` at the budget order.
    pub(crate) fn cluster(cluster: &Cluster) -> Self {
        log::cluster(cluster)
    }

    /// The fact with `key=value` after its other fields.
    pub(crate) fn with(self, key: &str, value: &str) -> Self {
        log::with(self, key, value)
    }

    /// `build loaders=<ordinals|-> keys=<names|-> estimated=<n> rows=<n> outside_started=<yes|no>`:
    /// one `BuildDone`. It names its build side's loaders and key columns, the whole rows of the
    /// build's estimate where `order` gave one, and its rows over every lane. `outside_started`
    /// says whether a node outside the builds had made a call.
    pub(crate) fn build(
        loaders: &[usize],
        keys: &[String],
        estimated: Option<u64>,
        rows: u64,
        outside_started: bool,
    ) -> Self {
        log::build(loaders, keys, estimated, rows, outside_started)
    }

    /// `guard verdict=<ordered|written> written=<n> ordered=<n>`: the two plans' C_out, and
    /// `written` where the ordered one is dearer.
    pub(crate) fn guard(dearer: bool, written: u64, ordered: u64) -> Self {
        log::guard(dearer, written, ordered)
    }

    /// `budget footers=<n> estimates=<n>`: what the order asked of the footer cache and of the
    /// estimator.
    pub(crate) fn budget(footers: u64, estimates: u64) -> Self {
        log::budget(footers, estimates)
    }

    /// `refused plan=written`: the budget refuses the written tree, and the ordered one runs.
    pub(crate) fn refused() -> Self {
        log::refused()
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
    /// The `estimated=` of each join's `build` fact, where `order` gave them.
    estimated: Option<BuildRows>,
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

    /// The observer of `tree` with no candidate: it reads no footer and prunes nothing, and
    /// writes the `build` and `scan` facts, as stage O's run records them.
    pub(crate) fn builds_only(
        tree: &dyn GpuNode,
        ordinals: LoaderOrdinals,
    ) -> Result<Self, String> {
        filters::builds_only(tree, ordinals)
    }

    /// The observer, its `build` facts carrying `estimated`'s figures.
    pub(crate) fn with_estimates(self, estimated: BuildRows) -> Self {
        InFlight {
            estimated: Some(estimated),
            ..self
        }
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

/// `x` to a whole number, a half away from zero: the one rounding every estimate and cost is
/// compared by (design 3.4).
pub(crate) fn whole(x: f64) -> f64 {
    x.round()
}

/// What an [`Estimator`] reads beside the tree: the dataset's statistics, with or without its
/// samples, which are two estimators.
#[derive(Clone, Copy)]
pub(crate) struct Inputs<'a> {
    pub(crate) statistics: PlanStatistics<'a>,
}

/// Every node of one tree estimated in two passes, the first finding the equi-join edges between
/// base columns so that the second counts keys of one class once; and what later estimates of
/// other shapes over the same scans read: the classes, the lookups and the samples.
pub(crate) struct Estimator<'a> {
    lookups: estimate::Lookups<'a>,
    classes: estimate::Classes,
    estimates: Vec<Estimate>,
    /// Each join C_out prices, by preorder place, with its output's fields.
    joins: Vec<(usize, Vec<FieldRef>)>,
    /// While on, each set rule 3 is asked for, the first resolution kept, in the order asked.
    asks: RefCell<Option<Vec<Ask>>>,
}

/// One node's rows and columns, and the predicates at and below it held at a default selectivity.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Estimate {
    /// Never rounded here: a caller rounds with [`whole`] where it compares.
    pub(crate) rows: f64,
    /// One per output column, and more than the schema has where the node is an unload, which
    /// carries its input's, or a scan of no column, which carries one for its rows.
    pub(crate) columns: Vec<Column>,
    /// The default mark: each predicate's text as the plan prints it, columns named as the
    /// node's input names them; without repeats, children's first.
    pub(crate) marks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Column {
    /// The base column this one is, where it is one.
    pub(crate) lineage: Option<Arc<Lineage>>,
    pub(crate) ndv: f64,
    pub(crate) null_share: f64,
    /// What it carries up from its base, which a filter above reads; kept past an aggregate's
    /// key, which is no base column there.
    pub(crate) figures: Option<Arc<Figures>>,
    /// The base column a scan read without an NDV: a statistic rule R needs and lacks.
    pub(crate) lacking: Option<Arc<Lineage>>,
}

/// A column of a loader's file, by its table and its path there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Lineage {
    pub(crate) file: String,
    pub(crate) table: String,
    pub(crate) column: String,
}

/// A base column's footer over the row groups its scan reads, and its sidecar's mean length.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Figures {
    /// `None` where a group records no NULL count.
    pub(crate) nulls: Option<u64>,
    /// `None` where a group with a non-NULL row has no statistics or no bounds.
    pub(crate) least: Option<Bound>,
    pub(crate) greatest: Option<Bound>,
    pub(crate) mean_length: Option<f64>,
}

/// A bound or a literal as the estimate compares it: a number on the line (a date as its day
/// ordinal), a string, or something with no order the estimate reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Bound {
    Number(f64),
    Text(String),
    Unordered,
}

/// An equi-join's inner rows, the share of each side's rows that find a match, and both sides
/// with each key's NDV cut to the values they share.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct EquiJoin {
    pub(crate) rows: f64,
    pub(crate) build_matched: f64,
    pub(crate) probe_matched: f64,
    pub(crate) build: Estimate,
    pub(crate) probe: Estimate,
}

/// How rule 3 answers a set of one table's columns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Resolution {
    /// The sidecar counts it.
    Counted(u64),
    /// It holds a key: the table's rows less the most NULLs among its columns.
    Key(f64),
    /// The product of its columns' NDVs is within that, and stands.
    Bounded,
    /// Nothing answers it: a wall.
    Unknown,
}

/// A set rule 3 was asked for, its columns in the file's schema order.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ask {
    pub(crate) table: String,
    pub(crate) columns: Vec<String>,
    pub(crate) resolution: Resolution,
}

impl<'a> Estimator<'a> {
    /// `tree` estimated. A node kind only fused plans hold, or a footer that cannot be read, is an
    /// error; a table or column the catalog lacks is not, its columns being lacking.
    pub(crate) fn new(tree: &dyn GpuNode, inputs: Inputs<'a>) -> Result<Self, PlanError> {
        estimate::estimator(tree, inputs)
    }

    /// The estimate of the node at `at` in a preorder walk of the tree, children left to right.
    pub(crate) fn at(&self, at: usize) -> &Estimate {
        &self.estimates[at]
    }

    /// Every node's estimate, in the order [`Self::at`] reads them.
    #[cfg_attr(not(test), allow(dead_code))] // callers: the estimator's tests
    pub(crate) fn estimates(&self) -> &[Estimate] {
        &self.estimates
    }

    /// `build` joined to `probe` on the `(build ordinal, probe ordinal)` key `pairs`, a residual
    /// keeping `residual` of the matches.
    pub(crate) fn equi_join(
        &self,
        build: &Estimate,
        probe: &Estimate,
        pairs: &[(usize, usize)],
        residual: f64,
    ) -> EquiJoin {
        estimate::equi_join(self, build, probe, pairs, residual)
    }

    /// A join's rows by its type, from its inner rows and the share of each side's rows that find
    /// a match, and the columns of its own output before any projection.
    pub(crate) fn typed(
        join_type: JoinType,
        build: &Estimate,
        probe: &Estimate,
        inner: f64,
        build_matched: f64,
        probe_matched: f64,
    ) -> (f64, Vec<Column>) {
        estimate::typed(join_type, build, probe, inner, build_matched, probe_matched)
    }

    /// An estimate of `rows` whose columns hold no more values than it has rows; a `None` column is
    /// a new one of `rows` values.
    pub(crate) fn shaped(rows: f64, columns: Vec<Option<Column>>) -> Estimate {
        estimate::shaped(rows, columns)
    }

    /// Bytes per row of an output of `fields` whose columns are `columns`, paired up to the
    /// shorter. A type without a width is `PlanError::Unsupported`.
    pub(crate) fn row_width(fields: &[FieldRef], columns: &[Column]) -> Result<f64, PlanError> {
        estimate::row_width(fields, columns)
    }

    /// C_out of the tree estimated: every hash, nested-loop and cross join's whole rows times its
    /// width, each to whole bytes, summed. A join output of a type without a width is
    /// `PlanError::Unsupported`.
    pub(crate) fn join_bytes(&self) -> Result<u64, PlanError> {
        estimate::join_bytes(self)
    }

    /// The NDV of `side`'s columns at `keys` taken together: keys of one class once, a set of one
    /// table's by rule 3, else the product capped by its rows (rules 2 to 4).
    #[cfg_attr(not(test), allow(dead_code))] // callers: the estimator's tests
    pub(crate) fn key_ndv(&self, side: &Estimate, keys: &[usize]) -> f64 {
        estimate::key_ndv(self, side, keys)
    }

    /// Rule 3 on a set of `table`'s columns a scan of the tree reads; not recorded.
    #[cfg_attr(not(test), allow(dead_code))] // callers: the estimator's tests
    pub(crate) fn resolution(&self, table: &str, columns: &[&str]) -> Resolution {
        estimate::resolution(self, table, columns)
    }

    /// Starts recording the sets rule 3 is asked for.
    pub(crate) fn record_asks(&self) {
        *self.asks.borrow_mut() = Some(Vec::new())
    }

    /// The sets asked since [`Self::record_asks`], each once with its first resolution, in the
    /// order first asked; and stops recording.
    pub(crate) fn asks(&self) -> Vec<Ask> {
        self.asks.borrow_mut().take().unwrap_or_default()
    }
}
