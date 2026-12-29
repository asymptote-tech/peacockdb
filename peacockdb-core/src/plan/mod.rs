//! What a plan is: the twenty nodes, the vocabulary they are written in, the rules a tree has
//! to satisfy, and how a tree is put together over GpuNodes.
//!
//! The IR passes between planner and executor, and consumers span both halves. The wiring of
//! a join, the partition of a scan and the remap of its loaders are here too, so the
//! translator and the optimizer assemble a tree by the same functions. Every declaration the
//! component offers is here; the implementation modules hold the bodies and the checks.
//!
//! The tree is heterogeneous and planning is not hot, so this is the one place trait objects
//! are used; everything on the per-batch path is static (see `executor/mod.rs`).

mod accumulators;
mod aggregate;
mod aggregates;
mod common;
mod dag;
mod error;
mod exec_ops;
mod hold_buffer;
mod interval;
mod join;
mod layout;
mod partition;
mod partition_ops;
mod rebuild;
mod shared;
mod source;
mod union;
mod unload;
mod validate;
mod wiring;

#[cfg(test)]
mod tests;

use std::any::Any;
use std::num::NonZeroUsize;
use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::{JoinType, ScalarValue};

use crate::executor::RowRange;

use accumulators::{new_accumulate_batches_and_sort, new_coalesce_all_batches, new_limit};
use aggregate::{new_aggregate, new_aggregate_batches};
use common::{
    check_column_refs, check_expr_types, check_merge_keys, input_layout, input_schema,
    rebase_through_projection, unholdable,
};
use exec_ops::{new_filter, new_project, new_sort};
use join::{joined_layout, new_hash_join};
use partition_ops::{new_emit_partitions, new_merge_partitions, new_merge_sorted_partitions};
use source::{compressed_bytes_read, largest_batch_bytes, new_empty, new_load_parquet};
use union::{new_interleave, new_union};

/// What planning and validation return. Both are plan-time: a shape the engine cannot run
/// is refused where the planner can see it, rather than throwing mid-query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanError {
    /// A shape the engine does not implement — window functions (#143), two DISTINCT
    /// arguments (#144). Names the shape, not the node's fix.
    Unsupported(String),
    /// A plan that violates what a node requires of its children. Names the fix, since
    /// the node knows it: "the planner inserts `GpuMergePartitions` below it".
    Invalid(String),
    /// An edge into a held region from a producer outside it, with no `GpuHoldBuffer` on it:
    /// the producer's batches would pile into a queue while the hold stands. Indices are
    /// `PlanDag::of(roots)`'s; the edge is `(reader, slot)`, reading `producer`, and `hold` is
    /// the node whose hold it enters. `what` is the message, naming all four.
    UnbufferedHold {
        hold: usize,
        reader: usize,
        slot: usize,
        producer: usize,
        what: String,
    },
    /// Holds that wait on each other, in cycle order, as `PlanDag::of(roots)` indices.
    HoldCycle { holds: Vec<usize>, what: String },
    /// An accumulator below the buffer of a root that waits for the cap, between it and the
    /// shared source the buffer answers: the cap holds the root only down to its buffer, so
    /// this state would live while the root waits, outside the cap. `root` and `node` are
    /// `PlanDag::of(roots)` indices; `what` names both.
    UncappedAccumulator {
        root: usize,
        node: usize,
        what: String,
    },
}

// The expression IR. Types and literals are DataFusion's own — the coercions and the
// decimal precision and scale it derived are exactly what must not be re-derived. What is not
// reused is the shape: a column reference is an ordinal into a child whose column order this
// engine decides, so every reference is rebased at each node the translation layer inserts.

/// The name rides beside the ordinal so a plan can be checked against the schema at that
/// position rather than trusting it — #135's class, caught at plan time here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ColumnRef {
    pub(crate) index: u32,
    pub(crate) name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BinaryOp {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
    Plus,
    Minus,
    Multiply,
    Divide,
    Modulo,
    And,
    Or,
    BitwiseAnd,
    BitwiseOr,
    BitwiseXor,
    BitwiseShiftLeft,
    BitwiseShiftRight,
    StringConcat,
    IsDistinctFrom,
    IsNotDistinctFrom,
}

/// `Sqrt` is not a DataFusion unary: it is what a stddev's finalize expression needs, and
/// cuDF's `unary_operator::SQRT` is what the hardwired finalize already calls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnaryOp {
    Not,
    IsNull,
    IsNotNull,
    Negative,
    Sqrt,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Expr {
    Column(ColumnRef),
    Literal(ScalarValue),
    /// `out_type` is DataFusion's declared output type. cuDF derives its own fixed-point
    /// result scale — division most visibly — so the declared one travels with the op.
    Binary {
        left: Box<Expr>,
        op: BinaryOp,
        right: Box<Expr>,
        out_type: DataType,
    },
    Unary {
        op: UnaryOp,
        arg: Box<Expr>,
    },
    Cast {
        expr: Box<Expr>,
        target: DataType,
    },
    Like {
        expr: Box<Expr>,
        pattern: Box<Expr>,
        negated: bool,
        case_insensitive: bool,
    },
    /// Search form leaves `comparand` `None`; the value form sets it.
    Case {
        comparand: Option<Box<Expr>>,
        when_then: Vec<(Expr, Expr)>,
        else_expr: Option<Box<Expr>>,
    },
    ScalarFunction {
        name: String,
        args: Vec<Expr>,
        return_type: DataType,
        nullable: bool,
    },
}

impl Expr {
    pub(crate) fn column(index: u32, name: &str) -> Self {
        Self::Column(ColumnRef {
            index,
            name: name.to_string(),
        })
    }

    pub(crate) fn binary(left: Expr, op: BinaryOp, right: Expr, out_type: DataType) -> Self {
        Self::Binary {
            left: Box::new(left),
            op,
            right: Box::new(right),
            out_type,
        }
    }

    pub(crate) fn unary(op: UnaryOp, arg: Expr) -> Self {
        Self::Unary {
            op,
            arg: Box::new(arg),
        }
    }
}

/// An expression with the name its column takes in the node's output — a project list
/// entry, or one column of an aggregate's `final` list.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NamedExpr {
    pub(crate) expr: Expr,
    pub(crate) name: String,
}

impl NamedExpr {
    pub(crate) fn new(expr: Expr, name: &str) -> Self {
        Self {
            expr,
            name: name.to_string(),
        }
    }
}

// What a node declares about its output columns: arrow types, plus the semantics a consumer
// can check. Types are the planner's own, so decimal precision and scale are not a second
// copy that can drift. The annotations are what a merging or finalizing node checks before
// trusting a position — the class #135 describes, where an ordinal read in the wrong order
// produces identical per-node numbers everywhere and surfaces only in the final result.

/// One aggregate's state columns in a partial's output. `positions` index the declaring
/// node's fields; `func` and `ddof` are carried so a merge can confirm it is merging the
/// aggregate it thinks it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AggStateColumns {
    pub(crate) output: String,
    pub(crate) func: AggFunc,
    pub(crate) ddof: u32,
    pub(crate) positions: Vec<u32>,
}

/// The one column of a table DataFusion plans with none. A device table's row count is its
/// first column's, so a table of no columns reads as no rows; the plan declares this column
/// instead, a literal zero per row, and a join above drops it through its projection (#63).
pub(crate) const ROWMARKER: &str = "__rowmarker__";

/// Column types in order — the index *is* the ordinal every plan reference uses — plus
/// what those columns mean.
#[derive(Debug, Clone, PartialEq)]
pub struct Schema {
    pub(crate) fields: Arc<ArrowSchema>,
    /// ordinals of the group-by keys, including a synthesized `__grouping_id`
    pub(crate) group_keys: Vec<u32>,
    /// one entry per aggregate whose state this output carries
    pub(crate) agg_state: Vec<AggStateColumns>,
}

impl Schema {
    /// Columns with no group keys and no aggregate state — a scan, a filter, a project.
    pub(crate) fn new(fields: Arc<ArrowSchema>) -> Self {
        Self {
            fields,
            group_keys: Vec::new(),
            agg_state: Vec::new(),
        }
    }

    /// `[__rowmarker__: Int8]`, never NULL: what a node declares where DataFusion has rows
    /// and no column (#63).
    pub(crate) fn rowmarker() -> Self {
        Self::new(Arc::new(ArrowSchema::new(vec![Field::new(
            ROWMARKER,
            DataType::Int8,
            false,
        )])))
    }

