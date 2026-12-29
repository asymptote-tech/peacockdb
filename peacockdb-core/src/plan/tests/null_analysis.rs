//! Which columns the planner believes can be NULL, one test per rule, over hand-built nodes.
//!
//! The analysis is a safety property: an anti or mark join is refused when NULLs can meet on
//! both sides, so a rule that answers "cannot be NULL" too readily permits a join we decided
//! is wrong, silently and with no plan to look at. The refusal itself, the leaf that reads
//! parquet statistics and the outer join's padding are covered against real files in
//! `planner/tests/join_capability.rs`; what is here is every other rule, asserted on
//! `can_be_null` directly, because a hand-built input can say "this column is not nullable"
//! and a corpus fixture cannot — every column in both benchmarks is declared nullable.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};
use datafusion::common::ScalarValue;

use crate::plan::RowGroupMeta;
use crate::plan::ScanMetadata;
use crate::plan::Schema;
use crate::plan::wiring::can_be_null;
use crate::plan::{
    AggregateBody, GpuAggregate, GpuCrossJoin, GpuEmpty, GpuFilter, GpuLimit, GpuLoadParquet,
    GpuMergePartitions, GpuNestedLoopJoin, GpuProject, GpuSort, GpuUnion,
};
use crate::plan::{BinaryOp, Expr, NamedExpr};
use crate::plan::{GpuNode, RowInterval};

/// A source declaring exactly the nullability asked for. The leaf reads this off parquet
/// statistics; here it is stated, which is the only way to get a NOT-nullable column at all.
fn source(nullable: &[bool]) -> Box<dyn GpuNode> {
    let fields: Vec<Field> = nullable
        .iter()
        .enumerate()
        .map(|(index, _)| Field::new(format!("c{index}"), DataType::Int64, true))
        .collect();
    let schema = Schema::new(Arc::new(ArrowSchema::new(fields)));
    let scan = ScanMetadata {
        file: "/t.parquet".to_string(),
        groups: vec![RowGroupMeta {
            index: 0,
            rows: 100,
            bytes: 800,
            compressed_bytes: 0,
        }],
        can_be_null: nullable.to_vec(),
    };
    Box::new(GpuLoadParquet::new(
        "t".to_string(),
        (0..nullable.len() as u32).collect(),
        vec![vec![vec![0]]],
        &scan,
        schema,
        crate::plan::Batching::Off,
    ))
}

/// One column named `out`, which is what every expression test projects into.
fn one_column() -> Schema {
    Schema::new(Arc::new(ArrowSchema::new(vec![Field::new(
        "out",
        DataType::Int64,
        true,
    )])))
}

/// Whether the analysis says an expression over `[nullable c0, non-nullable c1]` can be NULL.
fn projected(expr: Expr) -> bool {
    let project = GpuProject::new(
        source(&[true, false]),
        vec![NamedExpr::new(expr, "out")],
        one_column(),
    );
    can_be_null(&project)[0]
}

fn column(index: u32) -> Expr {
    Expr::column(index, &format!("c{index}"))
}

// ── introducing ────────────────────────────────────────────────────────────────

#[test]
fn a_case_with_no_else_can_be_null() {
    // The implicit ELSE returns NULL, and no branch of the CASE says otherwise.
    let branch = (column(1), column(1));
    let no_else = Expr::Case {
        comparand: None,
        when_then: vec![branch.clone()],
        else_expr: None,
    };
    assert!(projected(no_else), "a CASE with no ELSE returns NULL");

    let with_else = Expr::Case {
        comparand: None,
        when_then: vec![branch],
        else_expr: Some(Box::new(column(1))),
    };
    assert!(
        !projected(with_else),
        "every arm reads a non-nullable column"
    );
}

#[test]
fn an_expression_is_null_exactly_when_an_operand_can_be() {
    let over_nullable = Expr::binary(column(0), BinaryOp::Plus, column(1), DataType::Int64);
    let over_neither = Expr::binary(column(1), BinaryOp::Plus, column(1), DataType::Int64);
    assert!(projected(over_nullable), "c0 can be NULL, so the sum can");
    assert!(!projected(over_neither), "neither operand can be NULL");
}

#[test]
fn a_null_literal_can_be_null_and_a_value_cannot() {
    assert!(projected(Expr::Literal(ScalarValue::Int64(None))));
    assert!(!projected(Expr::Literal(ScalarValue::Int64(Some(1)))));
}

#[test]
fn a_scalar_function_can_be_null_even_over_operands_that_cannot() {
    // Deliberately conservative: coalesce is the shape a general rule gets wrong, so no
    // function's result is claimed non-nullable. Nothing in the corpus would notice if this
    // were reversed, which is why it is asserted here.
    let call = Expr::ScalarFunction {
        name: "coalesce".to_string(),
        args: vec![column(1), column(1)],
        return_type: DataType::Int64,
        nullable: false,
    };
    assert!(projected(call));
}

#[test]
fn a_union_column_is_null_where_any_branch_says_so() {
    let schema = Schema::new(Arc::new(ArrowSchema::new(vec![
        Field::new("c0", DataType::Int64, true),
        Field::new("c1", DataType::Int64, true),
    ])));
    let union = GpuUnion::new(
        vec![source(&[false, false]), source(&[true, false])],
        schema,
    );
    assert_eq!(can_be_null(&union), vec![true, false]);
}

