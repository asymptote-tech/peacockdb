//! The default mark: an estimate carries the predicates it holds at a default selectivity, up
//! through every node above, each once; and a `LIKE` read from a column's sample is no default.

use datafusion::common::JoinType;

use super::{Table, Toy, binary, col, filter, hash_join, int, ints, like, strings, unload};
use crate::optimizer::Estimator;
use crate::optimizer::estimate::selectivity::DEFAULT;
use crate::plan::{BinaryOp, Expr, GpuNode};
use crate::stats::Samples;

fn toy(name: &str) -> Toy {
    let names = (0..100).map(|i| match i < 5 {
        true => format!("forest {i}"),
        false => format!("green {i}"),
    });
    let tables: Vec<Table> = vec![
        (
            "part",
            vec![
                ("pk", ints(0..100)),
                ("name", strings(names)),
                ("size", ints((0..100).map(|i| i % 10))),
            ],
            1 << 20,
        ),
        (
            "supply",
            vec![("sk", ints((0..1000).map(|i| i % 100)))],
            1 << 20,
        ),
    ];
    Toy::new(name, tables, &[])
}

/// Part filtered by `predicate` joined to supply: unload, join, filter, part's scan, supply's
/// scan, in that order.
fn plan(toy: &Toy, predicate: Expr) -> Box<dyn GpuNode> {
    let part = toy.scan("part", &["pk", "name", "size"]);
    let kept = filter(part, predicate, Some(vec![0]));
    let supply = toy.scan("supply", &["sk"]);
    unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        kept,
        supply,
        Some(vec![1]),
    ))
}

fn forest(negated: bool) -> Expr {
    like(col(1, "name"), "forest%", negated)
}

fn marks(found: &Estimator, at: usize) -> Vec<String> {
    found.at(at).marks.clone()
}

#[test]
fn a_default_selectivity_marks_its_filter_and_every_node_above() {
    let toy = toy("marked");
    let tree = plan(&toy, forest(false));
    let found = toy.estimate(tree.as_ref());
    assert_eq!(found.at(2).rows, 100.0 * DEFAULT);
    let mark = vec!["name LIKE forest%".to_string()];
    assert_eq!(
        (marks(&found, 0), marks(&found, 1), marks(&found, 2)),
        (mark.clone(), mark.clone(), mark)
    );
    assert!(marks(&found, 3).is_empty() && marks(&found, 4).is_empty());
}

#[test]
fn a_selectivity_the_statistics_speak_to_marks_nothing() {
    let toy = toy("unmarked");
    let tree = plan(&toy, binary(col(2, "size"), BinaryOp::Eq, int(3)));
    let found = toy.estimate(tree.as_ref());
    assert!(found.estimates().iter().all(|e| e.marks.is_empty()));
}

#[test]
fn one_mark_through_two_children_is_counted_once() {
    let toy = toy("twice");
    let side = || {
        filter(
            toy.scan("part", &["pk", "name", "size"]),
            forest(false),
            Some(vec![0]),
        )
    };
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        side(),
        side(),
        None,
    ));
    let found = toy.estimate(tree.as_ref());
    assert_eq!(found.at(0).marks, vec!["name LIKE forest%".to_string()]);
}

#[test]
fn a_sampled_like_is_its_share_of_the_sample_and_no_default() {
    let toy = toy("sampled");
    let samples = Samples::parse("== part.name null_ppm=250000\nforest 1\ngreen 2\ngreen 3\n\\N\n");
    let samples = samples.unwrap();
    let tree = plan(&toy, forest(false));
    let found = toy.estimate_with(tree.as_ref(), Some(&samples));
    assert!((found.at(2).rows - 100.0 * (1.0 / 3.0) * 0.75).abs() < 1e-9);
    assert!(found.at(2).marks.is_empty());
    let negated = plan(&toy, forest(true));
    let found = toy.estimate_with(negated.as_ref(), Some(&samples));
    assert!((found.at(2).rows - 100.0 * (2.0 / 3.0) * 0.75).abs() < 1e-9);
}

#[test]
fn a_sample_no_value_matches_still_keeps_one_in_two_thousand_and_forty_eight() {
    let toy = toy("floor");
    let samples = Samples::parse("== part.name null_ppm=0\ngreen 2\n").unwrap();
    let tree = plan(&toy, forest(false));
    let found = toy.estimate_with(tree.as_ref(), Some(&samples));
    assert_eq!(found.at(2).rows, 100.0 / 2048.0);
}

#[test]
fn a_sample_of_another_column_leaves_the_default() {
    let toy = toy("other_column");
    let samples = Samples::parse("== part.size null_ppm=0\nforest 1\n").unwrap();
    let tree = plan(&toy, forest(false));
    let found = toy.estimate_with(tree.as_ref(), Some(&samples));
    assert_eq!(found.at(2).rows, 100.0 * DEFAULT);
    assert_eq!(found.at(2).marks.len(), 1);
}