    /// The state columns an aggregate output carries, or `None` once the schema is
    /// finalized. `#[cfg(test)]` for `planner/translator/schema_tests.rs`, whose component
    /// cannot see `agg_state`.
    #[cfg(test)]
    pub(crate) fn state_for(&self, output: &str) -> Option<&AggStateColumns> {
        self.agg_state.iter().find(|s| s.output == output)
    }
}

/// A sink structurally has no layout and no schema; everything else always has both,
/// which is why they live inside the kind rather than beside it as two `Option`s that
/// have to be `None` together.
#[derive(Debug, Clone, PartialEq)]
pub enum NodeKind {
    Source {
        layout: PartitionLayout,
        schema: Schema,
    },
    Intermediate {
        layout: PartitionLayout,
        schema: Schema,
    },
    Sink,
}

impl NodeKind {
    /// `None` for a sink, which structurally has neither.
    pub(crate) fn layout(&self) -> Option<&PartitionLayout> {
        match self {
            Self::Source { layout, .. } | Self::Intermediate { layout, .. } => Some(layout),
            Self::Sink => None,
        }
    }

    pub(crate) fn schema(&self) -> Option<&Schema> {
        match self {
            Self::Source { schema, .. } | Self::Intermediate { schema, .. } => Some(schema),
            Self::Sink => None,
        }
    }
}

/// One sort key: a column ordinal into the declaring node's schema, and its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ColumnOrder {
    pub(crate) column: u32,
    pub(crate) ascending: bool,
    pub(crate) nulls_first: bool,
}

/// How rows were routed into lanes. `ByHash` is Spark murmur3 seed 42 — the only
/// routing `GpuEmitPartitions` has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum KeyDistribution {
    NotSpecified,
    ByHash { hash_keys: Vec<u32> },
}

impl KeyDistribution {
    /// The `hash_keys ⊆ group columns` rule a final aggregate's input must satisfy:
    /// rows of one group are co-located only when the shuffle keyed on a subset of
    /// the columns being grouped.
    pub(crate) fn is_subset_of(&self, group_columns: &[u32]) -> bool {
        match self {
            Self::NotSpecified => false,
            Self::ByHash { hash_keys } => hash_keys.iter().all(|k| group_columns.contains(k)),
        }
    }
}

/// Two-valued on purpose. A whole-stream order is `BatchSorted` meeting `SingleBatch`,
/// derived by [`PartitionLayout::is_stream_sorted`] rather than declared, so there is no
/// second way to say it. It becomes a real third state only under #138's ranged merge
/// emission, which orders a stream across several batches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SortOrder {
    NotSpecified,
    BatchSorted { columns: Vec<ColumnOrder> },
}

impl SortOrder {
    /// An order on no columns is no order, so it canonicalizes — otherwise two layouts
    /// that mean the same thing compare unequal.
    pub(crate) fn batch_sorted(columns: Vec<ColumnOrder>) -> Self {
        if columns.is_empty() {
            Self::NotSpecified
        } else {
            Self::BatchSorted { columns }
        }
    }

    pub(crate) fn is_batch_sorted(&self) -> bool {
        matches!(self, Self::BatchSorted { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchLayout {
    SingleBatch,
    MultipleBatches,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartitionLayout {
    pub(crate) n: usize,
    pub(crate) key_distribution: KeyDistribution,
    pub(crate) sort_order: SortOrder,
    pub(crate) batch_layout: BatchLayout,
}

impl PartitionLayout {
    /// Whole stream ordered, not merely each batch — what a top-N after a sort needs.
    pub(crate) fn is_stream_sorted(&self) -> bool {
        self.sort_order.is_batch_sorted() && self.batch_layout == BatchLayout::SingleBatch
    }
}

/// What sql asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AggFunc {
    Sum,
    Min,
    Max,
    Count,
    Avg,
    Stddev,
    Var,
}

/// What a node runs. `Avg` is never one — decomposing it is the point — and `MergeM2`
/// is never an `AggFunc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlanAgg {
    Sum,
    Min,
    Max,
    Count,
    Mean,
    M2,
    MergeM2,
}

/// How a state merges. `Combined` exists only because `merge_m2` is not a per-column
/// reduction: it needs the count-weighted mean and the cross term.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Merge {
    PerColumn(&'static [PlanAgg]),
    Combined(PlanAgg),
}

/// `state` pairs each column's name suffix with the aggregator producing it, so a column
/// and its aggregator cannot desync. `merge` is listed rather than derived: the rule
/// would be "the same aggregator, except count merges by sum", and that exception is the
/// whole content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Decomposition {
    pub(crate) state: &'static [(&'static str, PlanAgg)],
    pub(crate) merge: Merge,
}

/// One aggregate as sql wrote it: the function, and the `ddof` that separates the sample
/// forms from the population ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AggSpec {
    pub(crate) func: AggFunc,
    pub(crate) ddof: u32,
}

impl PlanAgg {
    /// The name the aggregator goes by, in a plan line and in DataFusion's own state
    /// field names (`avg(x)[count]`), which is how our state columns find their nullability.
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Self::Sum => "sum",
            Self::Min => "min",
            Self::Max => "max",
            Self::Count => "count",
            Self::Mean => "mean",
            Self::M2 => "m2",
            Self::MergeM2 => "merge_m2",
        }
    }

    /// The type of the state column this aggregator produces, given its argument's type.
    pub(crate) fn state_type(self, input: &DataType) -> Result<DataType, PlanError> {
        aggregates::state_type(self, input)
    }

    /// What this aggregator's state column holds over no rows, given its argument's type.
    #[allow(dead_code)] // the identity cases' reference: no backend builds a row from it
    pub(crate) fn empty_state(self, input: &DataType) -> Result<ScalarValue, PlanError> {
        aggregates::empty_state(self, input)
    }
}

/// One aggregator call: what it runs, over which expressions, and the columns it
/// produces. `merge_m2` is the reason `outputs` is a list — it returns its three state
/// columns together.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AggCall {
    pub(crate) func: PlanAgg,
    pub(crate) args: Vec<Expr>,
    pub(crate) outputs: Vec<Field>,
}

// The plan nodes, grouped by family; the downcast registry over them is at the end of this
// file.

#[derive(Debug)]
pub(crate) struct GpuFilter {
    kind: NodeKind,
    pub(crate) predicate: Expr,
    /// DataFusion's filter projects as well as filtering, and the wire format carries the
    /// same pair. Dropping it would leave this node declaring its child's columns while
    /// emitting fewer, and every ordinal above it reading the wrong one.
    pub(crate) projection: Option<Vec<u32>>,
    input: Box<dyn GpuNode>,
}

impl GpuFilter {
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        predicate: Expr,
        projection: Option<Vec<u32>>,
        schema: Schema,
    ) -> Self {
        new_filter(input, predicate, projection, schema)
    }
}

#[derive(Debug)]
pub(crate) struct GpuProject {
    kind: NodeKind,
    pub(crate) exprs: Vec<NamedExpr>,
    input: Box<dyn GpuNode>,
}

impl GpuProject {
    /// `schema` is DataFusion's own for this projection — the types it coerced to, not a
    /// second derivation of them.
    pub(crate) fn new(input: Box<dyn GpuNode>, exprs: Vec<NamedExpr>, schema: Schema) -> Self {
        new_project(input, exprs, schema)
    }
}

/// Sorts each input batch independently, so the batches are individually ordered and
/// collectively not — an accumulator above it is what makes a stream sorted. `fetch` is
/// DataFusion's, replicated onto every stage of the decomposition, which is sound
/// because the top n of a union is the top n of each part's top n.
#[derive(Debug)]
pub(crate) struct GpuSort {
    kind: NodeKind,
    pub(crate) keys: Vec<ColumnOrder>,
    pub(crate) fetch: Option<usize>,
    input: Box<dyn GpuNode>,
}

impl GpuSort {
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        keys: Vec<ColumnOrder>,
        fetch: Option<usize>,
    ) -> Self {
        new_sort(input, keys, fetch)
    }
}

/// Concatenates a lane's batches into one at done.
#[derive(Debug)]
pub(crate) struct GpuCoalesceAllBatches {
    kind: NodeKind,
    input: Box<dyn GpuNode>,
}

impl GpuCoalesceAllBatches {
    pub(crate) fn new(input: Box<dyn GpuNode>) -> Self {
        new_coalesce_all_batches(input)
    }
}

/// Accumulates a lane's sorted batches and merges them into one at done, so its output
/// is stream-sorted rather than batch-sorted. Streaming emission is #138.
#[derive(Debug)]
pub(crate) struct GpuAccumulateBatchesAndSort {
    kind: NodeKind,
    pub(crate) keys: Vec<ColumnOrder>,
    pub(crate) fetch: Option<usize>,
    input: Box<dyn GpuNode>,
}

