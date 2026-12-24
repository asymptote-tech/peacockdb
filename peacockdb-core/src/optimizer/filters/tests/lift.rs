//! The lift, one row of its table at a time: where a probe key's column comes from.

use std::path::Path;

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use crate::executor::PlanIndex;
use crate::optimizer::filters::candidates::lift;
use crate::plan::{
    BinaryOp, Expr, GpuCrossJoin, GpuEmpty, GpuInterleave, GpuNestedLoopJoin, GpuNode, GpuSort,
    GpuUnion, RowInterval,
};
use crate::plan::{ColumnOrder, GpuLimit};
use crate::tests::filter_plans::{
    coalesce, emit, filtered, hash_join, is_not_null, load, merge, project, projected_filter,
    schema_of,
};

const FILE: &str = "/lift.parquet";

fn three() -> Box<dyn GpuNode> {
    load(
        Path::new(FILE),
        &[
            ("a", DataType::Int64),
            ("b", DataType::Int32),
            ("c", DataType::Date32),
        ],
        &[&[0, 1]],
    )
}

fn two() -> Box<dyn GpuNode> {
    load(
        Path::new(FILE),
        &[("x", DataType::Int64), ("y", DataType::Int64)],
        &[&[0, 1]],
    )
}

fn lifted(root: &dyn GpuNode, position: usize) -> Vec<(usize, usize)> {
    let index = PlanIndex::build(root).expect("an index");
    lift(&index, 0, position)
}

#[test]
fn a_load_ends_the_lift_at_its_column() {
    assert_eq!(lifted(three().as_ref(), 1), [(0, 1)]);
}

#[test]
fn a_union_and_an_interleave_lift_into_every_branch() {
    let union = GpuUnion::new(vec![three(), three()], schema_of(three().as_ref()));
    assert_eq!(lifted(&union, 2), [(1, 2), (2, 2)]);
    let interleave = GpuInterleave::new(vec![three(), three()], schema_of(three().as_ref()));
    assert_eq!(lifted(&interleave, 0), [(1, 0), (2, 0)]);
}

#[test]
fn routing_passes_at_the_same_position() {
    let routed = emit(merge(coalesce(three())), vec![0]);
    assert_eq!(lifted(routed.as_ref(), 2), [(3, 2)]);
}

#[test]
fn a_filter_passes_through_its_projection() {
    assert_eq!(lifted(filtered(three()).as_ref(), 1), [(1, 1)]);
    let picked = projected_filter(three(), is_not_null(0), vec![2, 0]);
    assert_eq!(lifted(picked.as_ref(), 0), [(1, 2)]);
    assert_eq!(lifted(picked.as_ref(), 1), [(1, 0)]);
}

#[test]
fn a_project_passes_a_bare_column_and_stops_at_anything_else() {
    let cast = Expr::Cast {
        expr: Box::new(Expr::column(1, "b")),
        target: DataType::Int64,
    };
    let sum = Expr::binary(
        Expr::column(0, "a"),
        BinaryOp::Plus,
        Expr::column(0, "a"),
        DataType::Int64,
    );
    let projected = project(
        three(),
        vec![Expr::column(2, "c"), cast, sum],
        &[DataType::Date32, DataType::Int64, DataType::Int64],
    );
    assert_eq!(lifted(projected.as_ref(), 0), [(1, 2)]);
    assert_eq!(lifted(projected.as_ref(), 1), []);
    assert_eq!(lifted(projected.as_ref(), 2), []);
}

/// The join is node 0, its build side (two columns) node 1 and its probe side (three) node 2.
#[test]
fn a_hash_join_lifts_into_the_side_that_gives_the_column() {
    let both = hash_join(JoinType::Inner, two(), three(), vec![(0, 0)], false, None);
    assert_eq!(lifted(both.as_ref(), 1), [(1, 1)]);
    assert_eq!(lifted(both.as_ref(), 3), [(2, 1)]);
    let projected = hash_join(
        JoinType::Left,
        two(),
        three(),
        vec![(0, 0)],
        false,
        Some(vec![4, 0]),
    );
    assert_eq!(lifted(projected.as_ref(), 0), [(2, 2)]);
    assert_eq!(lifted(projected.as_ref(), 1), [(1, 0)]);
    let semi = hash_join(
        JoinType::LeftSemi,
        two(),
        three(),
        vec![(0, 0)],
        false,
        None,
    );
    assert_eq!(lifted(semi.as_ref(), 1), [(1, 1)]);
    let right_semi = hash_join(
        JoinType::RightSemi,
        two(),
        three(),
        vec![(0, 0)],
        false,
        None,
    );
    assert_eq!(lifted(right_semi.as_ref(), 1), [(2, 1)]);
}

#[test]
fn a_mark_column_stops_the_lift() {
    let mark = hash_join(
        JoinType::LeftMark,
        two(),
        three(),
        vec![(0, 0)],
        false,
        None,
    );
    assert_eq!(lifted(mark.as_ref(), 0), [(1, 0)]);
    assert_eq!(lifted(mark.as_ref(), 2), []);
}

#[test]
fn every_other_node_stops_the_lift() {
    let key = ColumnOrder {
        column: 0,
        ascending: true,
        nulls_first: false,
    };
    let sorted = GpuSort::new(three(), vec![key], None);
    let limited = GpuLimit::new(
        three(),
        RowInterval {
            skip: 0,
            fetch: Some(1),
        },
    );
    let crossed = GpuCrossJoin::new(two(), three(), None, schema_of(three().as_ref()));
    let looped = GpuNestedLoopJoin::new(
        two(),
        three(),
        JoinType::Inner,
        Expr::Literal(datafusion::scalar::ScalarValue::Boolean(Some(true))),
        Vec::new(),
        Some(vec![2, 3, 4]),
        schema_of(three().as_ref()),
    );
    let empty = GpuEmpty::new(schema_of(three().as_ref()));
    let aggregated = crate::tests::plans::init(three(), false);
    let stops: [(&str, &dyn GpuNode); 6] = [
        ("sort", &sorted),
        ("limit", &limited),
        ("cross join", &crossed),
        ("nested-loop join", &looped),
        ("empty", &empty),
        ("aggregate", aggregated.as_ref()),
    ];
    for (name, node) in stops {
        assert_eq!(lifted(node, 0), [], "{name}");
    }
}

/// A limit between a join and its load: the probe key reaches no load.
#[test]
fn a_limit_under_a_join_stops_the_lift() {
    let limited: Box<dyn GpuNode> = Box::new(GpuLimit::new(
        three(),
        RowInterval {
            skip: 0,
            fetch: Some(10),
        },
    ));
    let join = hash_join(JoinType::Inner, two(), limited, vec![(0, 0)], false, None);
    assert_eq!(lifted(join.as_ref(), 2), []);
    assert_eq!(lifted(join.as_ref(), 0), [(1, 0)]);
}
