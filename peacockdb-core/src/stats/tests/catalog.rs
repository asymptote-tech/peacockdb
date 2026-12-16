//! The catalog opened against its data: a stale or missing table listed, each check at load
//! dropping an entry the footers contradict, and the rest answering.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, DictionaryArray, Int32Array, Int64Array, StringArray};
use datafusion::arrow::datatypes::Int32Type;

use crate::stats::analyze::count_dataset;
use crate::stats::composites::CompositeList;
use crate::stats::sidecar::{Sidecar, text};
use crate::stats::{ColumnStatistics, Listed, Method, StatisticsCatalog};
use crate::tests::parquet::{rewrite_footer, scratch, write_table};

const ROWS: i64 = 12;

/// `toy.sf1` under a fresh directory: `f` of four row groups of 3 — `d` unique, `n` NULL on four
/// rows, `a` and `b` of 2 and 3 values, `s` strings — and `dim` of one column.
fn toy(name: &str) -> PathBuf {
    let dir = scratch(name).join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    write_facts(&dir, 0);
    write_table(&dir, "dim", vec![("k", ints((1..4).map(Some)))], 8);
    dir
}

fn write_facts(dir: &Path, shift: i64) {
    let n = (0..ROWS).map(|i| (!matches!(i, 0 | 9..)).then_some(i));
    let s: Vec<String> = (0..ROWS).map(|i| "ab".repeat((i % 3) as usize)).collect();
    write_table(
        dir,
        "f",
        vec![
            ("d", ints((shift..ROWS + shift).map(Some))),
            ("n", ints(n)),
            ("a", ints((0..ROWS).map(|i| Some(i % 2)))),
            ("b", ints((0..ROWS).map(|i| Some(i % 3)))),
            ("s", Arc::new(StringArray::from(s)) as ArrayRef),
        ],
        3,
    );
}

fn ints(values: impl Iterator<Item = Option<i64>>) -> ArrayRef {
    Arc::new(Int64Array::from_iter(values))
}

/// Counts `dir` exactly with the set `f(a, b)`, lets `edit` change the counts, and writes the
/// sidecar where the catalog looks for it.
fn count(dir: &Path, edit: impl FnOnce(&mut Sidecar)) {
    let list = CompositeList::parse("f(a, b)\n").expect("a list");
    let mut sidecar = count_dataset(dir, Method::Exact, &list).expect("counted");
    edit(&mut sidecar);
    let stats = dir.parent().expect("a parent").join("stats");
    std::fs::create_dir_all(&stats).expect("the stats directory");
    std::fs::write(stats.join("toy.sf1.json"), text(&sidecar)).expect("the sidecar");
}

fn set_ndv(sidecar: &mut Sidecar, table: &str, column: &str, ndv: u64) {
    let (_, entry) = sidecar
        .tables
        .iter_mut()
        .find(|(t, _)| t == table)
        .expect("the table");
    match entry.columns.iter_mut().find(|(c, _)| c == column) {
        Some((_, entry)) => entry.ndv = ndv,
        None => entry.sets[0].ndv = ndv,
    }
}

fn listed(table: &str, entry: Option<&str>, reason: &str) -> Listed {
    Listed {
        table: table.to_string(),
        entry: entry.map(str::to_string),
        reason: reason.to_string(),
    }
}

#[test]
fn a_counted_dataset_opens_with_nothing_listed_and_answers() {
    let dir = toy("catalog_opens");
    count(&dir, |_| {});
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(catalog.listed(), []);
    assert_eq!(catalog.method(), Method::Exact);
    let column = |ndv, avg_bytes| Some(ColumnStatistics { ndv, avg_bytes });
    assert_eq!(catalog.column("f", "d"), column(12, None));
    assert_eq!(catalog.column("f", "n"), column(8, None));
    assert_eq!(catalog.column("f", "s"), column(3, Some(2.0)));
    assert_eq!(catalog.column("f", "z"), None);
    assert_eq!(catalog.column("dim", "k"), column(3, None));
    assert_eq!(catalog.set_ndv("f", &["b", "a"]), Some(6));
    assert_eq!(catalog.set_ndv("f", &["a", "b"]), Some(6));
    assert_eq!(catalog.set_ndv("f", &["a", "d"]), None);
}

