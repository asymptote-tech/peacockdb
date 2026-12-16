//! The observer at each `BuildDone`: the decisions it answers from the build's keys, the held
//! groups it carries between builds, and the facts it writes.

use std::path::Path;

use datafusion::arrow::datatypes::DataType;

use crate::executor::{
    BuildDone, BuildLane, CpuBackend, KeySummary, ObserverDecision, PlanIndex, StopPoint,
};
use crate::optimizer::filters::in_flight::answer;
use crate::optimizer::{DecisionLog, InFlight, LoaderOrdinals};
use crate::plan::{GpuCrossJoin, GpuNode, NodeRef, as_node_ref};
use crate::planner::OptimizerKnobs;
use crate::stats::FooterCache;
use crate::tests::filter_plans::{filtered, hash_join, inner, int64, keys, load, ordered_file};
use crate::tests::parquet::{scratch, write_table};

fn observer(root: &dyn GpuNode, footers: &FooterCache) -> InFlight {
    let index = PlanIndex::build(root).expect("an index");
    InFlight::new(root, footers, LoaderOrdinals::written(&index)).expect("the footers read")
}

/// `join`'s `BuildDone`, its build of `rows` on one lane with no batch, its probe region's
/// loads as the driver lists them.
fn event<'r>(
    index: &'r PlanIndex<'r>,
    join: usize,
    rows: u64,
    elsewhere: bool,
) -> BuildDone<'r, CpuBackend> {
    let shape = index.shape.joins.iter().find(|shape| shape.node == join);
    let region = &shape.expect("a join").probe;
    let loads = region
        .iter()
        .filter_map(|at| match as_node_ref(index.nodes[*at].node) {
            NodeRef::LoadParquet(load) => Some((*at, load)),
            _ => None,
        })
        .collect();
    BuildDone {
        join,
        lanes: vec![BuildLane { batch: None, rows }],
        loads,
        stop_point: StopPoint {
            builds: vec![join],
            covered: Vec::new(),
            elsewhere,
        },
    }
}

fn spanning(min: i128, max: i128) -> KeySummary {
    KeySummary {
        data_type: DataType::Int64,
        min: Some(min),
        max: Some(max),
        values: None,
        null: false,
    }
}

fn log_of(observer: &InFlight) -> String {
    let filters = OptimizerKnobs {
        filters: true,
        ..OptimizerKnobs::default()
    };
    let mut log = DecisionLog::new(filters);
    for fact in observer.facts() {
        log.record(fact);
    }
    log.text()
}

/// Columns `k` and `v`, each ordered: row group g holds `10g` to `10g + 9` in both.
fn two_columns(dir: &Path, table: &str, groups: i64) -> std::path::PathBuf {
    let values: Vec<i64> = (0..groups).flat_map(|g| [10 * g, 10 * g + 9]).collect();
    write_table(
        dir,
        table,
        vec![("k", int64(&values)), ("v", int64(&values))],
        2,
    )
}

#[test]
fn a_file_cut_short_fails_the_observer_before_the_run() {
    let dir = scratch("filters_cut_short");
    let path = ordered_file(&dir, "fact", 4);
    let bytes = std::fs::read(&path).expect("the file");
    std::fs::write(&path, &bytes[..bytes.len() - 3]).expect("the cut file");
    let dim = ordered_file(&dir, "dim", 1);
    let root = inner(filtered(keys(&dim, 1)), keys(&path, 4));
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let made = InFlight::new(
        root.as_ref(),
        &FooterCache::new(),
        LoaderOrdinals::written(&index),
    );
    let said = made.err().expect("a footer that does not read");
    assert!(
        said.contains(path.to_str().expect("a UTF-8 path")),
        "{said}"
    );
}

/// The join is node 0 over build nodes 1 and 2 and the fact load, node 3.
#[test]
fn two_candidates_on_one_load_keep_the_groups_both_keep() {
    let dir = scratch("filters_two_candidates");
    let columns = [("k", DataType::Int64), ("v", DataType::Int64)];
    let dim = load(&two_columns(&dir, "dim", 1), &columns, &[&[0]]);
    let fact = load(&two_columns(&dir, "fact", 4), &columns, &[&[0, 1, 2, 3]]);
    let root = hash_join(
        datafusion::common::JoinType::Inner,
        filtered(dim),
        fact,
        vec![(0, 0), (1, 1)],
        false,
        None,
    );
    let mut observer = observer(root.as_ref(), &FooterCache::new());
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let keys = [(0, spanning(10, 29)), (1, spanning(20, 39))];
    let decisions = answer(&mut observer, &event(&index, 0, 1, false), &keys);
    assert_eq!(
        decisions,
        [ObserverDecision::Prune {
            load: 3,
            row_groups: vec![2]
        }]
    );
    assert_eq!(
        log_of(&observer),
        "rules=filters\n\
         build loaders=0 keys=k,v rows=1 outside_started=no\n\
         fired filters=2 pruned=1\n\
         scan scan=1 build=0 started=no reached=yes survivors=2\n"
    );
}

