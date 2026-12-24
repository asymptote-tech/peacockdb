//! What `executors_for` builds, and what the executors it built report holding.
//!
//! The category claim is the one the driver cannot make for itself: it checks the category
//! it was handed against the node's, so a backend that builds the wrong executor is caught
//! at run time and named — but only for a node some plan actually reaches. Every node kind
//! is asked here instead.

use super::*;
use crate::executor::Backend;
use crate::executor::CpuBackend;
use crate::executor::Executor;
use crate::executor::cpu_backend::CpuJoin;
use crate::plan::ColumnOrder;
use crate::plan::RowInterval;
use crate::plan::{
    ExecutorCategory, GpuAccumulateBatchesAndSort, GpuAggregate, GpuAggregateBatches,
    GpuCoalesceAllBatches, GpuCrossJoin, GpuEmitPartitions, GpuEmpty, GpuFilter, GpuHashJoin,
    GpuInterleave, GpuLimit, GpuMergePartitions, GpuMergeSortedPartitions, GpuNestedLoopJoin,
    GpuProject, GpuSort, GpuUnion, GpuUnload, NodeRef, as_node_ref, category_of,
};
use crate::plan::{JoinFilterColumn, JoinSide};
use crate::tests::plans::planned_groups;
use datafusion::common::JoinType;

/// A stub input with a layout stated, since a join's two sides differ in exactly that.
fn given(fields: &[(&str, DataType)], batches: BatchLayout) -> Box<dyn GpuNode> {
    Given::of(columns(fields), batches)
}

fn streaming() -> Box<dyn GpuNode> {
    given(&GROUPED, BatchLayout::MultipleBatches)
}

fn one_batch() -> Box<dyn GpuNode> {
    given(&GROUPED, BatchLayout::SingleBatch)
}

fn order() -> ColumnOrder {
    ColumnOrder {
        column: 1,
        ascending: true,
        nulls_first: false,
    }
}

/// One node of every kind that reaches a backend. The scan is not here: it opens its file
/// when it is built, so it is proved in `source.rs`, over a parquet that exists.
fn every_kind() -> Vec<Box<dyn GpuNode>> {
    let merged: Box<dyn GpuNode> = Box::new(GpuMergeSortedPartitions::new(
        given(&GROUPED, BatchLayout::MultipleBatches),
        vec![order()],
        None,
    ));
    vec![
        Box::new(GpuFilter::new(
            streaming(),
            greater_than_value(0),
            None,
            columns(&GROUPED),
        )),
        Box::new(GpuProject::new(
            streaming(),
            vec![NamedExpr {
                expr: Expr::column(0, "k"),
                name: "k".to_string(),
            }],
            columns(&[GROUPED[0].clone()]),
        )),
        Box::new(GpuSort::new(streaming(), vec![order()], None)),
        Box::new(GpuAggregate::new(
            streaming(),
            summing(),
            summed_state(),
            summed_state(),
        )),
        Box::new(GpuAggregateBatches::new(
            given_schema(summed_state()),
            merging(),
            summed_state(),
            summed_state(),
        )),
        Box::new(GpuCoalesceAllBatches::new(streaming())),
        Box::new(GpuAccumulateBatchesAndSort::new(
            streaming(),
            vec![order()],
            None,
        )),
        Box::new(GpuLimit::new(
            streaming(),
            RowInterval {
                skip: 0,
                fetch: Some(1),
            },
        )),
        merged,
        Box::new(GpuEmitPartitions::new(streaming(), vec![0], 2)),
        Box::new(GpuHashJoin::new(
            one_batch(),
            streaming(),
            JoinType::Inner,
            vec![(0, 0)],
            None,
            Vec::new(),
            false,
            None,
            columns(&[GROUPED, GROUPED].concat()),
        )),
        Box::new(GpuCrossJoin::new(
            one_batch(),
            one_batch(),
            None,
            columns(&[GROUPED, GROUPED].concat()),
        )),
        Box::new(GpuNestedLoopJoin::new(
            one_batch(),
            one_batch(),
            JoinType::Inner,
            Expr::binary(
                Expr::column(0, "v"),
                BinaryOp::Gt,
                Expr::column(1, "v"),
                DataType::Boolean,
            ),
            vec![
                JoinFilterColumn {
                    side: JoinSide::Build,
                    index: 1,
                },
                JoinFilterColumn {
                    side: JoinSide::Probe,
                    index: 1,
                },
            ],
            None,
            columns(&[GROUPED, GROUPED].concat()),
        )),
        Box::new(GpuMergePartitions::new(streaming())),
        Box::new(GpuUnion::new(
            vec![streaming(), streaming()],
            columns(&GROUPED),
        )),
        Box::new(GpuInterleave::new(
            vec![streaming(), streaming()],
            columns(&GROUPED),
        )),
        Box::new(GpuUnload::new(streaming(), None)),
        Box::new(GpuEmpty::new(columns(&GROUPED))),
        Box::new(crate::plan::new_hold_buffer(streaming())),
    ]
}