#[test]
fn a_grouping_set_makes_the_keys_it_drops_null() {
    // The rollup substitutes NULL for a key the set excludes, so a column that is not
    // nullable below the aggregate is nullable above it — and `__grouping_id` never is.
    let keys = vec![column(1), column(1)];
    let body = AggregateBody {
        group_by: keys,
        grouping_sets: vec![vec![false, false], vec![true, false]],
        null_exprs: Vec::new(),
        aggs: Vec::new(),
        finalize: None,
    };
    let schema = Schema::new(Arc::new(ArrowSchema::new(vec![
        Field::new("k0", DataType::Int64, true),
        Field::new("k1", DataType::Int64, true),
        Field::new("__grouping_id", DataType::UInt8, false),
    ])));
    let aggregate = GpuAggregate::new(source(&[true, false]), body, schema.clone(), schema);
    assert_eq!(can_be_null(&aggregate), vec![true, false, false]);
}

// ── preserving ─────────────────────────────────────────────────────────────────

#[test]
fn moving_and_dropping_rows_leaves_nullability_alone() {
    // A filter, a sort, a limit and a merge change which rows are where and nothing about
    // what a column holds. Nothing pinned this side of the analysis before.
    let filter = GpuFilter::new(
        source(&[true, false]),
        Expr::binary(
            column(1),
            BinaryOp::Gt,
            Expr::Literal(ScalarValue::Int64(Some(0))),
            DataType::Boolean,
        ),
        None,
        Schema::new(Arc::new(ArrowSchema::new(vec![
            Field::new("c0", DataType::Int64, true),
            Field::new("c1", DataType::Int64, true),
        ]))),
    );
    let sort = GpuSort::new(Box::new(filter), Vec::new(), None);
    let limit = GpuLimit::new(
        Box::new(sort),
        RowInterval {
            skip: 0,
            fetch: Some(10),
        },
    );
    let merged = GpuMergePartitions::new(Box::new(limit));
    assert_eq!(can_be_null(&merged), vec![true, false]);
}

#[test]
fn a_filter_that_projects_answers_for_the_columns_it_keeps() {
    let filter = GpuFilter::new(
        source(&[true, false]),
        Expr::Literal(ScalarValue::Boolean(Some(true))),
        Some(vec![1]),
        one_column(),
    );
    assert_eq!(can_be_null(&filter), vec![false]);
}

#[test]
fn a_nested_loop_join_pads_the_side_its_type_drops_and_then_projects() {
    // Hand-built because no corpus query makes the difference visible: a Left nested loop
    // pads its probe, and the projection's ordinals index the padded table rather than
    // either side, so reading them off the unpadded concatenation reads the wrong columns.
    let join = GpuNestedLoopJoin::new(
        source(&[false, false]),
        source(&[false, false]),
        datafusion::common::JoinType::Left,
        Expr::Literal(ScalarValue::Boolean(Some(true))),
        Vec::new(),
        Some(vec![2, 0]),
        Schema::new(Arc::new(ArrowSchema::new(vec![
            Field::new("p0", DataType::Int64, true),
            Field::new("b0", DataType::Int64, true),
        ]))),
    );
    assert_eq!(can_be_null(&join), vec![true, false]);
}

/// A scan of no column, which declares `__rowmarker__` (#63).
fn rowmarker_source() -> Box<dyn GpuNode> {
    let scan = ScanMetadata {
        file: "/t.parquet".to_string(),
        groups: vec![RowGroupMeta {
            index: 0,
            rows: 100,
            bytes: 0,
            compressed_bytes: 0,
        }],
        can_be_null: Vec::new(),
    };
    Box::new(GpuLoadParquet::new(
        "t".to_string(),
        Vec::new(),
        vec![vec![vec![0]]],
        &scan,
        Schema::rowmarker(),
        crate::plan::Batching::Off,
    ))
}

#[test]
fn a_scan_of_no_column_says_its_marker_holds_no_null() {
    // The marker is a literal zero per row: one column, never NULL, whatever the footer says
    // of the columns the scan does not read.
    assert_eq!(can_be_null(rowmarker_source().as_ref()), vec![false]);
}

#[test]
fn a_cross_join_reads_its_projection_past_the_rowmarker() {
    // A cross join over a side of no column drops the marker through its projection; read
    // unprojected, the crossed table reports the marker's `false` for the column it kept.
    let join = GpuCrossJoin::new(
        rowmarker_source(),
        source(&[true]),
        Some(vec![1]),
        Schema::new(Arc::new(ArrowSchema::new(vec![Field::new(
            "c0",
            DataType::Int64,
            true,
        )]))),
    );
    assert_eq!(can_be_null(&join), vec![true]);
}

/// A relation DataFusion proved empty has no row, so none of its columns holds a NULL —
/// which is what spares a join key read from it #137's filter, though every field of it is
/// declared nullable.
#[test]
fn an_empty_relation_says_no_column_holds_a_null() {
    let schema = Schema::new(Arc::new(ArrowSchema::new(vec![
        Field::new("a", DataType::Int64, true),
        Field::new("b", DataType::Utf8, true),
    ])));
    assert_eq!(can_be_null(&GpuEmpty::new(schema)), vec![false, false]);
}