#[test]
fn a_missing_sidecar_or_another_format_fails_the_opening() {
    let dir = toy("catalog_refused");
    assert!(StatisticsCatalog::open_beside(&dir).is_err());
    count(&dir, |_| {});
    let path = dir.parent().expect("a parent").join("stats/toy.sf1.json");
    let format_2 = std::fs::read_to_string(&path)
        .expect("the sidecar")
        .replace("\"format\": 3", "\"format\": 2");
    std::fs::write(&path, format_2).expect("the sidecar");
    let refused = StatisticsCatalog::open(&path, &dir).err().expect("refused");
    assert!(refused.contains("format 2"), "{refused}");
}

/// A table whose footers moved since it was counted, one the sidecar lacks and one whose file
/// is gone: each listed and answering none, and the others still answer.
#[test]
fn a_stale_or_missing_table_is_listed_and_its_neighbours_answer() {
    let dir = toy("catalog_stale");
    write_table(&dir, "gone", vec![("g", ints([Some(1)].into_iter()))], 8);
    count(&dir, |_| {});
    write_facts(&dir, 1);
    write_table(&dir, "extra", vec![("e", ints([Some(1)].into_iter()))], 8);
    std::fs::remove_file(dir.join("gone.parquet")).expect("the file removed");
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    let reasons: Vec<(&str, &str)> = catalog
        .listed()
        .iter()
        .map(|l| (l.table.as_str(), l.reason.as_str()))
        .collect();
    assert_eq!(reasons.len(), 3, "{reasons:?}");
    assert!(
        reasons[0].0 == "extra" && reasons[0].1.contains("not in the sidecar"),
        "{reasons:?}"
    );
    assert!(
        reasons[1].0 == "f" && reasons[1].1.contains("fingerprint"),
        "{reasons:?}"
    );
    assert!(
        reasons[2].0 == "gone" && reasons[2].1.contains("no file"),
        "{reasons:?}"
    );
    assert_eq!(catalog.column("f", "d"), None);
    assert_eq!(catalog.set_ndv("f", &["a", "b"]), None);
    assert_eq!(catalog.column("extra", "e"), None);
    assert!(catalog.column("dim", "k").is_some());
}

/// Each check at load drops the entry it contradicts and lists it; nothing is repaired.
#[test]
fn an_entry_the_footers_contradict_is_dropped_and_listed() {
    let dir = toy("catalog_checks");
    // `a`'s chunks record 2 distinct values each; DuckDB writes the count, the parquet crate not.
    rewrite_footer(&dir.join("f.parquet"), |footer| {
        for group in &mut footer.row_groups {
            let statistics = group.columns[2]
                .meta_data
                .as_mut()
                .and_then(|m| m.statistics.as_mut());
            statistics.expect("chunk statistics").distinct_count = Some(2);
        }
    });
    count(&dir, |sidecar| {
        set_ndv(sidecar, "f", "n", 9); // 12 rows, 4 NULL
        set_ndv(sidecar, "f", "a", 1); // a chunk records 2
        set_ndv(sidecar, "f", "b", 4); // values 0 to 2
        set_ndv(sidecar, "f", "a,b", 13); // 12 rows
    });
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(
        catalog.listed(),
        [
            listed("f", Some("a"), "NDV 1 is under a chunk's distinct count, 2"),
            listed("f", Some("b"), "NDV 4 is over its range, 3"),
            listed("f", Some("n"), "NDV 9 is over its rows less NULLs, 8"),
            listed("f", Some("a,b"), "NDV 13 is over its table's rows, 12"),
        ]
    );
    for column in ["n", "a", "b"] {
        assert_eq!(catalog.column("f", column), None, "{column}");
    }
    assert_eq!(catalog.set_ndv("f", &["a", "b"]), None);
    assert!(catalog.column("f", "d").is_some());
}

