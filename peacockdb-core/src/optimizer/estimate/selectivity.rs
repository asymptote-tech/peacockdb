//! A predicate's share of its input's rows by DuckDB's model, as the prototype's `estimator.py`
//! has it: a column holds its NDV values spread evenly between its least and greatest, and NULL
//! matches no comparison; what the statistics cannot speak to is the default 0.2, and is marked.

use std::collections::HashMap;

use super::lookups::as_number;
use super::predicate::{Frame, Op, Pred, conjuncts};
use crate::optimizer::{Bound, Column};
use crate::stats::Samples;

/// DuckDB's selectivity for a filter it has no statistics for.
pub(crate) const DEFAULT: f64 = 0.2;

/// The input a predicate reads: its columns by frame index, as many frames as its schema has, and
/// its rows.
pub(crate) struct Input<'c> {
    pub(crate) columns: &'c [Column],
    pub(crate) frames: usize,
    pub(crate) rows: f64,
}

/// One input column as a predicate reads it: its NDV floored to at least 1, its NULLs scaled to
/// the input's rows, and its base's bounds.
struct Seen<'c> {
    ndv: f64,
    nulls: f64,
    least: Option<&'c Bound>,
    greatest: Option<&'c Bound>,
}

impl<'c> Input<'c> {
    fn column(&self, at: usize) -> Option<&'c Column> {
        (at < self.frames).then(|| self.columns.get(at)).flatten()
    }

    fn seen(&self, at: usize) -> Option<Seen<'c>> {
        let column = self.column(at)?;
        let figures = column.figures.as_ref()?;
        Some(Seen {
            ndv: column.ndv.max(1.0).floor(),
            nulls: column.null_share * self.rows,
            least: figures.least.as_ref(),
            greatest: figures.greatest.as_ref(),
        })
    }

    fn null_share(&self, at: usize) -> Option<f64> {
        let seen = self.seen(at)?;
        Some(match self.rows == 0.0 {
            true => 0.0,
            false => (seen.nulls / self.rows).min(1.0),
        })
    }
}

/// What a default marks: nothing, one predicate, or bounds merged as their `AND`.
enum Mark<'m, 'e> {
    Nothing,
    One(&'m Pred<'e>),
    Anded(&'m [&'m Pred<'e>]),
}

struct Share<'s, 'c> {
    input: &'s Input<'c>,
    frame: &'s Frame<'s>,
    samples: Option<&'s Samples>,
    marks: Vec<String>,
}

/// The share of the input's rows `pred` keeps, a `LIKE` on a sampled base column read from
/// `samples`; and the predicates held at a default, as text, without repeats.
pub(crate) fn marked(
    pred: &Pred,
    input: &Input,
    frame: &Frame,
    samples: Option<&Samples>,
) -> (f64, Vec<String>) {
    let mut share = Share {
        input,
        frame,
        samples,
        marks: Vec::new(),
    };
    let kept = share.of(pred);
    let mut marks: Vec<String> = Vec::new();
    for mark in share.marks {
        if !marks.contains(&mark) {
            marks.push(mark);
        }
    }
    (kept, marks)
}

/// The NDV a filter leaves each column it pins, by its frame index: by an equality, an OR of
/// them, or a range among the predicate's conjuncts, the values it can still hold.
pub(crate) fn restricted(pred: &Pred, input: &Input, frame: &Frame) -> HashMap<usize, f64> {
    let mut share = Share {
        input,
        frame,
        samples: None,
        marks: Vec::new(),
    };
    let mut pinned: HashMap<usize, f64> = HashMap::new();
    let mut ranges: Vec<(usize, Vec<(Op, &Bound)>)> = Vec::new();
    for part in conjuncts(pred) {
        if let Some((column, values)) = value_set(part) {
            if let Some(seen) = input.seen(column) {
                let inside = values.iter().filter(|v| is_within(v, &seen)).count() as f64;
                let kept = pinned.get(&column).map_or(inside, |&n| n.min(inside));
                pinned.insert(column, kept);
            }
        } else if let Some(atom) = atom(part).filter(|a| a.1.is_range()) {
            push_bound(&mut ranges, atom.0, (atom.1, atom.2));
        }
    }
    for (column, bounds) in ranges {
        let (Some(seen), Some(nulls)) = (input.seen(column), input.null_share(column)) else {
            continue;
        };
        if nulls < 1.0 {
            let kept = seen.ndv * share.interval(column, &bounds, Mark::Nothing) / (1.0 - nulls);
            let kept = pinned.get(&column).map_or(kept, |&n| n.min(kept));
            pinned.insert(column, kept);
        }
    }
    pinned
}

impl Share<'_, '_> {
    fn of(&mut self, pred: &Pred) -> f64 {
        match pred {
            Pred::And(..) | Pred::Or(..) if !self.is_informed(pred) => {
                self.default(Mark::One(pred), DEFAULT)
            }
            Pred::And(..) => self.conjunction(&conjuncts(pred)),
            Pred::Or(left, right) => match value_set(pred) {
                Some((column, values)) => self.equal(column, &values, pred),
                None => {
                    let (left, right) = (self.of(left), self.of(right));
                    left + right - left * right
                }
            },
            Pred::Not(inner) => 1.0 - self.of(inner),
            Pred::Null {
                column: Some(column),
                negated,
                ..
            } => match self.input.null_share(*column) {
                None => self.default(Mark::One(pred), DEFAULT),
                Some(nulls) if *negated => 1.0 - nulls,
                Some(nulls) => nulls,
            },
            Pred::Like { negated, .. } => match self.sampled(pred) {
                Some(share) => share,
                None => {
                    let share = if *negated { 1.0 - DEFAULT } else { DEFAULT };
                    self.default(Mark::One(pred), share)
                }
            },
            _ => match atom(pred) {
                None => self.default(Mark::One(pred), DEFAULT),
                Some((column, Op::Eq, value)) => self.equal(column, &[value], pred),
                Some((column, Op::NotEq, value)) => match self.input.null_share(column) {
                    None => self.default(Mark::One(pred), DEFAULT),
                    Some(nulls) => (1.0 - nulls - self.equal(column, &[value], pred)).max(0.0),
                },
                Some((column, op, value)) => self.interval(column, &[(op, value)], Mark::One(pred)),
            },
        }
    }