impl GpuAccumulateBatchesAndSort {
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        keys: Vec<ColumnOrder>,
        fetch: Option<usize>,
    ) -> Self {
        new_accumulate_batches_and_sort(input, keys, fetch)
    }
}

/// A mid-plan limit: `skip..skip+fetch` over a one-lane stream of any number of batches.
/// It streams and holds nothing — a batch outside the interval is released uncalled, one
/// inside is forwarded untouched, and only the two straddling its ends are sliced.
#[derive(Debug)]
pub(crate) struct GpuLimit {
    kind: NodeKind,
    pub(crate) interval: RowInterval,
    input: Box<dyn GpuNode>,
}

impl GpuLimit {
    pub(crate) fn new(input: Box<dyn GpuNode>, interval: RowInterval) -> Self {
        new_limit(input, interval)
    }
}

/// Which side of the decomposition a node runs: state built from raw values, or state
/// merged from state. `Partial` and `Merge` on the wire — never `Final`, which also
/// finalizes, and in the engine a finalize is a project of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Init,
    Merge,
}

/// One aggregator as both engines name it: the SQL name the executor knows, the call whose
/// arguments it reads, and the state columns it fills.
///
/// Order is load-bearing for the cpu backend, which builds one DataFusion aggregate per entry
/// and reads their state in this order. Everything but the Welford triple is one of ours to
/// one SQL name; the triple folds into the `stddev`/`var` it decomposes, at the position of
/// the first of its three, because neither engine has an `m2` of its own.
pub(crate) struct StateFunc<'a> {
    pub(crate) name: &'static str,
    pub(crate) call: &'a AggCall,
    /// The SQL output name: the cpu backend's DataFusion alias.
    pub(crate) alias: String,
    /// Every state column this function emits, as the plan declares them: its calls' outputs,
    /// three for a folded Welford triple, one otherwise. The device names its columns from these.
    pub(crate) state_names: Vec<String>,
    /// `AggStateColumns::ddof` for a Welford triple, 0 for every other function.
    pub(crate) ddof: u32,
}

/// The aggregators and the optional `final` list every aggregate node carries. A node
/// with no `final` emits its state; one with a `final` emits the finalized columns, and
/// that is the only thing distinguishing the positions — the single-node shortcut is
/// init aggregators and finalize expressions on the same node.
#[derive(Debug)]
pub(crate) struct AggregateBody {
    pub(crate) group_by: Vec<Expr>,
    /// One mask per grouping set, in key order — true where that key is NULL in that set.
    /// Empty unless this node expands grouping sets, which only an init node does: it
    /// emits `__grouping_id` as an ordinary column and every node above groups on the
    /// keys plus that column.
    pub(crate) grouping_sets: Vec<Vec<bool>>,
    /// The NULL substituted for each key a set excludes, in key order.
    pub(crate) null_exprs: Vec<Expr>,
    pub(crate) aggs: Vec<AggCall>,
    /// One expression per aggregate output column, and not per output column: a group key is
    /// not finalized and is not here, so this list is shorter than the node's output
    /// schema by the number of keys. The project that carries it emits the keys first, and
    /// `recipe::aggregate_writer::finalize_project` is the one place that rule lives.
    pub(crate) finalize: Option<Vec<NamedExpr>>,
}

impl AggregateBody {
    /// References inside `aggs` index the node's input; references inside `finalize`
    /// index the node's own intermediate table, `[group keys…, state columns…]`. A
    /// grouping set's NULLs reference nothing, and are checked for their type alone.
    fn validate(&self, node: &str, input: &Schema, intermediate: &Schema) -> Result<(), PlanError> {
        for key in &self.group_by {
            check_column_refs(key, input, node)?;
        }
        for null in &self.null_exprs {
            check_expr_types(null, node)?;
        }
        for call in &self.aggs {
            for arg in &call.args {
                check_column_refs(arg, input, node)?;
            }
        }
        for column in self.finalize.iter().flatten() {
            check_column_refs(&column.expr, intermediate, node)?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub(crate) struct GpuAggregate {
    kind: NodeKind,
    pub(crate) body: AggregateBody,
    intermediate: Schema,
    input: Box<dyn GpuNode>,
}

impl GpuAggregate {
    /// `intermediate` is `[group keys…, state columns…]` — what the aggregators produce,
    /// and what a finalize expression reads. It is also the output schema where there is
    /// no finalize.
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        body: AggregateBody,
        intermediate: Schema,
        schema: Schema,
    ) -> Self {
        new_aggregate(input, body, intermediate, schema)
    }
}

impl GpuAggregate {
    /// `[group keys…, state columns…]` — what the aggregators produce, and where the
    /// state annotations live. The output schema is the finalized one where this node
    /// finalizes, so a consumer of the state reads this instead.
    pub(crate) fn intermediate(&self) -> &Schema {
        &self.intermediate
    }
}

#[derive(Debug)]
pub(crate) struct GpuAggregateBatches {
    kind: NodeKind,
    pub(crate) body: AggregateBody,
    intermediate: Schema,
    input: Box<dyn GpuNode>,
}

impl GpuAggregateBatches {
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        body: AggregateBody,
        intermediate: Schema,
        schema: Schema,
    ) -> Self {
        new_aggregate_batches(input, body, intermediate, schema)
    }
}

impl GpuAggregateBatches {
    /// The state this node merges into, before any finalize of its own — see
    /// [`GpuAggregate::intermediate`].
    pub(crate) fn intermediate(&self) -> &Schema {
        &self.intermediate
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JoinSide {
    Build,
    Probe,
}

/// Where one column of a join filter's own table comes from. The filter is written
/// against a schema of its own — neither side's, and not the joined one — so its
/// ordinals mean nothing without this map.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct JoinFilterColumn {
    pub(crate) side: JoinSide,
    pub(crate) index: u32,
}

#[derive(Debug)]
pub(crate) struct GpuCrossJoin {
    kind: NodeKind,
    /// Ordinals into the crossed table, `[build columns…, probe columns…]`. `None` is
    /// every column of it — a `CrossJoinExec` has no projection, and a predicate-free
    /// nested-loop join that lands here may.
    pub(crate) projection: Option<Vec<u32>>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
}

impl GpuCrossJoin {
    pub(crate) fn new(
        build: Box<dyn GpuNode>,
        probe: Box<dyn GpuNode>,
        projection: Option<Vec<u32>>,
        schema: Schema,
    ) -> Self {
        Self {
            kind: NodeKind::Intermediate {
                layout: joined_layout(),
                schema,
            },
            projection,
            build,
            probe,
        }
    }
}

/// The predicate is the join: `conditional_inner_join` evaluates it per pair, or a cross
/// join and a mask where it is not AST-able.
#[derive(Debug)]
pub(crate) struct GpuNestedLoopJoin {
    kind: NodeKind,
    pub(crate) join_type: JoinType,
    pub(crate) filter: Expr,
    /// One entry per column the filter's own schema has, in its order.
    pub(crate) filter_columns: Vec<JoinFilterColumn>,
    /// Ordinals into the crossed table, as DataFusion computed them. Dropping it leaves
    /// the node declaring the projected columns and emitting all of them, so every
    /// ordinal above it reads one column of some other one (#135).
    pub(crate) projection: Option<Vec<u32>>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
}

impl GpuNestedLoopJoin {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        build: Box<dyn GpuNode>,
        probe: Box<dyn GpuNode>,
        join_type: JoinType,
        filter: Expr,
        filter_columns: Vec<JoinFilterColumn>,
        projection: Option<Vec<u32>>,
        schema: Schema,
    ) -> Self {
        Self {
            kind: NodeKind::Intermediate {
                layout: joined_layout(),
                schema,
            },
            join_type,
            filter,
            filter_columns,
            projection,
            build,
            probe,
        }
    }
}

/// An equi-join: the build side is one batch per lane, the probe streams, and lane p of each
/// side holds exactly the rows that can match lane p of the other.
#[derive(Debug)]
pub(crate) struct GpuHashJoin {
    kind: NodeKind,
    pub(crate) join_type: JoinType,
    /// (build ordinal, probe ordinal) per key, in the order the join hashes them.
    pub(crate) keys: Vec<(u32, u32)>,
    pub(crate) filter: Option<Expr>,
    pub(crate) filter_columns: Vec<JoinFilterColumn>,
    /// Per join: `false` — the SQL default — means a NULL key matches nothing. `true` is what
    /// a set operation lowered to a join needs, and what keys made of `IS NOT DISTINCT FROM`
    /// conjuncts mean.
    pub(crate) null_equals_null: bool,
    pub(crate) projection: Option<Vec<u32>>,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
}

impl GpuHashJoin {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        build: Box<dyn GpuNode>,
        probe: Box<dyn GpuNode>,
        join_type: JoinType,
        keys: Vec<(u32, u32)>,
        filter: Option<Expr>,
        filter_columns: Vec<JoinFilterColumn>,
        null_equals_null: bool,
        projection: Option<Vec<u32>>,
        schema: Schema,
    ) -> Self {
        new_hash_join(
            build,
            probe,
            join_type,
            keys,
            filter,
            filter_columns,
            null_equals_null,
            projection,
            schema,
        )
    }

