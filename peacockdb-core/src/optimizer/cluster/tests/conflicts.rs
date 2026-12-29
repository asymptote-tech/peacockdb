//! Conflict detection: each join's TES, and what a join of two sets applies (`test_conflicts.py`).

use datafusion::common::JoinType;

use crate::optimizer::Edge;
use crate::optimizer::cluster::assembly::between;
use crate::optimizer::cluster::conflicts::{Operator, eligibility, joining};

const N: u64 = 0b0001;
const C: u64 = 0b0010;
const O: u64 = 0b0100;
const L: u64 = 0b1000;

/// A strong join over `left` and `right` whose predicate reads both whole.
fn op(kind: JoinType, left: u64, right: u64) -> Operator {
    reading(kind, left, right, left, right)
}

fn reading(kind: JoinType, left: u64, right: u64, reads_left: u64, reads_right: u64) -> Operator {
    Operator {
        kind,
        left,
        right,
        reads_left,
        reads_right,
        strong: true,
    }
}

#[test]
fn an_inner_join_over_a_left_join_s_preserved_side_may_go_below_it() {
    // left-join-reorder: σ(nation) ⋈ (customer ⟕ orders), the inner key on customer.
    let tes = eligibility(&[
        reading(JoinType::Inner, N, C | O, N, C),
        op(JoinType::Left, C, O),
    ]);
    assert_eq!(tes, [(N, C), (C, O)]);
}

#[test]
fn an_inner_join_over_a_left_join_s_null_supplying_side_needs_both_its_sides() {
    // left-join-fixed: σ(lineitem) ⋈ (customer ⟕ orders), the inner key on orders.
    let tes = eligibility(&[
        reading(JoinType::Inner, L, C | O, L, O),
        op(JoinType::Left, C, O),
    ]);
    assert_eq!(tes, [(L, C | O), (C, O)]);
}

#[test]
fn an_inner_join_over_a_semi_or_anti_join_s_kept_side_may_go_below_it() {
    for kind in [JoinType::LeftSemi, JoinType::LeftAnti] {
        let tes = eligibility(&[reading(JoinType::Inner, N, C | O, N, C), op(kind, C, O)]);
        assert_eq!(tes, [(N, C), (C, O)], "{kind:?}");
    }
}

#[test]
fn a_semi_join_waits_for_every_join_under_its_other_side() {
    let tes = eligibility(&[
        reading(JoinType::LeftSemi, C, O | L, C, O),
        op(JoinType::Inner, O, L),
    ]);
    assert_eq!(tes, [(C, O | L), (O, L)]);
}

#[test]
fn two_left_joins_reassociate_only_where_the_upper_key_rejects_nulls() {
    let lower = op(JoinType::Left, N, C);
    let upper = reading(JoinType::Left, N | C, O, C, O);
    assert_eq!(eligibility(&[upper, lower])[0], (C, O));
    let weak = Operator {
        strong: false,
        ..upper
    };
    assert_eq!(eligibility(&[weak, lower])[0], (N | C, O));
}

#[test]
fn a_join_of_two_sets_applies_each_edge_with_one_side_within_each() {
    let (inner, other) = (between(N, C), between(N, O));
    let left = Edge {
        kind: JoinType::Left,
        ..between(C, O)
    };
    let both = [inner.clone(), other.clone()];
    assert_eq!(joining(&both, C | O, N), Some(vec![&inner, &other]));
    assert_eq!(joining(&both, N | C, O), Some(vec![&other]));
    let with_left = [inner.clone(), left.clone()];
    assert_eq!(joining(&with_left, N | C, O), Some(vec![&left]));
    assert_eq!(joining(&with_left, N, O), None);
    // A hyperedge joins only sets that hold each of its sides whole.
    let hyper = [between(C, N | O)];
    assert_eq!(joining(&hyper, C | N, O), None);
    assert_eq!(joining(&hyper, C, N | O), Some(vec![&hyper[0]]));
}