    /// `share`, at most 1; `mark` marked.
    fn default(&mut self, mark: Mark, share: f64) -> f64 {
        let text = match mark {
            Mark::Nothing => None,
            Mark::One(pred) => Some(self.frame.text(pred)),
            Mark::Anded(parts) => Some(self.frame.anded_text(parts)),
        };
        self.marks.extend(text);
        share.min(1.0)
    }

    fn sampled(&self, pred: &Pred) -> Option<f64> {
        let Pred::Like {
            column: Some(column),
            pattern: Some(pattern),
            negated,
            ..
        } = pred
        else {
            return None;
        };
        let lineage = self.input.column(*column)?.lineage.as_ref()?;
        self.samples?
            .share(&lineage.table, &lineage.column, pattern, *negated)
    }

    /// The bounds on one column merged before anything multiplies: the product of every other
    /// conjunct, then of each column's range.
    fn conjunction(&mut self, parts: &[&Pred]) -> f64 {
        let mut ranges: Vec<(usize, Vec<(Op, &Bound)>, Vec<&Pred>)> = Vec::new();
        let mut product = 1.0;
        for &part in parts {
            match atom(part).filter(|a| a.1.is_range()) {
                Some((column, op, value)) => match ranges.iter_mut().find(|r| r.0 == column) {
                    Some(range) => {
                        range.1.push((op, value));
                        range.2.push(part);
                    }
                    None => ranges.push((column, vec![(op, value)], vec![part])),
                },
                None => product *= self.of(part),
            }
        }
        for (column, bounds, parts) in &ranges {
            product *= self.interval(*column, bounds, Mark::Anded(parts));
        }
        product
    }

    fn equal(&mut self, column: usize, values: &[&Bound], pred: &Pred) -> f64 {
        let Some(seen) = self.input.seen(column) else {
            return self.default(Mark::One(pred), DEFAULT);
        };
        let inside = values.iter().filter(|v| is_within(v, &seen)).count() as f64;
        let nulls = self.input.null_share(column).unwrap_or(0.0);
        (inside / seen.ndv.min(self.input.rows.max(1.0))).min(1.0) * (1.0 - nulls)
    }