    /// Bytes a row of the keys its session takes distinct, 0 where it takes none: the build's
    /// for RightSemi and RightAnti, held for the session; a probe batch's for LeftSemi,
    /// LeftAnti and LeftMark, for that call.
    pub(crate) fn distinct_key_width(&self) -> u64 {
        join::distinct_key_width(self)
    }
}

/// N lanes into 1, forwarding each batch as it is visited, round-robin. It accumulates
/// nothing and makes no backend call — the driver owns the rotation.
#[derive(Debug)]
pub(crate) struct GpuMergePartitions {
    kind: NodeKind,
    input: Box<dyn GpuNode>,
}

impl GpuMergePartitions {
    pub(crate) fn new(input: Box<dyn GpuNode>) -> Self {
        new_merge_partitions(input)
    }
}

/// One lane into N, by Spark murmur3 on the hash keys — the only routing there is, and
/// the same one both engines use, so a row lands in the same lane on either.
/// Streaming: one scatter call per input batch, N outputs, some of them empty.
#[derive(Debug)]
pub(crate) struct GpuEmitPartitions {
    kind: NodeKind,
    pub(crate) hash_keys: Vec<u32>,
    input: Box<dyn GpuNode>,
}

impl GpuEmitPartitions {
    pub(crate) fn new(input: Box<dyn GpuNode>, hash_keys: Vec<u32>, n: usize) -> Self {
        new_emit_partitions(input, hash_keys, n)
    }

    /// Back into the input and the keys it hashes on, so a node can be put below it
    /// (#137's filter) and the shuffle rebuilt over the result.
    pub(crate) fn into_parts(self) -> (Box<dyn GpuNode>, Vec<u32>) {
        (self.input, self.hash_keys)
    }
}

/// N lanes of sorted batches into one sorted batch: every k·m batch goes into one merge
/// at done, and the `fetch` is applied to the result.
#[derive(Debug)]
pub(crate) struct GpuMergeSortedPartitions {
    kind: NodeKind,
    pub(crate) keys: Vec<ColumnOrder>,
    pub(crate) fetch: Option<usize>,
    input: Box<dyn GpuNode>,
}

impl GpuMergeSortedPartitions {
    pub(crate) fn new(
        input: Box<dyn GpuNode>,
        keys: Vec<ColumnOrder>,
        fetch: Option<usize>,
    ) -> Self {
        new_merge_sorted_partitions(input, keys, fetch)
    }
}

/// Per lane, per batch, the row groups the batch reads.
pub(crate) type RowGroupMapping = Vec<Vec<Vec<u32>>>;

/// Carries the partitioner's mapping verbatim — partitions outermost, batches within, row
/// groups innermost — because the golden prints it and validation counts lanes off it. The
/// driver hands each lane its part, or the executed mapping after a prune at `BuildDone`.
#[derive(Debug)]
pub(crate) struct GpuLoadParquet {
    kind: NodeKind,
    pub(crate) table: String,
    /// The one file the row-group indices below are numbered in — taken from the metadata
    /// read that produced them, never assembled beside it.
    pub(crate) file: String,
    pub(crate) projection: Vec<u32>,
    pub(crate) partition_groups: Vec<Vec<Vec<u32>>>,
    /// The row groups the mapping addresses, with their rows and their parquet bytes over
    /// the projected columns — the only real numbers a plan-time model has, and what lets
    /// the estimator price the batches this mapping actually produces rather than the ones
    /// a budget would have afforded.
    pub(crate) survivors: Vec<RowGroupMeta>,
    /// Per projected column: whether the row groups that survived pruning hold a NULL in it.
    /// Not `survivors`, which a limited scan trims to its covering prefix after this is
    /// computed — see `covering_prefix`. The leaf of the null analysis, and a statistic
    /// rather than a declaration.
    pub(crate) can_be_null: Vec<bool>,
    /// How `partition_groups` was cut into batches, which the mapping of a pruned load is cut
    /// by again. Neither printed nor carried by the plan buffer.
    pub(crate) batching: Batching,
}

impl GpuLoadParquet {
    pub(crate) fn new(
        table: String,
        projection: Vec<u32>,
        partition_groups: Vec<Vec<Vec<u32>>>,
        scan: &ScanMetadata,
        schema: Schema,
        batching: Batching,
    ) -> Self {
        new_load_parquet(table, projection, partition_groups, scan, schema, batching)
    }
}

impl GpuLoadParquet {
    /// Reads no column, only rows, which it answers as `__rowmarker__` (#63).
    pub(crate) fn rows_only(&self) -> bool {
        self.projection.is_empty()
    }

    pub(crate) fn rows(&self) -> u64 {
        self.survivors.iter().map(|group| group.rows).sum()
    }

    pub(crate) fn bytes(&self) -> u64 {
        self.survivors.iter().map(|group| group.bytes).sum()
    }

    /// The compressed bytes of the row groups `mapping` reads: this load's planned mapping, or
    /// one a run replaced it by. Read by the GPU benchmark's `[load-bytes]` line alone.
    #[cfg_attr(not(feature = "test-support"), allow(dead_code))]
    pub(crate) fn compressed_bytes_read(&self, mapping: &[Vec<Vec<u32>>]) -> u64 {
        compressed_bytes_read(self, mapping)
    }

    /// The largest batch the mapping produces. One batch per lane, one per row group and a
    /// budgeted size are three different answers to this, which is why the model reads it
    /// off the mapping rather than off the budget.
    pub(crate) fn largest_batch_bytes(&self) -> u64 {
        largest_batch_bytes(self)
    }
}

/// A relation DataFusion proved empty (`EmptyExec`): one lane that emits no batch, on either
/// engine, and calls nothing on the device.
#[derive(Debug)]
pub(crate) struct GpuEmpty {
    kind: NodeKind,
}

impl GpuEmpty {
    pub(crate) fn new(schema: Schema) -> Self {
        new_empty(schema)
    }
}

/// A `GpuLoadParquet` that several parents read, each through its own clone. The only node a
/// plan may share, so "only a source is shared" is this type rather than a check. The clones
/// are one node to every walk, by [`GpuNode::sharing_key`]; to everything else they are the
/// load, `as_any` included.
#[derive(Debug, Clone)]
pub(crate) struct SharedSource {
    load: Arc<GpuLoadParquet>,
}

impl SharedSource {
    // Fusing several queries' plans builds one; the planner fuses nothing, so only tests do.
    #[allow(dead_code)]
    pub(crate) fn new(load: GpuLoadParquet) -> Self {
        Self {
            load: Arc::new(load),
        }
    }
}

/// Keeps every batch its input emits while a hold covers it, and emits them in arrival order,
/// one per lane per step, once the hold lifts: a hold stops here, so the subtree below runs
/// during a join's build. The driver owns its per-lane store and it makes no device call. The
/// rule that needs it is `llm-wiki/architecture.md`, "The scheduling rule".
#[derive(Debug)]
pub(crate) struct GpuHoldBuffer {
    kind: NodeKind,
    input: Box<dyn GpuNode>,
}

/// A buffer on the edge above `input`, carrying its layout and schema.
// Fusing several queries' plans is what places one; the planner fuses nothing, so only tests do.
#[allow(dead_code)]
pub(crate) fn new_hold_buffer(input: Box<dyn GpuNode>) -> GpuHoldBuffer {
    hold_buffer::over(input)
}

/// `node` rebuilt over `children`, the rewritten children in the order [`GpuNode::children`]
/// reports them. Handed a node's own children back it is the identity.
pub(crate) fn rebuild(node: &dyn GpuNode, children: Vec<Box<dyn GpuNode>>) -> Box<dyn GpuNode> {
    rebuild::rebuild(node, children)
}

/// The metadata read a loader was built from, back out of the fields it kept.
pub(crate) fn scan_of(load: &GpuLoadParquet) -> ScanMetadata {
    rebuild::scan_of(load)
}

