//! The footer reader and its cache: ranges per flat column and row group, matched by path.

use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Decimal128Array, Float64Array, Int64Array, StructArray};
use datafusion::arrow::datatypes::{DataType, Field};
use datafusion::parquet::basic::Type as PhysicalType;
use datafusion::parquet::file::reader::{FileReader, SerializedFileReader};
use datafusion::scalar::ScalarValue;

use crate::stats::count::count_table;
use crate::stats::footer::{decode, ranges};
use crate::stats::{FooterCache, GroupRange, Method, scalar_as_i128};
use crate::test_support::data_dir_for;
use crate::tests::parquet::{rewrite_footer, scratch, write_table};

#[test]
fn a_truncated_or_unreadable_footer_is_an_error() {
    let dir = scratch("truncated");
    let path = write_table(&dir, "t", vec![("a", int64(&[1, 2]))], 8);
    let bytes = std::fs::read(&path).expect("the file");
    let cache = FooterCache::new();
    for (name, cut) in [("tail", &bytes[..bytes.len() - 3]), ("short", &bytes[..4])] {
        let broken = dir.join(format!("{name}.parquet"));
        std::fs::write(&broken, cut).expect("the broken file");
        assert!(cache.ranges(&broken, "a").is_err(), "{name}");
    }
    let garbage = dir.join("garbage.parquet");
    let mut text = vec![b'x'; 64];
    text.extend_from_slice(&40u32.to_le_bytes());
    text.extend_from_slice(b"PAR1");
    std::fs::write(&garbage, text).expect("the garbage file");
    assert!(cache.ranges(&garbage, "a").is_err());
    assert!(cache.ranges(&dir.join("absent.parquet"), "a").is_err());
}

#[test]
fn a_nan_bound_is_no_bound() {
    let dir = scratch("nan_bound");
    let path = write_table(
        &dir,
        "t",
        vec![(
            "d",
            Arc::new(Float64Array::from(vec![1.0, 2.0])) as ArrayRef,
        )],
        8,
    );
    rewrite_footer(&path, |footer| {
        let statistics = footer.row_groups[0].columns[0]
            .meta_data
            .as_mut()
            .and_then(|m| m.statistics.as_mut())
            .expect("chunk statistics");
        statistics.min_value = Some(f64::NAN.to_le_bytes().to_vec());
    });
    let read = FooterCache::new().ranges(&path, "d").expect("a footer");
    assert_eq!(read, [group(2, Some(0), None, None)]);
}

fn decimals(precision: u8) -> ArrayRef {
    let values = [-400i128, 711, 103];
    Arc::new(
        Decimal128Array::from_iter_values(values)
            .with_precision_and_scale(precision, 2)
            .expect("a decimal type"),
    )
}

/// Decimals as INT32, INT64 and fixed-length bytes, as DuckDB stores them by precision.
#[test]
fn decimals_read_whatever_their_storage() {
    let dir = scratch("decimals");
    let path = write_table(
        &dir,
        "t",
        vec![("p", decimals(5)), ("q", decimals(15)), ("w", decimals(25))],
        8,
    );
    let reader =
        SerializedFileReader::new(std::fs::File::open(&path).expect("the file")).expect("a reader");
    let physical: Vec<PhysicalType> = reader
        .metadata()
        .file_metadata()
        .schema_descr()
        .columns()
        .iter()
        .map(|c| c.physical_type())
        .collect();
    assert_eq!(
        physical,
        [
            PhysicalType::INT32,
            PhysicalType::INT64,
            PhysicalType::FIXED_LEN_BYTE_ARRAY
        ]
    );
    let cache = FooterCache::new();
    for (column, precision) in [("p", 5), ("q", 15), ("w", 25)] {
        let decimal = |v| Some(ScalarValue::Decimal128(Some(v), precision, 2));
        let read = cache.ranges(&path, column).expect("a footer");
        assert_eq!(
            read,
            [group(3, Some(0), decimal(-400), decimal(711))],
            "{column}"
        );
    }
}

/// Parquet marks a truncated statistic inexact, and an inexact bound is no bound.
#[test]
fn an_inexact_bound_is_no_bound() {
    let dir = scratch("inexact_bound");
    let path = write_table(&dir, "t", vec![("w", decimals(25))], 2);
    rewrite_footer(&path, |footer| {
        for (group, exact) in [
            (0, (Some(false), Some(true))),
            (1, (Some(true), Some(false))),
        ] {
            let statistics = footer.row_groups[group].columns[0]
                .meta_data
                .as_mut()
                .and_then(|m| m.statistics.as_mut())
                .expect("chunk statistics");
            (statistics.is_min_value_exact, statistics.is_max_value_exact) = exact;
        }
    });
    let read = FooterCache::new().ranges(&path, "w").expect("a footer");
    assert_eq!(
        read,
        [group(2, Some(0), None, None), group(1, Some(0), None, None)]
    );
}