/// The upper join is node 0 over build nodes 1 and 2. The lower join is node 3 over build nodes 4
/// and 5. The fact load, node 6, is under both.
#[test]
fn a_second_build_reads_the_groups_the_first_left() {
    let dir = scratch("filters_two_builds");
    let dim = ordered_file(&dir, "dim", 1);
    let fact = ordered_file(&dir, "fact", 4);
    let lower = inner(filtered(keys(&dim, 1)), keys(&fact, 4));
    let root = hash_join(
        datafusion::common::JoinType::Inner,
        filtered(keys(&dim, 1)),
        lower,
        vec![(0, 1)],
        false,
        None,
    );
    let mut observer = observer(root.as_ref(), &FooterCache::new());
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let first = answer(
        &mut observer,
        &event(&index, 0, 2, false),
        &[(0, spanning(10, 29))],
    );
    assert_eq!(
        first,
        [ObserverDecision::Prune {
            load: 6,
            row_groups: vec![1, 2]
        }]
    );
    let second = answer(
        &mut observer,
        &event(&index, 3, 3, true),
        &[(0, spanning(0, 39))],
    );
    assert_eq!(second, []);
    assert_eq!(
        log_of(&observer),
        "rules=filters\n\
         build loaders=0 keys=k rows=2 outside_started=no\n\
         build loaders=1 keys=k rows=3 outside_started=yes\n\
         fired filters=2 pruned=1\n\
         scan scan=1 build=0 started=no reached=no\n\
         scan scan=2 build=0 started=no reached=yes survivors=1,2\n\
         scan scan=2 build=1 started=no reached=yes survivors=1,2\n"
    );
}

#[test]
fn an_empty_build_leaves_no_group() {
    let dir = scratch("filters_empty_build");
    let dim = ordered_file(&dir, "dim", 1);
    let root = inner(
        filtered(keys(&dim, 1)),
        keys(&ordered_file(&dir, "fact", 4), 4),
    );
    let mut observer = observer(root.as_ref(), &FooterCache::new());
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let nothing = KeySummary::empty(DataType::Int64);
    let decisions = answer(&mut observer, &event(&index, 0, 0, false), &[(0, nothing)]);
    assert_eq!(
        decisions,
        [ObserverDecision::Prune {
            load: 3,
            row_groups: Vec::new()
        }]
    );
    assert!(log_of(&observer).contains("scan scan=1 build=0 started=no reached=yes survivors=-\n"));
}

#[test]
fn a_keyless_join_writes_its_build_and_decides_nothing() {
    let dir = scratch("filters_keyless_build");
    let dim = keys(&ordered_file(&dir, "dim", 1), 1);
    let fact = keys(&ordered_file(&dir, "fact", 4), 4);
    let schema = crate::tests::filter_plans::schema_of(fact.as_ref());
    let root = GpuCrossJoin::new(filtered(dim), fact, Some(vec![1]), schema);
    let mut observer = observer(&root, &FooterCache::new());
    let index = PlanIndex::build(&root).expect("an index");
    assert_eq!(answer(&mut observer, &event(&index, 0, 1, false), &[]), []);
    assert_eq!(
        log_of(&observer),
        "rules=filters\n\
         build loaders=0 keys=- rows=1 outside_started=no\n\
         fired filters=0 pruned=0\n\
         scan scan=1 build=0 started=no reached=no\n"
    );
}

#[test]
fn a_plan_with_no_join_fires_nothing() {
    let dir = scratch("filters_no_join");
    let root = keys(&ordered_file(&dir, "fact", 4), 4);
    let observer = observer(root.as_ref(), &FooterCache::new());
    assert_eq!(
        log_of(&observer),
        "rules=filters\nfired filters=0 pruned=0\n"
    );
}

/// The nodes are as in the test above. The lower join's keys keep one of the two groups the upper
/// join's left, so the fact load is pruned at both builds.
#[test]
fn a_second_build_narrows_the_groups_the_first_left() {
    let dir = scratch("filters_second_narrows");
    let dim = ordered_file(&dir, "dim", 1);
    let fact = ordered_file(&dir, "fact", 4);
    let lower = inner(filtered(keys(&dim, 1)), keys(&fact, 4));
    let root = hash_join(
        datafusion::common::JoinType::Inner,
        filtered(keys(&dim, 1)),
        lower,
        vec![(0, 1)],
        false,
        None,
    );
    let mut observer = observer(root.as_ref(), &FooterCache::new());
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let upper = [(0, spanning(10, 29))];
    answer(&mut observer, &event(&index, 0, 2, false), &upper);
    let lower = [(0, spanning(20, 39))];
    let second = answer(&mut observer, &event(&index, 3, 3, true), &lower);
    assert_eq!(
        second,
        [ObserverDecision::Prune {
            load: 6,
            row_groups: vec![2]
        }]
    );
    assert_eq!(
        log_of(&observer),
        "rules=filters\n\
         build loaders=0 keys=k rows=2 outside_started=no\n\
         build loaders=1 keys=k rows=3 outside_started=yes\n\
         fired filters=2 pruned=2\n\
         scan scan=1 build=0 started=no reached=no\n\
         scan scan=2 build=0 started=no reached=yes survivors=1,2\n\
         scan scan=2 build=1 started=no reached=yes survivors=2\n"
    );
}

/// A log value holds no space and no `=`.
#[test]
fn a_key_name_is_written_with_no_space_or_equals_sign() {
    let dir = scratch("filters_key_name");
    let dim = load(
        &ordered_file(&dir, "dim", 1),
        &[("a key=x", DataType::Int64)],
        &[&[0]],
    );
    let root = inner(filtered(dim), keys(&ordered_file(&dir, "fact", 4), 4));
    let mut observer = observer(root.as_ref(), &FooterCache::new());
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    answer(
        &mut observer,
        &event(&index, 0, 1, false),
        &[(0, spanning(0, 39))],
    );
    assert!(log_of(&observer).contains("build loaders=0 keys=a_key_x rows=1"));
}