/// Surviving row groups cut into `n_partitions` lanes, then into batches: lane-major, and whole
/// row groups throughout, which is the granularity a scan can address.
pub(crate) fn partition(
    survivors: &[RowGroupMeta],
    n_partitions: usize,
    batching: Batching,
) -> Result<Vec<Vec<Vec<u32>>>, PlanError> {
    partition::partition(survivors, n_partitions, batching)
}

/// The lanes a node emits into. A sink has none, and is never asked.
pub(crate) fn lanes(node: &dyn GpuNode) -> usize {
    wiring::lanes(node)
}

/// Whether a node's lanes are one batch each. A sink has none, and is never asked.
pub(crate) fn batches(node: &dyn GpuNode) -> BatchLayout {
    wiring::batches(node)
}

/// `input` merged to one lane and scattered into `n` on `keys`: the shuffle.
pub(crate) fn shuffled(input: Box<dyn GpuNode>, keys: Vec<u32>, n: usize) -> Box<dyn GpuNode> {
    wiring::shuffled(input, keys, n)
}

/// `input` on one lane, under a `GpuMergePartitions` where it had more.
pub(crate) fn merged(input: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    wiring::merged(input)
}

/// `build` as one batch per lane, under a `GpuCoalesceAllBatches` where it was not.
pub(crate) fn one_batch_per_lane(build: Box<dyn GpuNode>) -> Box<dyn GpuNode> {
    wiring::one_batch_per_lane(build)
}

/// What a hash join is keyed on, whoever wires it: the translator from a join DataFusion
/// wrote, the optimizer for one it orders. The sides are not in it, so one wiring joins any
/// two whose columns it indexes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct JoinWiring {
    pub(crate) join_type: JoinType,
    /// (build ordinal, probe ordinal) per key, in the order the join hashes them.
    pub(crate) keys: Vec<(u32, u32)>,
    /// The residual, over a table of its own, and the side each of that table's columns reads.
    pub(crate) residual: Option<(Expr, Vec<JoinFilterColumn>)>,
    pub(crate) null_equals_null: bool,
    /// Ordinals into the table the type emits, before any projection.
    pub(crate) projection: Option<Vec<u32>>,
}

impl JoinWiring {
    /// The same join with its sides exchanged, for sides `build_width` and `probe_width`
    /// columns wide: it emits the same columns in the same order, and drops NULL keys on the
    /// same relations. `LeftMark` has no mirror and is refused.
    #[allow(dead_code)] // callers: plan/tests and planner/tests
    pub(crate) fn swapped(
        &self,
        build_width: usize,
        probe_width: usize,
    ) -> Result<JoinWiring, PlanError> {
        wiring::swapped(self, build_width, probe_width)
    }
}

/// A hash join taken apart into what its wiring was made from: the inverse of [`wired_join`]
/// and of the [`shuffled`] below each side. A node comes off only where the function that makes
/// it would make it again from what lies below; any other node stays on the side.
pub(crate) fn unwire(join: &GpuHashJoin) -> Unwired<'_> {
    wiring::unwire(join)
}

/// What [`unwire`] took off a hash join, each pair build first.
#[derive(Debug)]
#[cfg_attr(not(test), allow(dead_code))] // the fields the finder skips: the re-wire check's
pub(crate) struct Unwired<'a> {
    /// Each side below everything taken off it.
    pub(crate) sides: [&'a dyn GpuNode; 2],
    /// The nodes taken off each side. Each has one child, so a side's bare node lies this many
    /// places below the join's child in a preorder walk.
    pub(crate) taken: [usize; 2],
    pub(crate) fields: JoinWiring,
    /// The build's `GpuCoalesceAllBatches` came off.
    pub(crate) coalesced: bool,
    /// The join's `GpuMergePartitions` came off this side.
    pub(crate) merged: [bool; 2],
    /// The key ordinals the null-key filter tested, empty where none came off (#137).
    pub(crate) null_keys: [Vec<u32>; 2],
    pub(crate) shuffles: [Option<Shuffle>; 2],
}

/// A side's shuffle as [`shuffled`] makes it: its keys and lanes, and whether its coalesce and
/// its merge came off with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Shuffle {
    pub(crate) keys: Vec<u32>,
    pub(crate) lanes: usize,
    pub(crate) coalesced: bool,
    pub(crate) merged: bool,
}

/// The schema a hash join of `join_type` emits over sides of these schemas, as DataFusion
/// builds one: the sides the type emits, a padded side's fields nullable, the mark, and then
/// the projection.
pub(crate) fn joined_schema(
    build: &Schema,
    probe: &Schema,
    join_type: JoinType,
    projection: Option<&[u32]>,
) -> Result<Schema, PlanError> {
    wiring::joined_schema(build, probe, join_type, projection)
}

/// A hash join over two built sides: checked against them, then merged to one lane where
/// they are not co-partitioned (#140), #137's filters, and the build one batch per lane.
pub(crate) fn wired_join(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    wiring: JoinWiring,
) -> Result<Box<dyn GpuNode>, PlanError> {
    wiring::wired_join(build, probe, wiring)
}

/// [`wired_join`] under `schema`: its names and nullability in place of the derived ones. A field
/// type that differs from the derived one is `PlanError::Invalid`.
pub(crate) fn wired_join_as(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    wiring: JoinWiring,
    schema: Schema,
) -> Result<Box<dyn GpuNode>, PlanError> {
    wiring::wired_join_as(build, probe, wiring, schema)
}

/// The type of a join with its sides exchanged: its mirror. `LeftMark` has none and is
/// `PlanError::Unsupported`.
pub(crate) fn mirrored(join_type: JoinType) -> Result<JoinType, PlanError> {
    wiring::mirrored(join_type)
}

/// A cross join over two built sides: both on one lane, the build one batch.
pub(crate) fn wired_cross(
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
    projection: Option<Vec<u32>>,
    schema: Schema,
) -> Result<Box<dyn GpuNode>, PlanError> {
    wiring::wired_cross(build, probe, projection, schema)
}

/// `tree` rebuilt with each loader mapped again at its target, `targets` in the order
/// [`PlanDag::in_post_order`] reaches the loaders, which is the estimator's. A count other than
/// the loaders' is refused.
pub(crate) fn remap_loaders(
    tree: &dyn GpuNode,
    targets: &[u64],
) -> Result<Box<dyn GpuNode>, PlanError> {
    wiring::remap_loaders(tree, targets)
}

/// The mapping a load reads once only `kept` of its row groups survive, made from its planned
/// mapping: see `plan/partition.rs`.
pub(crate) fn batch_shape(
    planned: &[Vec<Vec<u32>>],
    survivors: &[RowGroupMeta],
    batching: Batching,
    kept: &[u32],
) -> Result<RowGroupMapping, PlanError> {
    partition::batch_shape(planned, survivors, batching, kept)
}

/// Output lanes are the sum of its branches', and output lane k is served by exactly one
/// of them, so no row changes lane and no lane waits on another. The hash a branch
/// carried says nothing about the union's numbering, so it goes.
#[derive(Debug)]
pub(crate) struct GpuUnion {
    kind: NodeKind,
    branches: Vec<Box<dyn GpuNode>>,
}

impl GpuUnion {
    pub(crate) fn new(branches: Vec<Box<dyn GpuNode>>, schema: Schema) -> Self {
        new_union(branches, schema)
    }
}

/// Output lane p is lane p of each branch, which is why every branch must carry the same
/// hash: the distribution is what makes lane p of one branch belong beside lane p of the
/// next, and it survives because no row changes lane.
#[derive(Debug)]
pub(crate) struct GpuInterleave {
    kind: NodeKind,
    branches: Vec<Box<dyn GpuNode>>,
}

impl GpuInterleave {
    pub(crate) fn new(branches: Vec<Box<dyn GpuNode>>, schema: Schema) -> Self {
        new_interleave(branches, schema)
    }
}

/// Carries a root-adjacent limit's `skip`/`fetch`, because the interval belongs to the
/// crossing: it is a statement about which rows are worth moving over PCIe, and trimming
/// after the transfer ships an unbounded prefix to drop it.
#[derive(Debug)]
pub(crate) struct GpuUnload {
    kind: NodeKind,
    pub(crate) interval: Option<RowInterval>,
    input: Box<dyn GpuNode>,
}

impl GpuUnload {
    pub(crate) fn new(input: Box<dyn GpuNode>, interval: Option<RowInterval>) -> Self {
        Self {
            kind: NodeKind::Sink,
            interval,
            input,
        }
    }
}