/// A check is made only where every chunk gives its figure: with one group's bounds and NULL
/// count gone, the range is unknown and the rows stand in for the rows less NULLs.
#[test]
fn a_check_whose_figure_a_chunk_lacks_is_not_made() {
    let dir = toy("catalog_unmade");
    rewrite_footer(&dir.join("f.parquet"), |footer| {
        for column in [1, 3] {
            let meta = footer.row_groups[1].columns[column].meta_data.as_mut();
            let statistics = meta
                .and_then(|m| m.statistics.as_mut())
                .expect("statistics");
            statistics.null_count = None;
            (statistics.min_value, statistics.max_value) = (None, None);
            (statistics.min, statistics.max) = (None, None);
        }
    });
    count(&dir, |sidecar| {
        set_ndv(sidecar, "f", "n", 12);
        set_ndv(sidecar, "f", "b", 4);
    });
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(catalog.listed(), []);
    assert_eq!(catalog.column("f", "n").map(|c| c.ndv), Some(12));
    assert_eq!(catalog.column("f", "b").map(|c| c.ndv), Some(4));
}

/// An integer column the file's Arrow schema hints as a dictionary is checked against its range
/// as its values are.
#[test]
fn a_dictionary_integer_is_checked_against_its_range() {
    let dir = toy("catalog_dictionary");
    let keys = Int32Array::from(vec![0, 1, 2, 0, 1, 2]);
    let values = Arc::new(Int64Array::from(vec![5, 6, 7]));
    let column = DictionaryArray::<Int32Type>::try_new(keys, values).expect("a dictionary");
    write_table(&dir, "g", vec![("k", Arc::new(column) as ArrayRef)], 8);
    count(&dir, |sidecar| set_ndv(sidecar, "g", "k", 4)); // 6 rows, values 5 to 7
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(
        catalog.listed(),
        [listed("g", Some("k"), "NDV 4 is over its range, 3")]
    );
}

/// A footer whose NULL counts exceed its rows leaves no values, and any NDV is over them.
#[test]
fn nulls_over_the_rows_leave_no_values() {
    let dir = toy("catalog_nulls_over_rows");
    rewrite_footer(&dir.join("f.parquet"), |footer| {
        let statistics = footer.row_groups[0].columns[0]
            .meta_data
            .as_mut()
            .and_then(|m| m.statistics.as_mut());
        statistics.expect("chunk statistics").null_count = Some(100);
    });
    count(&dir, |_| {});
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(
        catalog.listed(),
        [listed(
            "f",
            Some("d"),
            "NDV 12 is over its rows less NULLs, 0"
        )]
    );
}

/// Beside the data the exact sidecar is read where it exists, else the estimated one.
#[test]
fn beside_the_data_the_estimated_sidecar_is_read_where_no_exact_one_is() {
    let dir = toy("catalog_beside");
    let stats = dir.parent().expect("a parent").join("stats");
    std::fs::create_dir_all(&stats).expect("the stats directory");
    let list = CompositeList::parse("f(a, b)\n").expect("a list");
    let estimated = count_dataset(&dir, Method::Estimated, &list).expect("counted");
    std::fs::write(stats.join("toy.sf1.hll.json"), text(&estimated)).expect("the sidecar");
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(catalog.method(), Method::Estimated);
    assert!(catalog.listed().is_empty(), "{:?}", catalog.listed());
    count(&dir, |_| {});
    let catalog = StatisticsCatalog::open_beside(&dir).expect("the catalog");
    assert_eq!(catalog.method(), Method::Exact);
}