/// A stub input over a state schema, which is what a merge reads.
fn given_schema(schema: Schema) -> Box<dyn GpuNode> {
    Given::of(schema, BatchLayout::MultipleBatches)
}

/// One sum over the value column, grouped by the key — the smallest body there is, since
/// what is under test is which executor gets built.
fn summing() -> AggregateBody {
    sum_over(1, "v")
}

/// The same sum a column later: a merge reads the state its child emitted, where column 1
/// is that sum rather than the value it came from.
fn merging() -> AggregateBody {
    sum_over(1, "sum(v)")
}

fn sum_over(column: u32, name: &str) -> AggregateBody {
    AggregateBody {
        group_by: vec![Expr::column(0, "k")],
        grouping_sets: Vec::new(),
        null_exprs: Vec::new(),
        aggs: vec![AggCall {
            func: PlanAgg::Sum,
            args: vec![Expr::column(column, name)],
            outputs: vec![Field::new("sum(v)", DataType::Int64, true)],
        }],
        finalize: None,
    }
}

fn summed_state() -> Schema {
    state_of(
        &[("k", DataType::Utf8), ("sum(v)", DataType::Int64)],
        1,
        None,
    )
}

fn greater_than_value(bound: i64) -> Expr {
    Expr::binary(
        Expr::column(1, "v"),
        BinaryOp::Gt,
        Expr::Literal(ScalarValue::Int64(Some(bound))),
        DataType::Boolean,
    )
}

/// A number per node kind, from an exhaustive match, so the hand-written list below is
/// answerable: a variant added to `NodeRef` fails to compile here rather than going
/// quietly untested.
fn node_kind(node: &dyn GpuNode) -> u8 {
    match as_node_ref(node) {
        NodeRef::LoadParquet(_) => LOAD_PARQUET,
        NodeRef::Filter(_) => 1,
        NodeRef::Project(_) => 2,
        NodeRef::Sort(_) => 3,
        NodeRef::Aggregate(_) => 4,
        NodeRef::CoalesceAllBatches(_) => 5,
        NodeRef::AccumulateBatchesAndSort(_) => 6,
        NodeRef::AggregateBatches(_) => 7,
        NodeRef::Limit(_) => 8,
        NodeRef::MergeSortedPartitions(_) => 9,
        NodeRef::EmitPartitions(_) => 10,
        NodeRef::Join(_) => 11,
        NodeRef::CrossJoin(_) => 12,
        NodeRef::NestedLoopJoin(_) => 13,
        NodeRef::MergePartitions(_) => 14,
        NodeRef::Union(_) => 15,
        NodeRef::Interleave(_) => 16,
        NodeRef::Unload(_) => 17,
        NodeRef::Empty(_) => 18,
        NodeRef::HoldBuffer(_) => 19,
    }
}

const LOAD_PARQUET: u8 = 0;
const NODE_KINDS: u8 = 20;

fn category_built(node: &dyn GpuNode) -> ExecutorCategory {
    CpuBackend::executors_for(&ctx(), node, 0, 0, planned_groups(node, 0))
        .expect("this backend implements every node kind")
        .category()
}

/// The aggregate here is the one node kind the list holds twice — `GpuAggregate` and
/// `GpuAggregateBatches` are different kinds — so the cover is over kinds, not over the
/// list's length.
#[test]
fn the_hand_written_list_holds_every_node_kind_but_the_scan() {
    let covered: std::collections::BTreeSet<u8> = every_kind()
        .iter()
        .map(|node| node_kind(node.as_ref()))
        .collect();
    let expected: std::collections::BTreeSet<u8> = (0..NODE_KINDS)
        .filter(|kind| *kind != LOAD_PARQUET)
        .collect();
    assert_eq!(
        covered, expected,
        "a node kind exists that this file does not build; the scan is the one exception, \
         and it is built in source.rs over a parquet that exists"
    );
}

#[test]
fn every_node_kind_builds_the_executor_its_category_names() {
    for node in every_kind() {
        assert_eq!(
            category_built(node.as_ref()),
            category_of(node.as_ref()),
            "{} built an executor of another category",
            node.name()
        );
    }
}