/// One surviving row group, in file order. `index` is its index in the file, which is
/// what the scan passes to `set_row_groups` — survivors are post-pruning, so it is not
/// the position in this slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowGroupMeta {
    pub(crate) index: u32,
    pub(crate) rows: u64,
    /// Uncompressed, over the projected columns: what batches and lanes are sized by.
    pub(crate) bytes: u64,
    /// The same chunks compressed, as the file holds them: what a load reads and copies.
    pub(crate) compressed_bytes: u64,
}

/// How a lane's row groups are cut into batches. Three named forms rather than one number
/// with special values: which one a mode uses is a statement about the mode, and a target
/// of one byte reaching the same place would hide it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Batching {
    /// One batch per lane — the whole chunk arrives at once.
    Off,
    /// One batch per row group: the finest the mapping can express, since a row group is
    /// its minimum granularity, and the only form that needs no budget.
    PerRowGroup,
    /// Batches packed to the size the estimator solved for this source.
    Sized { target_batch_bytes: usize },
}

/// What one read of a scan's metadata tells the planner: the row groups it will read, and
/// whether each projected column has a NULL in any of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScanMetadata {
    /// The one file the groups below are numbered in. DataFusion's file groups are byte
    /// ranges rather than files, so several of them carry one path; a row-group index means
    /// nothing without the file it indexes, and the node reads its own from here.
    pub(crate) file: String,
    pub(crate) groups: Vec<RowGroupMeta>,
    /// Per projected column, in projection order. Declared nullability says nothing — every
    /// column in both benchmarks is declared nullable, primary keys included — so this is
    /// the statistic instead, and an absent count reads as "yes" rather than "no".
    pub(crate) can_be_null: Vec<bool>,
}

/// A limit's `skip`/`fetch`, carried by whichever node owns the interval: a mid-plan
/// `GpuLimit`, or the `GpuUnload` that absorbed a root-adjacent one. Intervals nest — each
/// counts the stream its own node is handed — and the spec's limit lowering rule says why
/// only the non-adjacent form ever arrives that way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowInterval {
    pub(crate) skip: u64,
    pub(crate) fetch: Option<u64>,
}

impl RowInterval {
    /// The row after the last one wanted, counting from the start of this node's stream.
    /// `None` is a pure offset: no prefix determines the answer, so it never satisfies.
    pub(crate) fn stop(&self) -> Option<u64> {
        self.fetch.map(|fetch| self.skip + fetch)
    }

    /// True once `seen` rows of this node's input leave no later row able to change the
    /// answer — what an unload is judged by.
    pub(crate) fn satisfied_by(&self, seen: u64) -> bool {
        self.stop().is_some_and(|stop| seen >= stop)
    }

    /// True once a limit has emitted `fetch` rows, whatever its skip: what it let through is
    /// counted, never what it was handed. `None` is a pure offset and never satisfies.
    pub(crate) fn satisfied_by_emitted(&self, emitted: u64) -> bool {
        self.fetch.is_some_and(|fetch| emitted >= fetch)
    }

    /// Which rows of the next batch are wanted, or `None` to release it uncalled. `seen`
    /// is how many rows of the stream have already gone past this node, which is a count
    /// across lanes and therefore the driver's rather than an executor's.
    pub(crate) fn range_of(&self, seen: u64, n_rows: u64) -> Option<RowRange> {
        interval::range_of(self, seen, n_rows)
    }

    /// This interval applied to what `inner` emits, as one interval over `inner`'s input:
    /// how a root limit and the cut DataFusion pushed into the scan beneath it become the
    /// unload's one interval.
    pub(crate) fn over(&self, inner: &RowInterval) -> RowInterval {
        interval::over(self, inner)
    }
}

/// `Box<dyn GpuNode>` to `Box<dyn Any>`, so a translated node that [`GpuNode::as_any`] has
/// already identified can be taken apart rather than only read. A blanket impl, so a node
/// kind gains it with no line of its own; `pub` because a supertrait is as public as its
/// trait, and `GpuNode` is the crate's.
pub trait IntoAnyBox {
    fn into_any_box(self: Box<Self>) -> Box<dyn Any>;
}

impl<T: Any> IntoAnyBox for T {
    fn into_any_box(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

/// What a plan node offers the driver and the validator.
pub trait GpuNode: std::fmt::Debug + IntoAnyBox {
    /// Layout and schema live inside the kind.
    fn kind(&self) -> &NodeKind;

    /// What a plan line and a validation message call this node. The registry is the
    /// mapping, so a node kind is named in one place; a node outside it — a hand-built
    /// one under test — says its own name rather than reaching a registry it is not in.
    fn name(&self) -> &'static str {
        node_name(self.as_any())
    }

    fn children(&self) -> Vec<&dyn GpuNode>;

    /// Checks children's schemas, partition topology, key distribution, sortedness and
    /// batch layout against this node's requirements, and captured column indices
    /// against child schemas. Runs before the generic structural rules, because a node
    /// can name the fix where a generic rule can only say what is wrong.
    fn validate_schemas_and_partitions(&self) -> Result<(), PlanError>;

    /// `Some` only where a limit's interval landed — see the limit lowering rule.
    fn row_interval(&self) -> Option<RowInterval> {
        None
    }

    /// What makes two nodes one to a walk over several roots: `Some` only for a
    /// [`SharedSource`], whose clones all carry the same key. Every other node is itself, by
    /// address.
    fn sharing_key(&self) -> Option<usize> {
        None
    }

    /// The one downcast point. Consumers that need a node's own parameters — the
    /// renderer, a backend's executor match, the serializer — go through
    /// [`as_node_ref`] rather than downcasting here.
    fn as_any(&self) -> &dyn Any;
}

/// One edge into a node: the parent reading it, and which of the parent's children it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Reader {
    pub(crate) parent: usize,
    pub(crate) slot: usize,
}

/// A node as [`PlanDag`] numbers it. `children` are indices, in the node's own order, and may
/// repeat one — a join reading one source on both sides; `readers` are in first-seen order,
/// one per edge, and empty only at a root.
#[derive(Debug)]
pub(crate) struct DagNode<'a> {
    pub(crate) node: &'a dyn GpuNode,
    pub(crate) children: Vec<usize>,
    pub(crate) readers: Vec<Reader>,
    /// Counted when the first visit ends, so every reader's is above it.
    pub(crate) post_order: usize,
    /// The longest path to a root, so every reader is strictly lower than what it reads.
    pub(crate) height: u32,
}

/// The plan as every walk over several roots sees it: indexed in first-visit pre-order, the
/// roots walked in the order given, each node once however many parents read it. On a tree
/// the numbers are the recursive walk's. The rules are `llm-wiki/architecture.md`, "Traits".
#[derive(Debug)]
pub(crate) struct PlanDag<'a> {
    pub(crate) nodes: Vec<DagNode<'a>>,
    pub(crate) roots: Vec<usize>,
}

