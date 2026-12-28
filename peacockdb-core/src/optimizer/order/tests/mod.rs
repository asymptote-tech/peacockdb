//! The order's tests over trees built here and toy datasets: the engine's own cases, the
//! prototype's ordering and disassembly cases ported with their values, the conflicts' answers
//! over every admitted order, and each shape's answer under a new order.

mod conflicts;
mod disassembly;
mod engine;
mod join_order;
mod one_row;
mod shapes;

use std::sync::Arc;

use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::JoinType;
use datafusion::prelude::SessionContext;

use super::optimize::ordered;
use super::rebuild::rebuilt;
use crate::executor::{CpuBackend, run_observed};
use crate::optimizer::indexed::Indexed;
use crate::optimizer::tests::toy::{Table, Toy, fields_of, fields_schema, hash_join, ints, unload};
use crate::optimizer::{Chosen, Clusters, DecisionLog, Edge, Ordered, PlanningBounds, Tree};
use crate::optimizer::{clusters, joining};
use crate::plan::{Batching, GpuEmitPartitions, GpuHashJoin, GpuLoadParquet, GpuNode, PlanError};
use crate::plan::{RowGroupMeta, ScanMetadata, Schema, rebuild};
use crate::planner::OptimizerKnobs;
use crate::test_support::batches_to_sorted_str;

pub(crate) const ORDER: OptimizerKnobs = OptimizerKnobs {
    filters: false,
    order: true,
    probe_first: false,
    replan: false,
};

/// No bound a toy reaches.
pub(crate) const UNBOUNDED: PlanningBounds = PlanningBounds {
    footers: u64::MAX,
    estimates: u64::MAX,
};

/// A table of Int64 columns, each `rows` values cycling through `0..ndv`.
pub(crate) fn keyed(name: &'static str, columns: &[&'static str], rows: i64, ndv: i64) -> Table {
    let columns = (columns.iter())
        .map(|column| (*column, ints((0..rows).map(|v| v % ndv))))
        .collect();
    (name, columns, rows as usize)
}

/// The prototype's `STAR`: dates (10 keys) joined to sales (100 rows) and then to spread (30
/// rows), each on the date key.
pub(crate) fn star(name: &str) -> (Toy, Box<dyn GpuNode>) {
    let toy = Toy::new(
        name,
        vec![
            keyed("dates", &["dk"], 10, 10),
            keyed("sales", &["sk"], 100, 10),
            keyed("spread", &["pk"], 30, 10),
        ],
        &[],
    );
    let lower = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("dates", &["dk"]),
        toy.scan("sales", &["sk"]),
        None,
    );
    let top = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        lower,
        toy.scan("spread", &["pk"]),
        Some(vec![0, 1]),
    );
    (toy, unload(top))
}

/// `tree` ordered at `lanes` within `bounds` over `toy`'s statistics, and the log it wrote.
pub(crate) fn logged(
    toy: &Toy,
    tree: &dyn GpuNode,
    lanes: usize,
    bounds: PlanningBounds,
) -> (Result<Option<Ordered>, PlanError>, String) {
    let mut log = DecisionLog::new(ORDER);
    let found = ordered(tree, lanes, toy.statistics(None), &mut log, bounds);
    (found, log.text())
}

/// A scan of Int64 `columns` over `lanes` lanes of one row group each, with no file: a tree whose
/// layout is read and whose statistics are not.
pub(crate) fn scan_on(table: &str, columns: &[&str], lanes: u32) -> Box<dyn GpuNode> {
    scan_with(table, columns, lanes, false)
}

/// [`scan_on`] whose columns can hold a NULL where `nullable`.
pub(crate) fn scan_with(
    table: &str,
    columns: &[&str],
    lanes: u32,
    nullable: bool,
) -> Box<dyn GpuNode> {
    let scan = ScanMetadata {
        file: format!("/{table}.parquet"),
        groups: (0..lanes)
            .map(|index| RowGroupMeta {
                index,
                rows: 100,
                bytes: 1000,
                compressed_bytes: 0,
            })
            .collect(),
        can_be_null: vec![nullable; columns.len()],
    };
    let fields = (columns.iter()).map(|name| Field::new(*name, DataType::Int64, nullable));
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        (0..columns.len() as u32).collect(),
        (0..lanes).map(|lane| vec![vec![lane]]).collect(),
        &scan,
        Schema::new(Arc::new(ArrowSchema::new(fields.collect::<Vec<_>>()))),
        Batching::Off,
    ))
}

