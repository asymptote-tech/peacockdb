//! A predicate lowered as the prototype lowers it (`engine_ir.py`) for its selectivity: each
//! column reference resolved to its place in the node's input, each `AND` and `OR` chain refolded
//! left-deep, and the atoms the estimate reads told apart; and its text, the default mark's.

use datafusion::common::ScalarValue;

use super::lookups::bound_of;
use crate::optimizer::Bound;
use crate::plan::{BinaryOp, ColumnRef, Expr, UnaryOp};
use crate::plan_text::{expr_text_naming, nested_expr_text_naming};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
}

impl Op {
    pub(crate) fn is_range(self) -> bool {
        matches!(self, Op::Lt | Op::LtEq | Op::Gt | Op::GtEq)
    }

    /// The same comparison with its operands swapped.
    fn flipped(self) -> Op {
        match self {
            Op::Lt => Op::Gt,
            Op::LtEq => Op::GtEq,
            Op::Gt => Op::Lt,
            Op::GtEq => Op::LtEq,
            same => same,
        }
    }
}

/// A column of the input compared with a literal: `column op value`.
#[derive(Debug, Clone)]
pub(crate) struct Atom {
    pub(crate) column: usize,
    pub(crate) op: Op,
    pub(crate) value: Bound,
}

pub(crate) enum Pred<'e> {
    And(Box<Pred<'e>>, Box<Pred<'e>>),
    Or(Box<Pred<'e>>, Box<Pred<'e>>),
    Not(Box<Pred<'e>>),
    /// `IS NULL`, or `IS NOT NULL` where `negated`; `column` where its operand is one.
    Null {
        column: Option<usize>,
        negated: bool,
        expr: &'e Expr,
    },
    /// `pattern` where it is a literal and the match case-sensitive: what a sample answers.
    Like {
        column: Option<usize>,
        pattern: Option<String>,
        negated: bool,
        expr: &'e Expr,
    },
    /// A comparison; `atom` where it is a column against a literal.
    Compare {
        atom: Option<Atom>,
        expr: &'e Expr,
    },
    Other(&'e Expr),
}

/// The names a mark gives the input's columns, and where a reference lands among them.
pub(crate) struct Frame<'f> {
    /// A name the input holds once as itself, a repeated one as `name@<index>`.
    pub(crate) names: Vec<String>,
    pub(crate) place: &'f dyn Fn(&ColumnRef) -> usize,
}

