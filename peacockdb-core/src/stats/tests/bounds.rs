//! The estimate held between the bounds the footer and the count give: at least the greatest
//! distinct count a chunk records, at most the non-NULL rows and an integer column's range.

use std::sync::Arc;

use datafusion::arrow::array::{Int64Array, StringArray};

use crate::stats::Method;
use crate::stats::count::{count_table, held};
use crate::tests::parquet::{rewrite_footer, scratch, write_table};

const ROWS: i64 = 100_000;
const DENSE: i64 = 70_000;

#[test]
fn an_estimate_is_held_between_its_bounds() {
    assert_eq!(held(10, 12, 20), 12);
    assert_eq!(held(25, 12, 20), 20);
    assert_eq!(held(15, 12, 20), 15);
    // A chunk count over the rows contradicts the footer; the rows win.
    assert_eq!(held(15, 30, 20), 20);
}

/// A unique key and a dense one, each with its chunk's exact distinct count recorded as DuckDB
/// records it: both bounds meet, so the estimate is the count. A set is held under its rows.
#[test]
fn a_unique_and_a_dense_key_above_65536_values_read_their_counts() {
    let dir = scratch("bounds");
    let path = write_table(
        &dir,
        "t",
        vec![
            ("id", Arc::new(Int64Array::from_iter_values(0..ROWS))),
            (
                "dense",
                Arc::new(Int64Array::from_iter_values((0..ROWS).map(|i| i % DENSE))),
            ),
            (
                "s",
                Arc::new(StringArray::from_iter_values(
                    (0..ROWS).map(|i| format!("v{i}")),
                )),
            ),
        ],
        ROWS as usize,
    );
    rewrite_footer(&path, |footer| {
        for (column, count) in footer.row_groups[0].columns.iter_mut().zip([ROWS, DENSE]) {
            let statistics = column
                .meta_data
                .as_mut()
                .and_then(|m| m.statistics.as_mut());
            statistics.expect("chunk statistics").distinct_count = Some(count);
        }
    });
    let set = vec!["dense".to_string(), "id".to_string()];
    let entry = count_table(&path, &[set], Method::Estimated)
        .expect("counted")
        .entry();
    let read: Vec<(u64, Method)> = entry
        .columns
        .iter()
        .map(|(_, c)| (c.ndv, c.method))
        .collect();
    assert_eq!(read[0], (ROWS as u64, Method::Estimated), "the unique key");
    assert_eq!(read[1], (DENSE as u64, Method::Estimated), "the dense key");
    // No chunk count and no range: the string's estimate is HyperLogLog's, under its rows.
    assert!(read[2].0 <= ROWS as u64, "the string: {}", read[2].0);
    assert!(
        entry.sets[0].ndv <= ROWS as u64,
        "the set: {}",
        entry.sets[0].ndv
    );
    assert_eq!(entry.sets[0].method, Method::Estimated);
}