impl<'a> PlanDag<'a> {
    pub(crate) fn of(roots: &[&'a dyn GpuNode]) -> PlanDag<'a> {
        dag::of(roots)
    }

    /// Indices in post-order: every child before any node that reads it.
    pub(crate) fn in_post_order(&self) -> Vec<usize> {
        dag::in_post_order(self)
    }

    /// `node` and the nodes all of whose paths to a root pass through it, ascending. On a
    /// tree, its subtree; on a DAG, not contiguous — a node also read from outside is not in.
    pub(crate) fn region_of_node(&self, node: usize) -> Vec<usize> {
        dag::region_of_node(self, node)
    }

    /// What a hold on the edge `(parent, slot)` covers: the nodes all of whose paths to a root
    /// pass through it, ascending, deciding nothing through a `GpuHoldBuffer` — the buffer
    /// joins as any node does, and what lies only below it is not held. `parent` is not one.
    /// On a tree with no buffer, the subtree below that edge.
    pub(crate) fn region_of_edge(&self, parent: usize, slot: usize) -> Vec<usize> {
        dag::region_of_edge(self, parent, slot)
    }

    /// [`Self::region_of_node`] stopping at buffers as [`Self::region_of_edge`] does: what a
    /// hold on a whole root covers when the hold lifts.
    pub(crate) fn held_region_of_node(&self, node: usize) -> Vec<usize> {
        dag::held_region_of_node(self, node)
    }

    pub(crate) fn is_buffer(&self, node: usize) -> bool {
        dag::is_buffer(self, node)
    }
}

/// Every node kind, as a borrow of the concrete node. Adding a node is one line here and
/// an exhaustive match everywhere it is consumed — the renderer, a backend's executor
/// match, the serializer — rather than a downcast chain per consumer.
pub(crate) enum NodeRef<'a> {
    LoadParquet(&'a GpuLoadParquet),
    // Nothing but the schema its kind carries, so no consumer reads the borrow.
    #[allow(dead_code)]
    Empty(&'a GpuEmpty),
    Filter(&'a GpuFilter),
    Project(&'a GpuProject),
    Sort(&'a GpuSort),
    CoalesceAllBatches(&'a GpuCoalesceAllBatches),
    AccumulateBatchesAndSort(&'a GpuAccumulateBatchesAndSort),
    Limit(&'a GpuLimit),
    Aggregate(&'a GpuAggregate),
    AggregateBatches(&'a GpuAggregateBatches),
    Join(&'a GpuHashJoin),
    CrossJoin(&'a GpuCrossJoin),
    NestedLoopJoin(&'a GpuNestedLoopJoin),
    // These three nodes are nothing but their children, so no consumer reads the borrow;
    // it stays so the enum is one line per node kind, matched exhaustively.
    #[allow(dead_code)]
    MergePartitions(&'a GpuMergePartitions),
    EmitPartitions(&'a GpuEmitPartitions),
    MergeSortedPartitions(&'a GpuMergeSortedPartitions),
    #[allow(dead_code)]
    Union(&'a GpuUnion),
    #[allow(dead_code)]
    Interleave(&'a GpuInterleave),
    // Nothing but its child, as the routing nodes are.
    #[allow(dead_code)]
    HoldBuffer(&'a GpuHoldBuffer),
    Unload(&'a GpuUnload),
}

pub(crate) fn as_node_ref(node: &dyn GpuNode) -> NodeRef<'_> {
    node_ref_of(node.as_any())
}

/// The registry without its panic, for the generic validation pass: a node it does not
/// know is a hand-built one under test, which declares none of the parameters that pass
/// reads. Every consumer of those parameters goes through `as_node_ref` instead.
pub(crate) fn try_as_node_ref(node: &dyn GpuNode) -> Option<NodeRef<'_>> {
    try_node_ref_of(node.as_any())
}

/// Off the erased value rather than the node, so a node can reach the registry from a
/// default trait method — where `Self` is not yet known to be sized.
fn node_ref_of(any: &dyn std::any::Any) -> NodeRef<'_> {
    try_node_ref_of(any).expect("a plan node outside the registry reached a consumer of it")
}

fn try_node_ref_of(any: &dyn std::any::Any) -> Option<NodeRef<'_>> {
    if let Some(n) = any.downcast_ref::<GpuLoadParquet>() {
        Some(NodeRef::LoadParquet(n))
    } else if let Some(n) = any.downcast_ref::<GpuEmpty>() {
        Some(NodeRef::Empty(n))
    } else if let Some(n) = any.downcast_ref::<GpuFilter>() {
        Some(NodeRef::Filter(n))
    } else if let Some(n) = any.downcast_ref::<GpuProject>() {
        Some(NodeRef::Project(n))
    } else if let Some(n) = any.downcast_ref::<GpuSort>() {
        Some(NodeRef::Sort(n))
    } else if let Some(n) = any.downcast_ref::<GpuCoalesceAllBatches>() {
        Some(NodeRef::CoalesceAllBatches(n))
    } else if let Some(n) = any.downcast_ref::<GpuAccumulateBatchesAndSort>() {
        Some(NodeRef::AccumulateBatchesAndSort(n))
    } else if let Some(n) = any.downcast_ref::<GpuLimit>() {
        Some(NodeRef::Limit(n))
    } else if let Some(n) = any.downcast_ref::<GpuAggregate>() {
        Some(NodeRef::Aggregate(n))
    } else if let Some(n) = any.downcast_ref::<GpuAggregateBatches>() {
        Some(NodeRef::AggregateBatches(n))
    } else if let Some(n) = any.downcast_ref::<GpuHashJoin>() {
        Some(NodeRef::Join(n))
    } else if let Some(n) = any.downcast_ref::<GpuCrossJoin>() {
        Some(NodeRef::CrossJoin(n))
    } else if let Some(n) = any.downcast_ref::<GpuNestedLoopJoin>() {
        Some(NodeRef::NestedLoopJoin(n))
    } else if let Some(n) = any.downcast_ref::<GpuMergePartitions>() {
        Some(NodeRef::MergePartitions(n))
    } else if let Some(n) = any.downcast_ref::<GpuEmitPartitions>() {
        Some(NodeRef::EmitPartitions(n))
    } else if let Some(n) = any.downcast_ref::<GpuMergeSortedPartitions>() {
        Some(NodeRef::MergeSortedPartitions(n))
    } else if let Some(n) = any.downcast_ref::<GpuUnion>() {
        Some(NodeRef::Union(n))
    } else if let Some(n) = any.downcast_ref::<GpuInterleave>() {
        Some(NodeRef::Interleave(n))
    } else if let Some(n) = any.downcast_ref::<GpuHoldBuffer>() {
        Some(NodeRef::HoldBuffer(n))
    } else {
        any.downcast_ref::<GpuUnload>().map(NodeRef::Unload)
    }
}

/// Which executor trait drives a node. Read before an executor exists, since runnability
/// asks for it, so it is derived from the node rather than from what a backend returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecutorCategory {
    Source,
    Exec,
    BatchAccumulator,
    PartitionAccumulator,
    PartitionEmitter,
    Join,
    BatchForwarder,
    /// A `GpuHoldBuffer`: a per-lane store the driver keeps, with no executor.
    HoldBuffer,
    Unload,
}

impl ExecutorCategory {
    /// One instance per (node, lane); the rest are one per node, being the cross-lane
    /// points. A forwarder has no executor at all — the driver owns its rotation.
    pub(crate) fn is_lane_scoped(&self) -> bool {
        matches!(
            self,
            Self::Source | Self::Exec | Self::BatchAccumulator | Self::Join | Self::Unload
        )
    }
}

/// Off the registry rather than beside it: the node set and the category set are one
/// mapping, and a second source of truth for it is a second thing to keep true.
pub(crate) fn category_of(node: &dyn GpuNode) -> ExecutorCategory {
    match as_node_ref(node) {
        NodeRef::LoadParquet(_) | NodeRef::Empty(_) => ExecutorCategory::Source,
        NodeRef::Filter(_) | NodeRef::Project(_) | NodeRef::Sort(_) => ExecutorCategory::Exec,
        NodeRef::Aggregate(_)
        | NodeRef::CoalesceAllBatches(_)
        | NodeRef::AccumulateBatchesAndSort(_)
        | NodeRef::AggregateBatches(_)
        | NodeRef::Limit(_) => ExecutorCategory::BatchAccumulator,
        NodeRef::MergeSortedPartitions(_) => ExecutorCategory::PartitionAccumulator,
        NodeRef::EmitPartitions(_) => ExecutorCategory::PartitionEmitter,
        NodeRef::Join(_) | NodeRef::CrossJoin(_) | NodeRef::NestedLoopJoin(_) => {
            ExecutorCategory::Join
        }
        NodeRef::MergePartitions(_) | NodeRef::Union(_) | NodeRef::Interleave(_) => {
            ExecutorCategory::BatchForwarder
        }
        NodeRef::HoldBuffer(_) => ExecutorCategory::HoldBuffer,
        NodeRef::Unload(_) => ExecutorCategory::Unload,
    }
}

/// What a node is called, in a plan line and in the validation message that names it.
/// No `Exec` suffix: these are not DataFusion nodes, and after the wire-format rename a
/// line from either family says which of the two produced it without a caption.
pub(crate) fn node_name(any: &dyn std::any::Any) -> &'static str {
    match node_ref_of(any) {
        NodeRef::LoadParquet(_) => "GpuLoadParquet",
        NodeRef::Empty(_) => "GpuEmpty",
        NodeRef::Filter(_) => "GpuFilter",
        NodeRef::Project(_) => "GpuProject",
        NodeRef::Sort(_) => "GpuSort",
        NodeRef::CoalesceAllBatches(_) => "GpuCoalesceAllBatches",
        NodeRef::AccumulateBatchesAndSort(_) => "GpuAccumulateBatchesAndSort",
        NodeRef::Limit(_) => "GpuLimit",
        NodeRef::Aggregate(_) => "GpuAggregate",
        NodeRef::AggregateBatches(_) => "GpuAggregateBatches",
        NodeRef::Join(_) => "GpuHashJoin",
        NodeRef::CrossJoin(_) => "GpuCrossJoin",
        NodeRef::NestedLoopJoin(_) => "GpuNestedLoopJoin",
        NodeRef::MergePartitions(_) => "GpuMergePartitions",
        NodeRef::EmitPartitions(_) => "GpuEmitPartitions",
        NodeRef::MergeSortedPartitions(_) => "GpuMergeSortedPartitions",
        NodeRef::Union(_) => "GpuUnion",
        NodeRef::Interleave(_) => "GpuInterleave",
        NodeRef::HoldBuffer(_) => "GpuHoldBuffer",
        NodeRef::Unload(_) => "GpuUnload",
    }
}

/// The aggregators a body declares over a state schema, in the order their state columns
/// appear. One rule, read by the recipe writer for the wire and by the CPU backend for
/// DataFusion — a second copy of it would be a second answer to which column is whose.
pub(crate) fn state_funcs<'a>(
    body: &'a AggregateBody,
    state: &'a Schema,
) -> Result<Vec<StateFunc<'a>>, PlanError> {
    aggregate::state_funcs(body, state)
}

/// The finalize as the project it becomes: the group keys straight through, then one
/// expression per aggregate output column, named as the node declares its output.
///
/// A project replaces the row, so the finalize list alone would answer with the finalized
/// columns and no keys to read them by. Both the width and the key positions are checked
/// rather than assumed: the keys are taken by position, so a state whose first columns are
/// not the keys would pass the width check and project state columns as keys.
pub(crate) fn finalize_columns(
    body: &AggregateBody,
    state: &Schema,
    output: &Schema,
) -> Result<Vec<NamedExpr>, PlanError> {
    aggregate::finalize_columns(body, state, output)
}

/// Whether a join owes rows only its last probe batch can settle — what a session's
/// `join_finish` answers for: Left, Full and the build-side semi family.
pub(crate) fn needs_finish(join_type: JoinType) -> bool {
    join::needs_finish(join_type)
}

/// What a join session holds besides its build batch, for `rows` build rows (design §4.3):
/// a keyed join's hash table, 16 bytes a row; RightSemi and RightAnti's distinct build keys,
/// at `distinct_key_width` a row; and `matched`, a byte a row, for the five that finish. The
/// planner's resident model and the device's accountant both read this.
pub(crate) fn session_bytes(
    join_type: JoinType,
    keyed: bool,
    distinct_key_width: u64,
    rows: u64,
) -> u64 {
    join::session_bytes(join_type, keyed, distinct_key_width, rows)
}

/// A column's bytes per row as the join session counts them: its fixed width on the device,
/// and 16 for a variable-width one. The device backend prices a residual by it, so a
/// rust-only build has no caller.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn width_on_device(data_type: &DataType) -> u64 {
    join::width_on_device(data_type)
}

/// The sides whose unmatched rows are never emitted, as `(build, probe)`: there a NULL key
/// matches nothing, so it is dropped before the shuffle rather than skewing a lane (#137).
pub(crate) fn null_key_droppable(join_type: JoinType) -> (bool, bool) {
    join::null_key_droppable(join_type)
}

/// The sides whose rows a join type emits unpadded; the rest come out nullable.
pub(crate) fn unpadded_sides(join_type: JoinType) -> &'static [JoinSide] {
    join::unpadded_sides(join_type)
}

/// Each key pair names a column on each side.
pub(crate) fn check_keys(
    keys: &[(u32, u32)],
    build: &Schema,
    probe: &Schema,
) -> Result<(), PlanError> {
    join::check_keys(keys, build, probe)
}

/// Each projected ordinal is inside the table the join type emits.
pub(crate) fn check_projection(
    node: &str,
    join_type: JoinType,
    projection: Option<&Vec<u32>>,
    build: &Schema,
    probe: &Schema,
) -> Result<(), PlanError> {
    join::check_projection(node, join_type, projection, build, probe)
}

/// Each residual column names a column of its own side, under its own name.
pub(crate) fn check_filter_columns(
    node: &str,
    filter: &Expr,
    columns: &[JoinFilterColumn],
    build: &Schema,
    probe: &Schema,
) -> Result<(), PlanError> {
    join::check_filter_columns(node, filter, columns, build, probe)
}

/// Whether a join whose build side holds no row — no batch, or batches of none — owes no
/// rows at all.
///
/// True where every output row is built from a build row, so an empty build side is an
/// empty answer and the driver drops the lane's probe batches without a call. False for the
/// three types that preserve unmatched PROBE rows: what they owe is the probe side, padded or
/// not.
pub(crate) fn empty_build_owes_nothing(join_type: JoinType) -> bool {
    join::empty_build_owes_nothing(join_type)
}

/// How many columns a join emits before any projection of its own — the count half of
/// [`emits`], which is the same fact its carry-over rule reads.
pub(crate) fn emitted_columns(join_type: JoinType, build: usize, probe: usize) -> usize {
    join::emitted_columns(join_type, build, probe)
}

/// The sides whose columns a join type emits, as `(build, probe)`; a mark comes after both.
pub(crate) fn emitted_sides(join_type: JoinType) -> (bool, bool) {
    join::emitted_sides(join_type)
}

pub(crate) fn resolve(name: &str) -> Result<AggSpec, PlanError> {
    aggregates::resolve(name)
}

pub(crate) fn decomposition(func: AggFunc) -> Decomposition {
    aggregates::decomposition(func)
}

/// The expression that turns merged state into the aggregate's output column. A rename
/// for the five simple aggregates, a divide for `avg`, and a `CASE` over a `sqrt` for
/// the Welford pair — all of them ordinary IR, which is what replaces the hardwired
/// `avg_div` and `std_finalize` arms.
pub(crate) fn finalize(spec: AggSpec, state: &[Field], state_at: u32, out_type: &DataType) -> Expr {
    aggregates::finalize(spec, state, state_at, out_type)
}

/// Post-order, so a child's complaint comes before its parent's.
///
/// Public because the planner is not the only thing that builds a tree: a test that
/// rewrites a planned one into a shape no planner emits needs the same check the planner
/// ran, and the driver does not make it — [`check_canonical_form_of_roots`] is all it asks for.
pub(crate) fn validate(root: &dyn GpuNode) -> Result<(), PlanError> {
    validate_roots(&[root])
}

/// [`validate`] over a plan with several roots, each node checked once. No root is given
/// twice, every root is a `GpuUnload`, and no `GpuUnload` is anything but a root. Every edge
/// into a join's held probe region from a producer outside it ends at a `GpuHoldBuffer`, or
/// the plan is refused as [`PlanError::UnbufferedHold`].
pub(crate) fn validate_roots(roots: &[&dyn GpuNode]) -> Result<(), PlanError> {
    validate::validate_roots(roots)
}

/// The one check a plan with several roots passes before it runs: [`validate_roots`], then
/// [`validate_cap`], then that no holds wait on each other ([`PlanError::HoldCycle`]). `cap`
/// is how many roots may run at once.
// The entry point that runs several roots is its caller, and only tests run several yet.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn validate_dag(
    roots: &[&dyn GpuNode],
    cap: Option<NonZeroUsize>,
) -> Result<(), PlanError> {
    validate::validate_dag(roots, cap)
}

/// Under a cap of `k` below the root count, every root of ordinal `k` or above waits for
/// admission, and its region stopping at buffers is a hold: an edge into it from outside ends
/// at a `GpuHoldBuffer`, or the plan is refused as [`PlanError::UnbufferedHold`] naming the
/// root. A shared source a waiting root reads is outside its region, so it runs on into the
/// buffer. What lies below such a buffer runs while the root waits, so it must hold no
/// state: an accumulator there is refused as [`PlanError::UncappedAccumulator`].
// query-fuser calls it on its own; `validate_dag` reaches the same rule inside `validate`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn validate_cap(
    roots: &[&dyn GpuNode],
    cap: Option<NonZeroUsize>,
) -> Result<(), PlanError> {
    validate::validate_cap(roots, cap)
}

/// Whether `node` keeps state that grows with what it is fed: an accumulator or a join. A root
/// waiting for the cap may have none below its buffers ([`validate_cap`]).
#[allow(dead_code)] // caller: prototypes::fuser, outside a release build
pub(crate) fn holds_state(node: &dyn GpuNode) -> bool {
    validate::holds_state(node)
}

/// The canonical-form rules a driver needs to have been applied before it runs, so a mock
/// plan meets the same refusal a planned one would; one root or several.
pub(crate) fn check_canonical_form_of_roots(roots: &[&dyn GpuNode]) -> Result<(), PlanError> {
    validate::check_canonical_form_of_roots(roots)
}

/// What the plan promised its caller. The layer's contract is that the rows it hands back
/// are the ones DataFusion planned, and nothing else states it: every node below is
/// checked against its own children, so a whole tree can be internally consistent and
/// answer a different query.
pub(crate) fn check_output_schema(
    root: &dyn GpuNode,
    planned: &ArrowSchema,
) -> Result<(), PlanError> {
    validate::check_output_schema(root, planned)
}