    /// The share of the column's evenly spaced values every `(op, value)` bound keeps.
    fn interval(&mut self, column: usize, bounds: &[(Op, &Bound)], mark: Mark) -> f64 {
        let seen = self.input.seen(column);
        let numbers: Option<Vec<f64>> = bounds.iter().map(|(_, v)| as_number(v)).collect();
        let (Some(seen), Some(numbers)) = (seen, numbers) else {
            return self.default(mark, DEFAULT);
        };
        let low = seen.least.and_then(as_number);
        let high = seen.greatest.and_then(as_number);
        let (Some(low), Some(high)) = (low, high) else {
            return self.default(mark, DEFAULT.powf(bounds.len() as f64));
        };
        let nulls = self.input.null_share(column).unwrap_or(0.0);
        if high <= low {
            let kept = (bounds.iter().zip(&numbers)).all(|((op, _), &at)| holds(*op, low, at));
            return f64::from(u8::from(kept)) * (1.0 - nulls);
        }
        let step = match seen.ndv > 1.0 {
            true => (high - low) / (seen.ndv - 1.0),
            false => 0.0,
        };
        let (mut start, mut stop) = (low - step / 2.0, high + step / 2.0);
        for ((op, _), &at) in bounds.iter().zip(&numbers) {
            match op {
                Op::GtEq => start = start.max(at - step / 2.0),
                Op::Gt => start = start.max(at + step / 2.0),
                Op::LtEq => stop = stop.min(at + step / 2.0),
                _ => stop = stop.min(at - step / 2.0),
            }
        }
        let share = (stop - start).max(0.0) / (high - low + step);
        share.min(1.0) * (1.0 - nulls)
    }

    /// Whether an atom under `pred` has statistics to speak to it: an `AND` or `OR` of none is
    /// one unknown filter, not many.
    fn is_informed(&self, pred: &Pred) -> bool {
        match pred {
            Pred::And(left, right) | Pred::Or(left, right) => {
                self.is_informed(left) || self.is_informed(right)
            }
            Pred::Not(inner) => self.is_informed(inner),
            Pred::Null { column, .. } => column.is_some_and(|c| self.input.seen(c).is_some()),
            _ if self.sampled(pred).is_some() => true,
            _ => atom(pred).is_some_and(|(column, op, value)| {
                self.input.seen(column).is_some() && (!op.is_range() || as_number(value).is_some())
            }),
        }
    }
}

fn holds(op: Op, value: f64, at: f64) -> bool {
    match op {
        Op::Lt => value < at,
        Op::LtEq => value <= at,
        Op::Gt => value > at,
        Op::GtEq => value >= at,
        Op::Eq | Op::NotEq => unreachable!("a bound is a range"),
    }
}

fn atom<'p>(pred: &'p Pred) -> Option<(usize, Op, &'p Bound)> {
    match pred {
        Pred::Compare {
            atom: Some(atom), ..
        } => Some((atom.column, atom.op, &atom.value)),
        _ => None,
    }
}

fn push_bound<'p>(
    ranges: &mut Vec<(usize, Vec<(Op, &'p Bound)>)>,
    column: usize,
    bound: (Op, &'p Bound),
) {
    match ranges.iter_mut().find(|r| r.0 == column) {
        Some(range) => range.1.push(bound),
        None => ranges.push((column, vec![bound])),
    }
}

/// `(column, its distinct values)` where `pred` is an equality on a column, or an `OR` tree of
/// equalities on one column and nothing else.
fn value_set<'p>(pred: &'p Pred) -> Option<(usize, Vec<&'p Bound>)> {
    match pred {
        Pred::Or(left, right) => {
            let (column, mut values) = value_set(left)?;
            let (other, more) = value_set(right)?;
            if other != column {
                return None;
            }
            for value in more {
                if !values.iter().any(|v| is_same(v, value)) {
                    values.push(value);
                }
            }
            Some((column, values))
        }
        _ => match atom(pred)? {
            (column, Op::Eq, value) => Some((column, vec![value])),
            _ => None,
        },
    }
}

fn is_same(a: &Bound, b: &Bound) -> bool {
    match (a, b) {
        (Bound::Number(a), Bound::Number(b)) => a == b,
        (Bound::Text(a), Bound::Text(b)) => a == b,
        _ => false,
    }
}

/// Whether `value` can lie between the column's bounds: true where they are absent, or where the
/// two do not compare.
fn is_within(value: &Bound, seen: &Seen) -> bool {
    let (Some(least), Some(greatest)) = (seen.least, seen.greatest) else {
        return true;
    };
    match (value, least, greatest) {
        (Bound::Number(at), Bound::Number(low), Bound::Number(high)) => low <= at && at <= high,
        (Bound::Text(at), Bound::Text(low), Bound::Text(high)) => low <= at && at <= high,
        _ => true,
    }
}
