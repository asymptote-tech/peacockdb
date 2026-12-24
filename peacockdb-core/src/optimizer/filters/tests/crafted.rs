//! Crafted footers against one build key. In each file the group with the matching row stays.
//! The group whose bounds miss it goes, whatever the footer leaves out.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Decimal128Array, Int64Array};
use datafusion::arrow::datatypes::DataType;
use datafusion::parquet::format::Statistics;

use crate::executor::{BuildDone, BuildLane, CpuBackend, KeySummary, PlanIndex, StopPoint};
use crate::optimizer::filters::in_flight::answer;
use crate::optimizer::{DecisionLog, InFlight, LoaderOrdinals};
use crate::plan::{NodeRef, as_node_ref};
use crate::planner::OptimizerKnobs;
use crate::stats::FooterCache;
use crate::tests::filter_plans::{filtered, inner, load};
use crate::tests::parquet::{rewrite_footer, scratch, write_table};

fn one(key: i128) -> KeySummary {
    KeySummary {
        data_type: DataType::Int64,
        min: Some(key),
        max: Some(key),
        values: Some(vec![key]),
        null: false,
    }
}

/// The row groups of the probe load that stay at the join's `BuildDone`, the join reading
/// `column` of `file`, `groups` groups, declared `declared`, against `keys`.
fn survivors(
    file: &Path,
    column: &str,
    groups: u32,
    declared: DataType,
    keys: KeySummary,
    footers: &FooterCache,
) -> Vec<u32> {
    let all: Vec<u32> = (0..groups).collect();
    let build = load(
        Path::new("/dim.parquet"),
        &[("key", declared.clone())],
        &[&[0]],
    );
    let probe = load(file, &[(column, declared)], &[&all]);
    let root = inner(filtered(build), probe);
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let mut observer = InFlight::new(root.as_ref(), footers, LoaderOrdinals::written(&index))
        .expect("the footer reads");
    let NodeRef::LoadParquet(scan) = as_node_ref(index.nodes[3].node) else {
        panic!("node 3 is the probe load")
    };
    let event: BuildDone<'_, CpuBackend> = BuildDone {
        join: 0,
        lanes: vec![BuildLane {
            batch: None,
            rows: 1,
        }],
        loads: vec![(3, scan)],
        stop_point: StopPoint {
            builds: vec![0],
            covered: Vec::new(),
            elsewhere: false,
        },
    };
    answer(&mut observer, &event, &[(0, keys)]);
    let mut log = DecisionLog::new(OptimizerKnobs {
        filters: true,
        ..OptimizerKnobs::default()
    });
    observer
        .facts()
        .into_iter()
        .for_each(|fact| log.record(fact));
    let text = log.text();
    let listed = text
        .lines()
        .find_map(|line| line.split_once("reached=yes survivors="))
        .unwrap_or_else(|| panic!("no candidate reached the load:\n{text}"))
        .1;
    match listed {
        "-" => Vec::new(),
        groups => groups
            .split(',')
            .map(|g| g.parse().expect("a group"))
            .collect(),
    }
}

/// Group 0 holds the key 5; group 1, from 100 to 109, does not.
fn integers(dir: &Path) -> std::path::PathBuf {
    let values = Int64Array::from(vec![5, 6, 100, 109]);
    write_table(dir, "fact", vec![("k", Arc::new(values) as ArrayRef)], 2)
}

fn statistics_of(
    footer: &mut datafusion::parquet::format::FileMetaData,
    group: usize,
) -> &mut Statistics {
    let meta = footer.row_groups[group].columns[0].meta_data.as_mut();
    meta.and_then(|m| m.statistics.as_mut())
        .expect("chunk statistics")
}

#[test]
fn a_group_whose_footer_has_no_statistics_stays() {
    let dir = scratch("filters_crafted_absent");
    let path = integers(&dir);
    rewrite_footer(&path, |footer| {
        footer.row_groups[0].columns[0]
            .meta_data
            .as_mut()
            .expect("chunk metadata")
            .statistics = None;
    });
    let kept = survivors(&path, "k", 2, DataType::Int64, one(5), &FooterCache::new());
    assert_eq!(kept, [0]);
}

#[test]
fn a_group_with_a_null_bound_stays() {
    let dir = scratch("filters_crafted_null_bound");
    let path = integers(&dir);
    rewrite_footer(&path, |footer| {
        let statistics = statistics_of(footer, 0);
        (statistics.min_value, statistics.min) = (None, None);
    });
    let kept = survivors(&path, "k", 2, DataType::Int64, one(5), &FooterCache::new());
    assert_eq!(kept, [0]);
}

/// Unscaled at scale 2: group 0 holds 5.05; group 1, from 100.00 to 100.09, does not.
fn decimal_file(dir: &Path, precision: u8) -> std::path::PathBuf {
    let values = Decimal128Array::from_iter_values([500, 506, 10_000, 10_009])
        .with_precision_and_scale(precision, 2)
        .expect("a decimal type");
    write_table(
        dir,
        &format!("p{precision}"),
        vec![("d", Arc::new(values) as ArrayRef)],
        2,
    )
}

/// Precision 5, 15 and 25 store as INT32, INT64 and fixed-length bytes.
#[test]
fn decimals_of_one_scale_prune_whatever_their_storage() {
    let dir = scratch("filters_crafted_decimals");
    for precision in [5, 15, 25] {
        let path = decimal_file(&dir, precision);
        let declared = DataType::Decimal128(precision, 2);
        let kept = survivors(&path, "d", 2, declared, one(505), &FooterCache::new());
        assert_eq!(kept, [0], "precision {precision}");
    }
}

/// Group 0's maximum is rewritten to 5.00, below its row of 5.05. It is marked inexact, as a
/// truncated bound is. Read as exact, it would drop the group.
#[test]
fn a_group_whose_bounds_are_inexact_stays() {
    let dir = scratch("filters_crafted_inexact");
    let path = decimal_file(&dir, 25);
    rewrite_footer(&path, |footer| {
        let statistics = statistics_of(footer, 0);
        statistics.max_value = statistics.min_value.clone();
        statistics.is_max_value_exact = Some(false);
    });
    let declared = DataType::Decimal128(25, 2);
    let kept = survivors(&path, "d", 2, declared, one(505), &FooterCache::new());
    assert_eq!(kept, [0]);
}

/// Group 2 holds NULL keys alone, so it has no bounds and stays, as stage F keeps it.
#[test]
fn a_group_of_null_keys_alone_stays() {
    let dir = scratch("filters_crafted_nulls");
    let values = Int64Array::from(vec![Some(5), Some(6), Some(100), Some(109), None, None]);
    let path = write_table(&dir, "fact", vec![("k", Arc::new(values) as ArrayRef)], 2);
    let kept = survivors(&path, "k", 3, DataType::Int64, one(5), &FooterCache::new());
    assert_eq!(kept, [0, 2]);
}

/// A footer the cache decoded before gives the survivors a fresh read gives.
#[test]
fn a_cached_footer_gives_the_same_survivors() {
    let dir = scratch("filters_crafted_cache");
    let path = integers(&dir);
    let fresh = survivors(&path, "k", 2, DataType::Int64, one(5), &FooterCache::new());
    let cache = FooterCache::new();
    cache.ranges(&path, "k").expect("a footer");
    let cached = survivors(&path, "k", 2, DataType::Int64, one(5), &cache);
    assert_eq!(cache.counts(), (1, 1));
    assert_eq!((fresh.as_slice(), cached.as_slice()), (&[0][..], &[0][..]));
}
