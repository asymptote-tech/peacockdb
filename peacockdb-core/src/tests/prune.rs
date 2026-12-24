//! A probe scan pruned in the same run by a run observer, the cases the CPU end-to-end tier and
//! the device rung share: at its join's `BuildDone` the observer answers an
//! `ObserverDecision::Prune` keeping the scan's row groups that can hold one of the join's build
//! keys.
//!
//! The groups kept are the planned mapping's groups that pruning keeps under
//! `key >= min AND key <= max`, the build's key bounds taken from a CPU run of the written plan.
//! The mapping the scan reads is `plan::batch_shape` of them.

use datafusion::arrow::array::{Array, Int64Array, RecordBatch};
use datafusion::arrow::compute::{cast, max, min};
use datafusion::arrow::datatypes::DataType;
use datafusion::execution::context::SessionContext;

use crate::executor::{
    Backend, BuildDone, CpuBackend, ObserverAnswer, ObserverDecision, OutputHook, PlanIndex,
    RunObserver, run_with_hook,
};
use crate::plan::{GpuLoadParquet, GpuNode, NodeRef, as_node_ref, batch_shape};
use crate::test_support::{MODES, Mode, queries_dir_for};
use crate::tests::share::planned;

pub(crate) const TP1_SINGLE: &Mode = &MODES[0];
pub(crate) const TP4_SINGLE: &Mode = &MODES[2];
pub(crate) const TP4_SIZED: &Mode = &MODES[4];

/// A tpcds query, its probe scan's table, and the probe key whose join's build prunes it.
pub(crate) struct PruneCase {
    pub(crate) query: &'static str,
    pub(crate) table: &'static str,
    pub(crate) key: &'static str,
}

pub(crate) const Q13: PruneCase = PruneCase {
    query: "q13",
    table: "store_sales",
    key: "ss_sold_date_sk",
};

pub(crate) const Q85: PruneCase = PruneCase {
    query: "q85",
    table: "web_sales",
    key: "ws_sold_date_sk",
};

/// One case planned at one mode, with the prune its observer answers.
pub(crate) struct Prepared {
    pub(crate) ctx: SessionContext,
    pub(crate) tree: Box<dyn GpuNode>,
    pub(crate) join: usize,
    pub(crate) load: usize,
    pub(crate) kept: Vec<u32>,
    pub(crate) planned: Vec<Vec<Vec<u32>>>,
    /// The mapping the load reads once pruned.
    pub(crate) executed: Vec<Vec<Vec<u32>>>,
    /// The rows of each row group the load can read, by index.
    pub(crate) rows_of_group: Vec<(u32, u64)>,
    /// The compressed bytes of the planned groups the prune drops.
    pub(crate) dropped_bytes: u64,
    /// The written plan's answer on the CPU, from the run that took the key bounds.
    pub(crate) unpruned: Vec<RecordBatch>,
    pub(crate) what: String,
}

impl Prepared {
    /// The observer that prunes this case's load at its join's `BuildDone`.
    pub(crate) fn observer(&self) -> PruneAt {
        PruneAt {
            join: self.join,
            load: self.load,
            kept: self.kept.clone(),
            fired: 0,
        }
    }
}

/// Answers `join`'s `BuildDone` with a prune of `load` to `kept`, and every other with nothing.
pub(crate) struct PruneAt {
    join: usize,
    load: usize,
    kept: Vec<u32>,
    /// How many times it pruned.
    pub(crate) fired: usize,
}

impl<B: Backend> RunObserver<B> for PruneAt {
    fn build_done(
        &mut self,
        event: &BuildDone<'_, B>,
        _ctx: &B::Context,
    ) -> Result<ObserverAnswer, String> {
        if event.join != self.join {
            return Ok(ObserverAnswer::default());
        }
        if !event.loads.iter().any(|(at, _)| *at == self.load) {
            return Err(format!("load {} is not in the event", self.load));
        }
        self.fired += 1;
        Ok(ObserverAnswer {
            decisions: vec![ObserverDecision::Prune {
                load: self.load,
                row_groups: self.kept.clone(),
            }],
            ..ObserverAnswer::default()
        })
    }
}

pub(crate) async fn prepare(case: &PruneCase, mode: &Mode) -> Prepared {
    let what = format!("tpcds/{} at {}", case.query, mode.name);
    let sql = std::fs::read_to_string(queries_dir_for("tpcds").join(format!("{}.sql", case.query)))
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let (ctx, mut trees) = planned("tpcds", &[&sql], mode).await;
    let tree = trees.remove(0);
    let index = PlanIndex::build(tree.as_ref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let (load_at, load) = load_of(&index, case.table, &what);
    let (join_at, build_child, build_key) = join_of(&index, load_at, case.key, &what);
    let ((low, high), unpruned) =
        run_reading_the_build(&ctx, tree.as_ref(), build_child, build_key, &what);
    let kept = kept_groups(load, case, low, high, &what).await;
    let executed = batch_shape(
        &load.partition_groups,
        &load.survivors,
        load.batching,
        &kept,
    )
    .unwrap_or_else(|e| panic!("{what}: {e}"));
    let dropped_bytes = load
        .survivors
        .iter()
        .filter(|group| !kept.contains(&group.index))
        .map(|group| group.compressed_bytes)
        .sum();
    Prepared {
        join: join_at,
        load: load_at,
        kept,
        planned: load.partition_groups.clone(),
        executed,
        rows_of_group: load.survivors.iter().map(|g| (g.index, g.rows)).collect(),
        dropped_bytes,
        unpruned,
        what,
        ctx,
        tree,
    }
}

/// The one load of `table`, by its pre-order index.
fn load_of<'a>(index: &PlanIndex<'a>, table: &str, what: &str) -> (usize, &'a GpuLoadParquet) {
    let loads: Vec<(usize, &GpuLoadParquet)> = index
        .nodes
        .iter()
        .enumerate()
        .filter_map(|(at, indexed)| match as_node_ref(indexed.node) {
            NodeRef::LoadParquet(load) if load.table == table => Some((at, load)),
            _ => None,
        })
        .collect();
    let [one] = loads.as_slice() else {
        panic!("{what}: {} loads of {table}", loads.len());
    };
    *one
}

