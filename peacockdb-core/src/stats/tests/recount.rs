//! The committed sf1 sidecars against the data: each recounted byte for byte, each opened with
//! nothing listed, and the estimated ones held to the exact ones within the measured bound.

use std::collections::HashMap;
use std::path::PathBuf;

use crate::stats::Method;
use crate::stats::analyze::count_tables;
use crate::stats::composites::CompositeList;
use crate::stats::sidecar::{parse, sidecar_of, text};
use crate::stats::{Listed, StatisticsCatalog};
use crate::test_support::{data_dir_for, testdata_root};

/// The largest of `max(estimate/exact, exact/estimate)` over every column and set of tpch and
/// tpcds at sf1, measured with the estimate's bounds and rounded up to the next 0.1 %.
const BOUND: f64 = 1.021;

/// Rule 3's slack: a key, an entry whose exact NDV is its non-NULL rows, reads at least this
/// share of them estimated, or the rule misses it.
const KEY_SHARE: f64 = 0.98;

fn sidecar_path(dataset: &str, method: Method) -> PathBuf {
    let suffix = match method {
        Method::Exact => "json",
        Method::Estimated => "hll.json",
    };
    testdata_root().join(format!("stats/{dataset}.sf1.{suffix}"))
}

fn committed(dataset: &str, method: Method) -> String {
    let path = sidecar_path(dataset, method);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn list(dataset: &str) -> CompositeList {
    let path = testdata_root().join(format!("stats/{dataset}.composites"));
    CompositeList::read(&path).unwrap_or_else(|e| panic!("{e}"))
}

fn assert_recounts(dataset: &str, method: Method) {
    let tables = count_tables(&data_dir_for(dataset, "1"), method, &list(dataset))
        .unwrap_or_else(|e| panic!("{dataset}: {e}"));
    assert!(
        text(&sidecar_of(method, &tables)) == committed(dataset, method),
        "{dataset}: the {method:?} count differs from {}: run `peacockdb analyze` over the data",
        sidecar_path(dataset, method).display()
    );
}

#[test]
fn the_exact_tpch_sidecar_is_what_analyze_counts() {
    assert_recounts("tpch", Method::Exact);
}

#[test]
fn the_exact_tpcds_sidecar_is_what_analyze_counts() {
    assert_recounts("tpcds", Method::Exact);
}

#[test]
fn the_exact_pbench_sidecar_is_what_analyze_counts() {
    assert_recounts("pbench", Method::Exact);
}

/// Each estimate against the committed exact count, after the bounds: within [`BOUND`], and a key
/// at least [`KEY_SHARE`] of its rows.
fn assert_estimates_hold(dataset: &str) {
    let tables = count_tables(
        &data_dir_for(dataset, "1"),
        Method::Estimated,
        &list(dataset),
    )
    .unwrap_or_else(|e| panic!("{dataset}: {e}"));
    assert!(
        text(&sidecar_of(Method::Estimated, &tables)) == committed(dataset, Method::Estimated),
        "{dataset}: the estimated count differs from {}: run `peacockdb analyze` over the data",
        sidecar_path(dataset, Method::Estimated).display()
    );
    let exact_tables = parse(&committed(dataset, Method::Exact)).expect("the exact sidecar");
    let exact_tables: HashMap<_, _> = exact_tables.tables.into_iter().collect();
    let (mut worst, mut moved) = ((1.0f64, String::new()), 0);
    for (table, counted) in &tables {
        let truth = &exact_tables[table];
        let truths: HashMap<String, u64> = (truth.columns.iter().map(|(c, e)| (c.clone(), e.ndv)))
            .chain(truth.sets.iter().map(|s| (s.columns.join(","), s.ndv)))
            .collect();
        let columns = counted
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.rows, c.raw, c.entry.ndv));
        let sets = counted
            .sets
            .iter()
            .map(|s| (s.entry.columns.join(","), s.rows, s.raw, s.entry.ndv));
        for (name, rows, raw, estimate) in columns.chain(sets) {
            let exact = truths[&name];
            let ratio = match (estimate, exact) {
                (0, 0) => 1.0,
                (0, _) | (_, 0) => f64::INFINITY,
                _ => (estimate as f64 / exact as f64).max(exact as f64 / estimate as f64),
            };
            moved += usize::from(raw != estimate);
            if ratio > worst.0 {
                worst = (ratio, format!("{table}.{name}"));
            }
            assert!(
                exact != rows || estimate as f64 >= KEY_SHARE * rows as f64,
                "{dataset} {table}.{name}: a key of {rows} rows reads {estimate}"
            );
        }
    }
    println!(
        "{dataset}: largest ratio {:.5} at {}; {moved} moved by the bounds",
        worst.0, worst.1
    );
    assert!(
        worst.0 <= BOUND,
        "{dataset}: {} reads {:.5} of its count",
        worst.1,
        worst.0
    );
}

#[test]
fn the_estimated_tpch_sidecar_recounts_and_holds_to_the_exact_one() {
    assert_estimates_hold("tpch");
}

#[test]
fn the_estimated_tpcds_sidecar_recounts_and_holds_to_the_exact_one() {
    assert_estimates_hold("tpcds");
}

#[test]
fn every_committed_sf1_sidecar_opens_against_its_data_with_nothing_listed() {
    for (dataset, method) in [
        ("tpch", Method::Exact),
        ("tpcds", Method::Exact),
        ("pbench", Method::Exact),
        ("tpch", Method::Estimated),
        ("tpcds", Method::Estimated),
    ] {
        let path = sidecar_path(dataset, method);
        let catalog = StatisticsCatalog::open(&path, &data_dir_for(dataset, "1"))
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(catalog.method(), method, "{}", path.display());
        let listed: &[Listed] = catalog.listed();
        assert!(listed.is_empty(), "{}: {listed:?}", path.display());
    }
}
