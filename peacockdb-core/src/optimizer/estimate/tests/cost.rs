//! A row's width as Arrow lays it out and C_out, each join's whole rows times its width.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, FieldRef, TimeUnit};
use datafusion::common::JoinType;

use super::{Table, Toy, binary, col, cross_join, hash_join, ints, loop_join, unload};
use crate::optimizer::{Column, Estimator, Figures, whole};
use crate::plan::{BinaryOp, GpuNode, JoinFilterColumn, JoinSide, PlanError};

fn field(name: &str, data_type: DataType) -> FieldRef {
    Arc::new(Field::new(name, data_type, true))
}

fn bare(ndv: f64) -> Column {
    Column {
        lineage: None,
        ndv,
        null_share: 0.0,
        figures: None,
        lacking: None,
    }
}

#[test]
fn a_row_is_as_wide_as_arrow_lays_it_out_and_a_string_adds_its_length() {
    let text = Figures {
        nulls: Some(0),
        least: None,
        greatest: None,
        mean_length: Some(12.0),
    };
    let string = Column {
        figures: Some(Arc::new(text)),
        null_share: 0.25,
        ..bare(10.0)
    };
    let fields = [
        field("k", DataType::Int64),
        field("s", DataType::Utf8),
        field("p", DataType::Decimal128(15, 2)),
    ];
    let width = Estimator::row_width(&fields, &[bare(10.0), string, bare(10.0)]);
    // A validity bit each; 8 + (4 offset + 12 × ¾ of the rows) + 16.
    assert_eq!(width.unwrap(), 3.0 / 8.0 + 8.0 + 4.0 + 9.0 + 16.0);
}

#[test]
fn each_type_is_as_wide_as_its_values_and_a_type_without_a_width_is_unsupported() {
    let widths = [
        (DataType::Boolean, 1.0 / 8.0),
        (DataType::Int8, 1.0),
        (DataType::UInt16, 2.0),
        (DataType::Int32, 4.0),
        (DataType::Float32, 4.0),
        (DataType::Date32, 4.0),
        (DataType::UInt64, 8.0),
        (DataType::Float64, 8.0),
        (DataType::Date64, 8.0),
        (DataType::Timestamp(TimeUnit::Microsecond, None), 8.0),
        (DataType::Binary, 4.0),
        (DataType::LargeUtf8, 8.0),
        (DataType::LargeBinary, 8.0),
        (DataType::Decimal256(40, 2), 32.0),
    ];
    for (data_type, bytes) in widths {
        let width = Estimator::row_width(&[field("c", data_type.clone())], &[bare(1.0)]);
        assert_eq!(width.unwrap(), 1.0 / 8.0 + bytes, "{data_type}");
    }
    let list = DataType::List(field("item", DataType::Int64));
    let width = Estimator::row_width(&[field("c", list)], &[bare(1.0)]);
    assert!(matches!(width, Err(PlanError::Unsupported(_))), "{width:?}");
}

#[test]
fn fields_and_columns_pair_up_to_the_shorter() {
    let fields = [field("a", DataType::Int64), field("b", DataType::Int64)];
    assert_eq!(
        Estimator::row_width(&fields, &[bare(1.0)]).unwrap(),
        1.0 / 8.0 + 8.0
    );
    assert_eq!(
        Estimator::row_width(&fields[..1], &[bare(1.0), bare(1.0)]).unwrap(),
        8.125
    );
}

fn toy(name: &str) -> Toy {
    let tables: Vec<Table> = vec![
        ("cust", vec![("ck", ints(0..10))], 1 << 20),
        (
            "orders",
            vec![("ok", ints((0..40).map(|i| i % 5)))],
            1 << 20,
        ),
    ];
    Toy::new(name, tables, &[])
}

fn bytes(toy: &Toy, tree: Box<dyn GpuNode>) -> u64 {
    let tree = unload(tree);
    toy.estimate(tree.as_ref()).join_bytes().unwrap()
}

#[test]
fn c_out_is_each_join_s_rows_times_its_width() {
    // 40 orders each find their customer: 40 rows of two Int64 columns.
    let toy = toy("c_out");
    let (build, probe) = (toy.scan("cust", &["ck"]), toy.scan("orders", &["ok"]));
    let joined = hash_join(JoinType::Inner, vec![(0, 0)], build, probe, None);
    assert_eq!(bytes(&toy, joined), 650);
}

#[test]
fn c_out_rounded_is_whole_rows_times_the_width_to_whole_bytes() {
    // The 5 of 10 customers with orders, 8⅛ bytes each: 40.625, to 41.
    let toy = toy("c_out_rounded");
    let (build, probe) = (toy.scan("orders", &["ok"]), toy.scan("cust", &["ck"]));
    let joined = hash_join(JoinType::RightSemi, vec![(0, 0)], build, probe, None);
    assert_eq!(bytes(&toy, joined), 41);
}

#[test]
fn c_out_prices_a_cross_join_and_a_nested_loop_join_as_it_prices_a_hash_join() {
    // 10 customers by 40 orders, two Int64 columns out: 16¼ bytes a row.
    let toy = toy("c_out_loops");
    let scans = || (toy.scan("cust", &["ck"]), toy.scan("orders", &["ok"]));
    let (build, probe) = scans();
    assert_eq!(bytes(&toy, cross_join(build, probe, None)), 6500);
    let (build, probe) = scans();
    let less = binary(col(0, "ck"), BinaryOp::Lt, col(1, "ok"));
    let sides = vec![
        JoinFilterColumn {
            side: JoinSide::Build,
            index: 0,
        },
        JoinFilterColumn {
            side: JoinSide::Probe,
            index: 0,
        },
    ];
    let tree = unload(loop_join(less, sides, build, probe));
    let found = toy.estimate(tree.as_ref());
    let rows = found.at(1).rows;
    assert!(0.0 < rows && rows < 400.0, "{rows}");
    assert_eq!(
        found.join_bytes().unwrap(),
        whole(whole(rows) * 16.25) as u64
    );
}

#[test]
fn a_sink_is_no_bytes_wide_though_it_carries_its_input_s_columns() {
    let toy = toy("sink");
    let tree = unload(toy.scan("cust", &["ck"]));
    let found = toy.estimate(tree.as_ref());
    assert!(
        tree.kind().schema().is_none(),
        "an unload declares no columns"
    );
    assert_eq!(found.at(0).columns.len(), 1);
    assert_eq!(
        Estimator::row_width(&[], &found.at(0).columns).unwrap(),
        0.0
    );
}