/// The hash join holding `load` in its probe region whose probe key is named `key`: its index,
/// its build child's index, and the build key's ordinal in that child's output.
fn join_of(index: &PlanIndex<'_>, load: usize, key: &str, what: &str) -> (usize, usize, usize) {
    let found: Vec<(usize, usize, usize)> = index
        .shape
        .joins
        .iter()
        .filter(|shape| shape.probe.contains(&load))
        .filter_map(|shape| {
            let NodeRef::Join(join) = as_node_ref(index.nodes[shape.node].node) else {
                return None;
            };
            let probe = index.nodes[shape.node].node.children()[1];
            let fields = &probe.kind().schema()?.fields;
            let (build_key, _) = join
                .keys
                .iter()
                .find(|(_, probe_key)| fields.field(*probe_key as usize).name() == key)?;
            Some((
                shape.node,
                index.nodes[shape.node].children[0],
                *build_key as usize,
            ))
        })
        .collect();
    let [one] = found.as_slice() else {
        panic!("{what}: {} joins probe {key}", found.len());
    };
    *one
}

/// The written plan run on the CPU: the least and greatest build key over every lane of the
/// build child, and the answer.
fn run_reading_the_build(
    ctx: &SessionContext,
    tree: &dyn GpuNode,
    build_child: usize,
    build_key: usize,
    what: &str,
) -> ((i64, i64), Vec<RecordBatch>) {
    let mut keys: Vec<Int64Array> = Vec::new();
    let hook: OutputHook<'_, CpuBackend> = Box::new(|node, _, batch| {
        if node == build_child {
            let column = cast(batch.record_batch().column(build_key), &DataType::Int64)
                .map_err(|e| e.to_string())?;
            let column = column
                .as_any()
                .downcast_ref::<Int64Array>()
                .expect("cast to Int64")
                .clone();
            keys.push(column);
        }
        Ok(())
    });
    let report = run_with_hook::<CpuBackend>(tree, &ctx.task_ctx(), None, Some(hook))
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    let low = keys.iter().filter_map(|k| min(k)).min();
    let high = keys.iter().filter_map(|k| max(k)).max();
    let (Some(low), Some(high)) = (low, high) else {
        panic!("{what}: the build holds no key");
    };
    let answer = report
        .batches
        .iter()
        .map(|batch| batch.record_batch().clone())
        .collect();
    ((low, high), answer)
}

/// The planned mapping's groups that pruning keeps for a scan of `table` carrying
/// `key >= low AND key <= high`: the survivors of that scan as the planner reads them, which
/// is `surviving_row_groups` over its `ParquetExec`.
async fn kept_groups(
    load: &GpuLoadParquet,
    case: &PruneCase,
    low: i64,
    high: i64,
    what: &str,
) -> Vec<u32> {
    let sql = format!(
        "SELECT {key} FROM {table} WHERE {key} >= {low} AND {key} <= {high}",
        key = case.key,
        table = case.table
    );
    let (_ctx, trees) = planned("tpcds", &[&sql], TP1_SINGLE).await;
    let index = PlanIndex::build(trees[0].as_ref()).unwrap_or_else(|e| panic!("{what}: {e}"));
    let (_, bounded) = load_of(&index, case.table, what);
    let survivors: Vec<u32> = bounded.survivors.iter().map(|g| g.index).collect();
    let mut kept: Vec<u32> = load
        .partition_groups
        .iter()
        .flatten()
        .flatten()
        .copied()
        .filter(|group| survivors.contains(group))
        .collect();
    kept.sort_unstable();
    assert!(!kept.is_empty(), "{what}: no row group holds a build key");
    kept
}

/// Per lane, the rows of each batch the executed mapping makes.
pub(crate) fn rows_executed(prepared: &Prepared) -> Vec<Vec<u64>> {
    let rows = |group: &u32| {
        prepared
            .rows_of_group
            .iter()
            .find(|(index, _)| index == group)
            .map(|(_, rows)| *rows)
            .expect("a group the mapping reads was measured")
    };
    prepared
        .executed
        .iter()
        .map(|lane| {
            lane.iter()
                .map(|batch| batch.iter().map(rows).sum())
                .collect()
        })
        .collect()
}