/// The accountant reads `scratch_bytes` BEFORE the call, so a transient charged for a read
/// that never happens refuses a query that fits. The build-side semi family's probe call
/// answers nothing, and the build side it reads is the one the residency already counts.
#[test]
fn a_build_side_semi_joins_probe_is_not_charged_the_build_side() {
    let build = grouped(vec![Some("a"), Some("b")], vec![Some(1), Some(2)]);
    let build_bytes = build.record_batch().get_array_memory_size();
    assert!(build_bytes > 0, "a build side with rows costs something");

    let semi = CpuJoin::hash(
        &semi_join(JoinType::LeftSemi),
        &columns(&GROUPED).fields,
        &columns(&GROUPED).fields,
        ctx(),
    )
    .expect("a semi join builds");
    let (probing, _) = semi.set_build(Some(build)).expect("the build side is set");
    assert_eq!(
        probing.scratch_bytes(2, 64),
        64,
        "a probe call transiently costs the batch"
    );
    assert_eq!(
        probing.resident_bytes(),
        build_bytes,
        "and the build side is held until the join is done"
    );
}

/// An Inner join's probe call is charged its batch alone: the stream hashed the build side
/// once and holds it, which the residency already counts, so charging it again per call
/// would count one table twice.
#[test]
fn an_inner_joins_probe_is_charged_only_its_batch() {
    let build = grouped(vec![Some("a"), Some("b")], vec![Some(1), Some(2)]);
    let build_bytes = build.record_batch().get_array_memory_size();
    let inner = CpuJoin::hash(
        &semi_join(JoinType::Inner),
        &columns(&GROUPED).fields,
        &columns(&GROUPED).fields,
        ctx(),
    )
    .expect("an inner join builds");
    let (probing, _) = inner.set_build(Some(build)).expect("the build side is set");
    assert_eq!(probing.scratch_bytes(2, 64), 64);
    assert_eq!(probing.resident_bytes(), build_bytes);
}

/// A mid-plan limit holds nothing between calls, whatever its offset — which is the whole
/// point of the slice symbol: the rows before its start are released where they stand
/// rather than accumulated until the interval opens.
///
/// Red if the limit ever accumulates: a skip of 3 over a batch of 2 would hold that batch.
#[test]
fn a_limit_holds_nothing_between_calls_whatever_its_offset() {
    for skip in [0, 3, 1_000] {
        let node = GpuLimit::new(
            streaming(),
            RowInterval {
                skip,
                fetch: Some(2),
            },
        );
        let mut limit = CpuAccumulator::limit(&node);
        assert_eq!(
            limit.resident_bytes(),
            0,
            "before any batch, at skip {skip}"
        );
        let (_, _) = limit
            .accumulate_and_fetch(grouped(vec![Some("a"), Some("b")], vec![Some(1), Some(2)]))
            .expect("the arrival is accepted");
        assert_eq!(limit.resident_bytes(), 0, "and after one, at skip {skip}");
    }
}

/// The one input the narrowing cast exists for. Arrow's safe cast answers a value that
/// does not fit with a NULL, and a NULL in a sum column cannot be told from one the data
/// had — so this path uses the unsafe cast and the query ends instead.
///
/// Red with `safe: true`: the batch comes back with a NULL and no error at all.
#[test]
fn a_state_value_too_large_for_its_declared_precision_ends_the_query() {
    use datafusion::arrow::array::Decimal128Array;
    let wide = Arc::new(ArrowSchema::new(vec![Field::new(
        "sum(v)",
        DataType::Decimal128(38, 2),
        true,
    )]));
    let declared = Arc::new(ArrowSchema::new(vec![Field::new(
        "sum(v)",
        DataType::Decimal128(5, 2),
        true,
    )]));
    let column: ArrayRef = Arc::new(
        Decimal128Array::from(vec![Some(123_456_789_i128)])
            .with_precision_and_scale(38, 2)
            .expect("a wide decimal"),
    );
    let batch = RecordBatch::try_new(wide, vec![column]).expect("one column");
    let refused = super::super::declared_as(batch, &declared).expect_err("it does not fit");
    assert!(
        refused.message.contains("sum(v)") && refused.message.contains("Decimal128(5, 2)"),
        "{}",
        refused.message
    );
}

/// #227: a NULL where the node declares the column non-nullable is refused, naming the column
/// and how many.
///
/// Arrow's own `try_new` already refuses this when the two schemas differ, but it names the
/// whole pair of schemas and buries the cause in a debug dump two hundred characters long. The
/// declaration is what the device is sent and what every node above reads, so the message a
/// reader gets for it is the one thing standing between "this column has a NULL it may not
/// have" and a schema diff nobody finishes.
#[test]
fn a_null_in_a_column_declared_non_nullable_is_refused_by_name() {
    use datafusion::arrow::array::Int32Array;
    let declared = Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int32,
        false,
    )]));
    let nullable = Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int32,
        true,
    )]));
    let column: ArrayRef = Arc::new(Int32Array::from(vec![Some(1), None]));
    let batch = RecordBatch::try_new(nullable, vec![column]).expect("one column");
    let refused = super::super::declared_as(batch, &declared)
        .expect_err("k is declared non-nullable and holds a NULL");
    assert!(
        refused.message.contains('k')
            && refused.message.contains("non-nullable")
            && refused.message.contains("#227"),
        "{}",
        refused.message
    );
}