impl Frame<'_> {
    pub(crate) fn named<'f>(names: &[String], place: &'f dyn Fn(&ColumnRef) -> usize) -> Frame<'f> {
        let framed = names
            .iter()
            .enumerate()
            .map(
                |(at, name)| match names.iter().filter(|n| *n == name).count() {
                    1 => name.clone(),
                    _ => format!("{name}@{at}"),
                },
            )
            .collect();
        Frame {
            names: framed,
            place,
        }
    }

    fn column(&self, expr: &Expr) -> Option<usize> {
        match expr {
            Expr::Column(reference) => Some((self.place)(reference)),
            _ => None,
        }
    }

    fn name(&self, reference: &ColumnRef) -> String {
        let at = (self.place)(reference);
        self.names
            .get(at)
            .cloned()
            .unwrap_or_else(|| reference.name.clone())
    }

    pub(crate) fn lower<'e>(&self, expr: &'e Expr) -> Pred<'e> {
        match expr {
            Expr::Binary {
                op: op @ (BinaryOp::And | BinaryOp::Or),
                ..
            } => {
                let mut operands = Vec::new();
                chain(expr, *op, &mut operands);
                let mut lowered = operands.into_iter().map(|e| self.lower(e));
                let first = lowered.next().expect("a chain of at least two");
                lowered.fold(first, |folded, next| match op {
                    BinaryOp::And => Pred::And(Box::new(folded), Box::new(next)),
                    _ => Pred::Or(Box::new(folded), Box::new(next)),
                })
            }
            Expr::Binary {
                left, op, right, ..
            } => match comparison(*op) {
                Some(op) => Pred::Compare {
                    atom: self.atom(left, op, right),
                    expr,
                },
                None => Pred::Other(expr),
            },
            Expr::Unary {
                op: UnaryOp::Not,
                arg,
            } => Pred::Not(Box::new(self.lower(arg))),
            Expr::Unary {
                op: op @ (UnaryOp::IsNull | UnaryOp::IsNotNull),
                arg,
            } => Pred::Null {
                column: self.column(arg),
                negated: *op == UnaryOp::IsNotNull,
                expr,
            },
            Expr::Like {
                expr: inner,
                pattern,
                negated,
                case_insensitive,
            } => Pred::Like {
                column: self.column(inner),
                pattern: literal_string(pattern).filter(|_| !case_insensitive),
                negated: *negated,
                expr,
            },
            _ => Pred::Other(expr),
        }
    }

    /// `column op literal`, from either order.
    fn atom(&self, left: &Expr, op: Op, right: &Expr) -> Option<Atom> {
        match (left, right) {
            (Expr::Column(_), Expr::Literal(value)) => Some(Atom {
                column: self.column(left)?,
                op,
                value: literal(value),
            }),
            (Expr::Literal(value), Expr::Column(_)) => Some(Atom {
                column: self.column(right)?,
                op: op.flipped(),
                value: literal(value),
            }),
            _ => None,
        }
    }

    /// The mark's text of `pred`.
    pub(crate) fn text(&self, pred: &Pred) -> String {
        let name = |reference: &ColumnRef| self.name(reference);
        match pred {
            Pred::And(left, right) => format!("{} AND {}", self.nested(left), self.nested(right)),
            Pred::Or(left, right) => format!("{} OR {}", self.nested(left), self.nested(right)),
            Pred::Not(inner) => format!("NOT {}", self.nested(inner)),
            Pred::Null { expr, .. }
            | Pred::Like { expr, .. }
            | Pred::Compare { expr, .. }
            | Pred::Other(expr) => expr_text_naming(expr, &name),
        }
    }

    /// The text of several predicates ANDed left-deep, as the prototype marks merged bounds: what
    /// [`Self::text`] gives the `AND` they would lower to.
    pub(crate) fn anded_text(&self, parts: &[&Pred]) -> String {
        let Some((first, rest)) = parts.split_first().filter(|(_, rest)| !rest.is_empty()) else {
            return self.text(parts[0]);
        };
        let mut text = self.nested(first);
        for (at, part) in rest.iter().enumerate() {
            text = match at {
                0 => format!("{text} AND {}", self.nested(part)),
                _ => format!("({text}) AND {}", self.nested(part)),
            };
        }
        text
    }

    fn nested(&self, pred: &Pred) -> String {
        let name = |reference: &ColumnRef| self.name(reference);
        match pred {
            Pred::And(..) | Pred::Or(..) => format!("({})", self.text(pred)),
            Pred::Not(_) => self.text(pred),
            Pred::Null { expr, .. }
            | Pred::Like { expr, .. }
            | Pred::Compare { expr, .. }
            | Pred::Other(expr) => nested_expr_text_naming(expr, &name),
        }
    }
}

/// The operands of a chain of `op`, left to right, through every nested `op`.
fn chain<'e>(expr: &'e Expr, op: BinaryOp, into: &mut Vec<&'e Expr>) {
    match expr {
        Expr::Binary {
            left,
            op: found,
            right,
            ..
        } if *found == op => {
            chain(left, op, into);
            chain(right, op, into);
        }
        other => into.push(other),
    }
}

fn comparison(op: BinaryOp) -> Option<Op> {
    match op {
        BinaryOp::Eq => Some(Op::Eq),
        BinaryOp::NotEq => Some(Op::NotEq),
        BinaryOp::Lt => Some(Op::Lt),
        BinaryOp::LtEq => Some(Op::LtEq),
        BinaryOp::Gt => Some(Op::Gt),
        BinaryOp::GtEq => Some(Op::GtEq),
        _ => None,
    }
}

/// A literal on the number line; a NULL one has no order.
fn literal(value: &ScalarValue) -> Bound {
    match value.is_null() {
        true => Bound::Unordered,
        false => bound_of(value),
    }
}

fn literal_string(pattern: &Expr) -> Option<String> {
    match pattern {
        Expr::Literal(ScalarValue::Utf8(Some(text)))
        | Expr::Literal(ScalarValue::LargeUtf8(Some(text)))
        | Expr::Literal(ScalarValue::Utf8View(Some(text))) => Some(text.clone()),
        _ => None,
    }
}

/// `pred`'s top-level `AND` operands, left to right.
pub(crate) fn conjuncts<'p, 'e>(pred: &'p Pred<'e>) -> Vec<&'p Pred<'e>> {
    match pred {
        Pred::And(left, right) => {
            let mut parts = conjuncts(left);
            parts.extend(conjuncts(right));
            parts
        }
        other => vec![other],
    }
}
