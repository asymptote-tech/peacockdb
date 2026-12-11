//! A scan's figures from the footers of the row groups it reads: the NULLs summed where every
//! group counts them, the bounds on the prototype's number line, and what a group without them
//! leaves unknown.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Decimal128Array, TimestampMicrosecondArray};
use datafusion::parquet::column::writer::ColumnCloseResult;
use datafusion::parquet::data_type::Int64Type;
use datafusion::parquet::file::properties::{EnabledStatistics, WriterProperties};
use datafusion::parquet::file::reader::{FileReader, SerializedFileReader};
use datafusion::parquet::file::writer::SerializedFileWriter;

use super::{Table, Toy, dates, ints, nullable_ints, scratch, write_parquet_with};
use crate::optimizer::{Bound, Column, whole};
use crate::test_support::{MISSING_NULL_COUNT_TABLE, write_missing_null_count_file};

/// 1970-01-01 as a proleptic day ordinal, day 1 being 0001-01-01.
const EPOCH: f64 = 719_163.0;

fn scanned(toy: &Toy, table: &str, column: &str) -> (f64, Column) {
    let found = toy.estimate(toy.scan(table, &[column]).as_ref());
    (found.at(0).rows, found.at(0).columns[0].clone())
}

fn bounds(column: &Column) -> (Option<Bound>, Option<Bound>) {
    let figures = column.figures.as_ref().expect("figures");
    (figures.least.clone(), figures.greatest.clone())
}

fn one(name: &str, column: ArrayRef, per_group: usize) -> Toy {
    let tables: Vec<Table> = vec![("t", vec![("v", column)], per_group)];
    Toy::new(name, tables, &[])
}

#[test]
fn a_date_is_its_day_ordinal() {
    let toy = one("date", dates([10_957, 11_322, 0]), 1 << 20);
    let expected = (
        Some(Bound::Number(EPOCH)),
        Some(Bound::Number(EPOCH + 11_322.0)),
    );
    assert_eq!(bounds(&scanned(&toy, "t", "v").1), expected);
}

#[test]
fn timestamps_within_one_day_are_that_day() {
    let day = 10_957i64 * 86_400_000_000;
    let times = (0..24).map(|hour| day + hour * 3_600_000_000);
    let column = Arc::new(TimestampMicrosecondArray::from_iter_values(times)) as ArrayRef;
    let toy = one("timestamp", column, 1 << 20);
    let ordinal = Some(Bound::Number(EPOCH + 10_957.0));
    assert_eq!(
        bounds(&scanned(&toy, "t", "v").1),
        (ordinal.clone(), ordinal)
    );
}

#[test]
fn a_decimal_of_38_digits_is_its_exact_value_to_the_nearest_double() {
    let values = [12_345i128, -50, 10i128.pow(37) + 1];
    let column = Decimal128Array::from_iter_values(values).with_precision_and_scale(38, 2);
    let toy = one("decimal", Arc::new(column.unwrap()) as ArrayRef, 1 << 20);
    let expected = (Some(Bound::Number(-0.5)), Some(Bound::Number(1e35)));
    assert_eq!(bounds(&scanned(&toy, "t", "v").1), expected);
}

#[test]
fn an_all_null_group_bounds_nothing_and_counts_its_nulls() {
    let values = (0..200).map(|i| (i >= 100).then_some(i - 99));
    let toy = one("all_null", nullable_ints(values), 100);
    let (rows, column) = scanned(&toy, "t", "v");
    let expected = (Some(Bound::Number(1.0)), Some(Bound::Number(100.0)));
    assert_eq!(bounds(&column), expected);
    assert_eq!(column.figures.as_ref().unwrap().nulls, Some(100));
    assert_eq!((rows, column.null_share, column.ndv), (200.0, 0.5, 100.0));
}

#[test]
fn a_scan_s_figures_are_its_own_groups_and_the_whole_table_s_stay_whole() {
    let toy = one("groups", ints(0..300), 100);
    let tree = toy.scan_of("t", &["v"], Some(vec![1]));
    let found = toy.estimate(tree.as_ref());
    let column = &found.at(0).columns[0];
    assert_eq!(found.at(0).rows, 100.0);
    let expected = (Some(Bound::Number(100.0)), Some(Bound::Number(199.0)));
    assert_eq!(bounds(column), expected);
    assert_eq!(column.ndv, 100.0);
    let whole = found.lookups.whole_of("t", "v").expect("the whole column");
    assert_eq!((whole.ndv, whole.nulls), (300, Some(0)));
    let range = (whole.least.clone(), whole.greatest.clone());
    assert_eq!(
        range,
        (Some(Bound::Number(0.0)), Some(Bound::Number(299.0)))
    );
}