/// A group whose footer records no statistics knows nothing; an all-NULL one knows its NULLs.
#[test]
fn a_group_with_no_statistics_is_not_an_all_null_group() {
    let dir = scratch("no_statistics");
    let values = Int64Array::from(vec![Some(1), Some(2), None, None]);
    let path = write_table(&dir, "t", vec![("a", Arc::new(values) as ArrayRef)], 2);
    rewrite_footer(&path, |footer| {
        if let Some(meta) = footer.row_groups[0].columns[0].meta_data.as_mut() {
            meta.statistics = None;
        }
    });
    let read = FooterCache::new().ranges(&path, "a").expect("a footer");
    let unstated = GroupRange {
        statistics: false,
        ..group(2, None, None, None)
    };
    assert_eq!(read, [unstated, group(2, Some(2), None, None)]);
}

#[test]
fn the_cache_decodes_a_file_once_and_a_hit_is_a_fresh_decode() {
    let dir = scratch("cache");
    let path = write_table(
        &dir,
        "t",
        vec![("a", int64(&[3, 1])), ("b", int64(&[7, 9]))],
        1,
    );
    let cache = FooterCache::new();
    let first = cache.ranges(&path, "a").expect("a footer");
    let again = cache.ranges(&path, "a").expect("a footer");
    cache.ranges(&path, "b").expect("a footer");
    assert_eq!(cache.counts(), (1, 2));
    let fresh = ranges(&decode(&path).expect("a footer"), "a").expect("a column");
    assert_eq!((&first, &again), (&fresh, &fresh));
    let int = |v| Some(ScalarValue::Int64(Some(v)));
    assert_eq!(
        fresh,
        [
            group(1, Some(0), int(3), int(3)),
            group(1, Some(0), int(1), int(1))
        ]
    );
}

/// pbench's `d_kstruct.a` beside a column `a`: the struct's leaf is matched by its path, so `a`
/// is the flat column alone, and the leaf is neither read nor counted.
#[test]
fn a_struct_leaf_named_like_another_column_is_not_it() {
    let dir = scratch("struct_leaf");
    let leaf = Arc::new(Field::new("a", DataType::Int64, true));
    let nested = StructArray::from(vec![(leaf, int64(&[100, 200]))]);
    let path = write_table(
        &dir,
        "t",
        vec![("a", int64(&[1, 2])), ("s", Arc::new(nested) as ArrayRef)],
        8,
    );
    let cache = FooterCache::new();
    let int = |v| Some(ScalarValue::Int64(Some(v)));
    assert_eq!(
        cache.ranges(&path, "a").expect("a flat column"),
        [group(2, Some(0), int(1), int(2))]
    );
    assert!(cache.ranges(&path, "s.a").is_err());
    let entry = count_table(&path, &[], Method::Exact)
        .expect("counted")
        .entry();
    let counted: Vec<(&str, u64)> = entry
        .columns
        .iter()
        .map(|(c, e)| (c.as_str(), e.ndv))
        .collect();
    assert_eq!(counted, [("a", 2)]);
}

/// The count's least and greatest value, read off the physical values, are the footer's bounds
/// converted from Arrow scalars: pbench's integers of four widths and signs, dates, timestamps of
/// four units and decimals stored as INT64 and as bytes.
#[test]
fn the_count_s_extent_is_the_footer_s_range_in_i128_units() {
    for (table, ranged) in [("dim", 12), ("fact", 13)] {
        let path = data_dir_for("pbench", "1").join(format!("{table}.parquet"));
        let counted = count_table(&path, &[], Method::Exact).expect("counted");
        let cache = FooterCache::new();
        let mut compared = 0;
        for column in counted.columns.iter().filter(|c| c.extent.is_some()) {
            let groups = cache.ranges(&path, &column.name).expect("a footer");
            let bound = |g: &Option<ScalarValue>| {
                g.as_ref().and_then(|v| scalar_as_i128(v, &v.data_type()))
            };
            let least = groups.iter().filter_map(|g| bound(&g.min)).min();
            let greatest = groups.iter().filter_map(|g| bound(&g.max)).max();
            assert_eq!(
                column.extent,
                least.zip(greatest),
                "{table}.{}",
                column.name
            );
            compared += 1;
        }
        assert_eq!(compared, ranged, "{table}: the columns with an extent");
    }
}

fn int64(values: &[i64]) -> ArrayRef {
    Arc::new(Int64Array::from(values.to_vec()))
}

fn group(
    rows: u64,
    nulls: Option<u64>,
    min: Option<ScalarValue>,
    max: Option<ScalarValue>,
) -> GroupRange {
    GroupRange {
        rows,
        statistics: true,
        nulls,
        min,
        max,
    }
}
