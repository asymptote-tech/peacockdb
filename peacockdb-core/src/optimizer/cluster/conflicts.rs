//! Conflict detection: each join's total eligibility set (TES), the relations that must be on each
//! of its sides before it applies; CD-A of Moerkotte, Fender and Eich (SIGMOD 2013, section 5), as
//! `scripts/exec_model/optimizer/conflicts.py` has it. A join is taken logically: a `Right…` join
//! is its `Left…` mirror, with its sides the other way round.

use datafusion::common::JoinType;

use crate::optimizer::Edge;

/// A join as conflict detection reads it: its logical type, the relations under each of its
/// sides, those its predicate reads on each, and whether it is strong: no residual and not
/// NULL-equal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Operator {
    pub(crate) kind: JoinType,
    pub(crate) left: u64,
    pub(crate) right: u64,
    pub(crate) reads_left: u64,
    pub(crate) reads_right: u64,
    pub(crate) strong: bool,
}

/// The join's logical type, and whether its plan sides are the other way round.
pub(crate) fn logical(join_type: JoinType) -> (JoinType, bool) {
    match join_type {
        JoinType::Right => (JoinType::Left, true),
        JoinType::RightSemi => (JoinType::LeftSemi, true),
        JoinType::RightAnti => (JoinType::LeftAnti, true),
        other => (other, false),
    }
}

/// Each operator's TES, as its relations on its (left, right) side.
pub(crate) fn eligibility(operators: &[Operator]) -> Vec<(u64, u64)> {
    let mut found = Vec::with_capacity(operators.len());
    for upper in operators {
        let mut tes = upper.reads_left | upper.reads_right;
        for lower in operators {
            let under = lower.left | lower.right;
            if under & !upper.left == 0 {
                if !assoc(lower, upper) {
                    tes |= lower.left;
                }
                if !l_asscom(lower, upper) {
                    tes |= lower.right;
                }
            } else if under & !upper.right == 0 {
                if !assoc(upper, lower) {
                    tes |= lower.right;
                }
                if !r_asscom(upper, lower) {
                    tes |= lower.left;
                }
            }
        }
        found.push((tes & upper.left, tes & upper.right));
    }
    found
}

fn keeps_one_side(kind: JoinType) -> bool {
    matches!(kind, JoinType::LeftSemi | JoinType::LeftAnti)
}

/// (e1 a e2) b e3 ≡ e1 a (e2 b e3), b's predicate reading e2 and e3.
fn assoc(a: &Operator, b: &Operator) -> bool {
    if a.kind == JoinType::Inner {
        return b.kind != JoinType::Full;
    }
    if keeps_one_side(a.kind) {
        return false;
    }
    if b.kind == JoinType::Left {
        return b.strong;
    }
    a.kind == JoinType::Full && b.kind == JoinType::Full && a.strong && b.strong
}

/// (e1 a e2) b e3 ≡ (e1 b e3) a e2, a reading e1 and e2, b e1 and e3.
fn l_asscom(a: &Operator, b: &Operator) -> bool {
    if a.kind != JoinType::Full && b.kind != JoinType::Full {
        return true;
    }
    if a.kind == JoinType::Full && b.kind == JoinType::Full {
        return a.strong && b.strong;
    }
    if a.kind == JoinType::Left {
        return a.strong;
    }
    if b.kind == JoinType::Left {
        return b.strong;
    }
    false
}

/// e1 a (e2 b e3) ≡ e2 b (e1 a e3), a reading e1 and e3, b e2 and e3.
fn r_asscom(a: &Operator, b: &Operator) -> bool {
    if a.kind == JoinType::Inner && b.kind == JoinType::Inner {
        return true;
    }
    a.kind == JoinType::Full && b.kind == JoinType::Full && a.strong && b.strong
}

/// The edges a join of the sets `left` and `right` applies, those with one side within each, or
/// `None` where there is none.
#[allow(dead_code)] // caller: join-order, which joins two sets of relations by their edges
pub(crate) fn joining(edges: &[Edge], left: u64, right: u64) -> Option<Vec<&Edge>> {
    let within = |mask: u64, set: u64| mask & !set == 0;
    let applied: Vec<&Edge> = (edges.iter())
        .filter(|e| {
            within(e.left, left) && within(e.right, right)
                || within(e.left, right) && within(e.right, left)
        })
        .collect();
    (!applied.is_empty()).then_some(applied)
}