/// `input` scattered on `keys` over four lanes.
pub(crate) fn emit(input: Box<dyn GpuNode>, keys: &[u32]) -> Box<dyn GpuNode> {
    Box::new(GpuEmitPartitions::new(input, keys.to_vec(), 4))
}

/// An inner join on `keys` that holds a NULL equal to a NULL.
pub(crate) fn null_equal(
    keys: Vec<(u32, u32)>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    let fields = [fields_of(build.as_ref()), fields_of(probe.as_ref())].concat();
    let schema = fields_schema(fields);
    Box::new(GpuHashJoin::new(
        build,
        probe,
        JoinType::Inner,
        keys,
        None,
        Vec::new(),
        true,
        None,
        schema,
    ))
}

/// `node` and its subtree copied.
pub(crate) fn copied(node: &dyn GpuNode) -> Box<dyn GpuNode> {
    rebuild(node, node.children().into_iter().map(copied).collect())
}

/// `tree` rebuilt with each cluster in the order `order` gives it, `tree` copied where none moves.
pub(crate) fn reordered(
    tree: &dyn GpuNode,
    lanes: usize,
    order: impl Fn(&Tree) -> Tree,
) -> Box<dyn GpuNode> {
    let mut found: Clusters = clusters(tree).expect("the clusters");
    for cluster in &mut found.clusters {
        cluster.chosen = Some(Chosen {
            tree: order(&cluster.written),
            pairs: Some(1),
        });
    }
    match rebuilt(&Indexed::of(tree), &found, lanes).expect("the rebuild") {
        Some((tree, _)) => tree,
        None => copied(tree),
    }
}

/// The rows `tree` answers on the CPU, and their sorted text.
pub(crate) fn answer(tree: &dyn GpuNode) -> (usize, String) {
    let ctx = SessionContext::new().task_ctx();
    let report = run_observed::<CpuBackend>(tree, &ctx, None, None, None).expect("the run");
    let batches: Vec<RecordBatch> = report
        .batches
        .iter()
        .map(|b| b.record_batch().clone())
        .collect();
    (
        batches.iter().map(RecordBatch::num_rows).sum(),
        batches_to_sorted_str(&batches),
    )
}

/// A plain generator of fixed seed: the prototype's `Random` draws other plans.
pub(crate) struct Draw(pub(crate) u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// `k` of `items`, each once.
    pub(crate) fn sample<T: Clone>(&mut self, items: &[T], k: usize) -> Vec<T> {
        let mut at: Vec<usize> = (0..items.len()).collect();
        (0..k)
            .map(|i| {
                let j = i + self.below(at.len() - i);
                at.swap(i, j);
                items[at[i]].clone()
            })
            .collect()
    }
}

/// Every tree over `mask` whose joins `joining` allows, each split once.
pub(crate) fn admitted(edges: &[Edge], mask: u64) -> Vec<Tree> {
    if mask & (mask - 1) == 0 {
        return vec![Tree::Relation(mask.trailing_zeros() as usize)];
    }
    let low = mask & mask.wrapping_neg();
    let mut found = Vec::new();
    let mut sub = (mask - 1) & mask;
    while sub != 0 {
        if sub & low != 0 && joining(edges, sub, mask & !sub).is_some() {
            for left in admitted(edges, sub) {
                for right in admitted(edges, mask & !sub) {
                    found.push(Tree::Join(Box::new(left.clone()), Box::new(right)));
                }
            }
        }
        sub = (sub - 1) & mask;
    }
    found
}

/// `tree` with each of its joins either way round.
pub(crate) fn orientations(tree: &Tree) -> Vec<Tree> {
    match tree {
        Tree::Relation(_) => vec![tree.clone()],
        Tree::Join(a, b) => {
            let mut found = Vec::new();
            for left in orientations(a) {
                for right in orientations(b) {
                    found.push(Tree::Join(Box::new(left.clone()), Box::new(right.clone())));
                    found.push(Tree::Join(Box::new(right), Box::new(left.clone())));
                }
            }
            found
        }
    }
}
