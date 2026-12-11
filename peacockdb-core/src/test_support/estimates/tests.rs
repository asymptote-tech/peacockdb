//! What the sweep calls unsound in one node's estimate, and each node's post-order place.

use super::{post_order, unsound};
use crate::optimizer::{Estimate, Estimator};
use crate::tests::plans::{filter, join, source, union, unload};

fn one_column(rows: f64, ndv: f64, null_share: f64) -> Estimate {
    let mut estimate = Estimator::shaped(rows, vec![None]);
    estimate.columns[0].ndv = ndv;
    estimate.columns[0].null_share = null_share;
    estimate
}

#[test]
fn a_sound_estimate_holds_no_problem() {
    assert_eq!(
        unsound(&one_column(10.0, 4.0, 0.5), 8.125),
        Vec::<String>::new()
    );
}

#[test]
fn a_width_that_is_not_finite_or_is_negative_is_unsound() {
    for width in [f64::NAN, f64::INFINITY, -1.0] {
        let found = unsound(&one_column(10.0, 4.0, 0.0), width);
        assert_eq!(found.len(), 1, "width {width}: {found:?}");
        assert!(found[0].starts_with("width "), "{found:?}");
    }
}

#[test]
fn rows_an_ndv_and_a_null_share_out_of_range_are_unsound() {
    assert_eq!(unsound(&one_column(f64::NAN, 0.0, 0.0), 1.0).len(), 1);
    assert_eq!(unsound(&one_column(10.0, 11.0, 0.0), 1.0).len(), 1);
    assert_eq!(unsound(&one_column(10.0, 4.0, 1.5), 1.0).len(), 1);
}

#[test]
fn a_branching_tree_s_nodes_take_their_post_order_places() {
    // Preorder: unload, join, filter, a, union, b, c.
    let branches = union(vec![source("b", 1), source("c", 1)]);
    let tree = unload(join(filter(source("a", 1)), branches));
    let mut posts = vec![usize::MAX; 7];
    post_order(tree.as_ref(), &mut 0, &mut 0, &mut posts);
    assert_eq!(posts, [6, 5, 1, 0, 4, 2, 3]);
}