#[test]
fn a_group_without_statistics_leaves_the_bounds_and_the_nulls_unknown() {
    let dir = scratch("no_statistics").join("toy.sf1");
    std::fs::create_dir_all(&dir).unwrap();
    let properties = WriterProperties::builder()
        .set_statistics_enabled(EnabledStatistics::None)
        .build();
    write_parquet_with(&dir, "t", vec![("v", ints(0..10))], properties);
    let toy = Toy::counted(dir, &[]);
    let (rows, column) = scanned(&toy, "t", "v");
    assert_eq!(bounds(&column), (None, None));
    assert_eq!(column.figures.as_ref().unwrap().nulls, None);
    assert_eq!((rows, column.null_share), (10.0, 0.0));
}

#[test]
fn a_footer_without_null_counts_has_bounds_and_no_nulls() {
    let dir = scratch("null_count").join("toy.sf1");
    write_missing_null_count_file(&dir);
    let toy = Toy::counted(dir, &[]);
    let (rows, column) = scanned(&toy, MISSING_NULL_COUNT_TABLE, "k");
    assert_eq!(column.figures.as_ref().unwrap().nulls, None);
    assert_eq!((rows, column.null_share), (400.0, 0.0));
    assert!(matches!(
        bounds(&column),
        (Some(Bound::Number(_)), Some(Bound::Number(_)))
    ));
}

#[test]
fn a_scan_of_no_group_holds_no_row() {
    let toy = one("no_group", ints(0..10), 1 << 20);
    let tree = toy.scan_of("t", &["v"], Some(Vec::new()));
    let found = toy.estimate(tree.as_ref());
    let column = &found.at(0).columns[0];
    assert_eq!(
        (found.at(0).rows, column.ndv, column.null_share),
        (0.0, 0.0, 0.0)
    );
    assert_eq!(column.figures.as_ref().unwrap().nulls, Some(0));
    assert_eq!(bounds(column), (None, None));
}

/// `t.v` of Int64: a first row group of no rows whose footer records no statistics, then `values`
/// in one that records them. The stated group is written apart and spliced in.
fn write_empty_unstated_group_first(dir: &Path, values: ArrayRef) {
    let apart = dir.parent().expect("a parent").join("apart");
    std::fs::create_dir_all(&apart).unwrap();
    write_parquet_with(&apart, "t", vec![("v", values)], WriterProperties::new());
    let source = std::fs::File::open(apart.join("t.parquet")).unwrap();
    let reader = SerializedFileReader::new(source.try_clone().unwrap()).unwrap();
    let metadata = reader.metadata();
    let schema = metadata.file_metadata().schema_descr().root_schema_ptr();
    let unstated = WriterProperties::builder()
        .set_statistics_enabled(EnabledStatistics::None)
        .build();
    let file = std::fs::File::create(dir.join("t.parquet")).unwrap();
    let mut writer = SerializedFileWriter::new(file, schema, Arc::new(unstated)).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut column = group.next_column().unwrap().expect("the column");
    let written = column
        .typed::<Int64Type>()
        .write_batch(&[], Some(&[]), None);
    written.unwrap();
    column.close().unwrap();
    group.close().unwrap();
    let mut group = writer.next_row_group().unwrap();
    let stated = metadata.row_group(0);
    let close = ColumnCloseResult {
        bytes_written: stated.column(0).compressed_size() as u64,
        rows_written: stated.num_rows() as u64,
        metadata: stated.column(0).clone(),
        bloom_filter: None,
        column_index: None,
        offset_index: None,
    };
    group.append_column(&source, close).unwrap();
    group.close().unwrap();
    for entry in metadata
        .file_metadata()
        .key_value_metadata()
        .into_iter()
        .flatten()
    {
        writer.append_key_value_metadata(entry.clone());
    }
    writer.close().unwrap();
}

#[test]
fn a_group_of_no_rows_without_statistics_leaves_the_bounds_unknown() {
    let dir = scratch("empty_unstated").join("toy.sf1");
    std::fs::create_dir_all(&dir).unwrap();
    write_empty_unstated_group_first(&dir, ints([3, 7]));
    let toy = Toy::counted(dir, &[]);
    let (rows, column) = scanned(&toy, "t", "v");
    assert_eq!(rows, 2.0);
    assert_eq!(bounds(&column), (None, None));
    assert_eq!(column.figures.as_ref().unwrap().nulls, None);
}

#[test]
fn a_scan_of_no_column_is_its_rows_and_a_marker_of_one_value() {
    let toy = one("rows_only", ints(0..10), 1 << 20);
    let found = toy.estimate(toy.scan("t", &[]).as_ref());
    assert_eq!(found.at(0).rows, 10.0);
    assert_eq!(found.at(0).columns.len(), 1);
    assert_eq!(found.at(0).columns[0].ndv, 1.0);
}

#[test]
fn a_half_is_whole_away_from_zero() {
    assert_eq!(
        [whole(0.5), whole(1.5), whole(2.5), whole(-2.5)],
        [1.0, 2.0, 3.0, -3.0]
    );
    assert_eq!(whole(f64::INFINITY), f64::INFINITY);
}