/// The rule itself, which is where the equal-schema case is reachable.
///
/// `declared_as` returns early when the batch's schema EQUALS the declaration, and that early
/// return used to skip every check — but a batch whose schema says non-nullable cannot hold a
/// NULL in the first place, because arrow validates that at construction. So the hole is not
/// reachable through a `RecordBatch` at all, and testing it through one is impossible rather
/// than merely awkward. The rule is a function over the columns and the declaration, checked
/// here directly and called by `declared_as` AHEAD of its early return: the columns are what
/// a kernel hands over, and the declaration is the claim being checked.
#[test]
fn the_nullability_rule_names_every_column_that_breaks_it_and_how_many() {
    use datafusion::arrow::array::{Int32Array, StringArray};
    let declared = Arc::new(ArrowSchema::new(vec![
        Field::new("k", DataType::Int32, false),
        Field::new("ok", DataType::Int32, true),
        Field::new("s", DataType::Utf8, false),
    ]));
    let clean: Vec<ArrayRef> = vec![
        Arc::new(Int32Array::from(vec![1, 2])),
        Arc::new(Int32Array::from(vec![Some(1), None])),
        Arc::new(StringArray::from(vec!["a", "b"])),
    ];
    assert_eq!(
        super::super::nulls_where_none_declared(&clean, &declared),
        None,
        "a NULL in the column that declares one is not a violation"
    );
    let dirty: Vec<ArrayRef> = vec![
        Arc::new(Int32Array::from(vec![Some(1), None])),
        Arc::new(Int32Array::from(vec![Some(1), None])),
        Arc::new(StringArray::from(vec![None, None] as Vec<Option<&str>>)),
    ];
    let said =
        super::super::nulls_where_none_declared(&dirty, &declared).expect("two columns break it");
    // BOTH columns, with their counts: a message naming the first one found would have the
    // reader fix it and run again to meet the second.
    assert!(said.contains("k holds 1"), "{said}");
    assert!(said.contains("s holds 2"), "{said}");
    assert!(
        !said.contains("ok holds"),
        "the nullable column is not named: {said}"
    );
    assert!(said.contains("#227"), "{said}");
}

/// A batch holding more columns than the declaration names is refused for the count, not for a
/// NULL — because at a differing count, column *i* is not field *i*'s column.
///
/// The rule is positional, so it reads a violation off a pairing that is not the declared one:
/// here the batch's own `p_id` is clean and the column sitting at `p_id`'s ordinal is another
/// column entirely. A refusal naming `p_id` would send a reader after a NULL that is not there
/// and hide the fault that is — which is what the two nested-loop `bug_` cases in the device
/// rung see, where the CPU drops a join's projection and answers with every column.
#[test]
fn a_batch_with_more_columns_than_the_declaration_is_refused_for_the_count() {
    use datafusion::arrow::array::Int32Array;
    let declared = Arc::new(ArrowSchema::new(vec![Field::new(
        "p_id",
        DataType::Int32,
        false,
    )]));
    let wider = Arc::new(ArrowSchema::new(vec![
        Field::new("dropped", DataType::Int32, true),
        Field::new("p_id", DataType::Int32, false),
    ]));
    let columns: Vec<ArrayRef> = vec![
        Arc::new(Int32Array::from(vec![Some(1), None])),
        Arc::new(Int32Array::from(vec![1, 2])),
    ];
    let batch = RecordBatch::try_new(wider, columns).expect("two columns");
    let refused = super::super::declared_as(batch, &declared)
        .expect_err("one declared field against two columns");
    assert!(
        refused.message.contains("must match number of fields"),
        "{}",
        refused.message
    );
    assert!(
        !refused.message.contains("#227"),
        "the count is the fault, not a NULL: {}",
        refused.message
    );
}

fn semi_join(join_type: JoinType) -> GpuHashJoin {
    let output = match join_type {
        JoinType::LeftSemi => columns(&GROUPED),
        _ => columns(&[GROUPED, GROUPED].concat()),
    };
    GpuHashJoin::new(
        one_batch(),
        streaming(),
        join_type,
        vec![(0, 0)],
        None,
        Vec::new(),
        false,
        None,
        output,
    )
}
