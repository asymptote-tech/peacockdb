//! The answer rule (`optimizer-port-design.md`, section 1): two answers' rows held to each other
//! by what fixes their order — the ORDER BY columns by position, rows tied on them as a multiset
//! (#306), an unordered `LIMIT` by its count. Pure: rows of cells in, a verdict out.
//!
//! An opt answer meets the written one by it; DuckDB's and the device's `no_sort` comparisons
//! take the same keys. Which [`AnswerOrder`] a query has is read off DataFusion's plan by
//! `order_hazard::answer_order_of`.

use std::cmp::Ordering;

use super::AnswerOrder;
use super::result_text::nan_settles;

#[cfg(test)]
mod tests;

/// How two cells of a line are held equal: as text, or numerically within a relative tolerance
/// (`golden(…, approx_std)`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum CellClass {
    Exact,
    Within(f64),
}

impl CellClass {
    pub(crate) fn holds(self, a: &str, b: &str) -> bool {
        match self {
            CellClass::Exact => a == b,
            CellClass::Within(tol) => a == b || within(a, b, tol),
        }
    }
}

/// Both cells numbers, within `tol` relative to the first, NaN equal only to NaN.
fn within(a: &str, b: &str, tol: f64) -> bool {
    let (Ok(a), Ok(b)) = (a.parse::<f64>(), b.parse::<f64>()) else {
        return false;
    };
    if let Some(settled) = nan_settles(a, b) {
        return settled;
    }
    let difference = (a - b).abs();
    match a != 0.0 {
        true => difference / a.abs() <= tol,
        false => difference <= tol,
    }
}

/// [`same_rows`] with every cell held under one class.
pub(crate) fn rows_meet(
    order: &AnswerOrder,
    want: &[Vec<String>],
    got: &[Vec<String>],
    names: [&str; 2],
    class: CellClass,
) -> Result<(), String> {
    let numeric = matches!(class, CellClass::Within(_));
    same_rows(
        order,
        want,
        got,
        names,
        &|_, a, b| class.holds(a, b),
        &|_| numeric,
    )
}

/// `got`'s rows against `want`'s under `order`. `cell(column, a, b)` holds two cells equal;
/// `numeric(column)` says whether a multiset pairs that column by its number, so a cell inside a
/// tolerance cannot reorder the rows the pairing sorts. `names` name the two sides in a refusal.
pub(crate) fn same_rows(
    order: &AnswerOrder,
    want: &[Vec<String>],
    got: &[Vec<String>],
    names: [&str; 2],
    cell: &dyn Fn(usize, &str, &str) -> bool,
    numeric: &dyn Fn(usize) -> bool,
) -> Result<(), String> {
    if want.len() != got.len() {
        return Err(format!(
            "{} holds {} rows and {} {}",
            names[0],
            want.len(),
            names[1],
            got.len()
        ));
    }
    let rows = Rows {
        want,
        got,
        names,
        cell,
        numeric,
    };
    match order {
        AnswerOrder::Unordered => rows.multiset(0, want.len()),
        AnswerOrder::Sequence => rows.sequence(),
        AnswerOrder::UnorderedLimit { skip, fetch } => match *skip == 0 && want.len() < *fetch {
            true => rows.multiset(0, want.len()),
            false => Ok(()),
        },
        AnswerOrder::Keyed { keys, skip, fetch } => rows.keyed(keys, *skip, *fetch),
    }
}

struct Rows<'a> {
    want: &'a [Vec<String>],
    got: &'a [Vec<String>],
    names: [&'a str; 2],
    cell: &'a dyn Fn(usize, &str, &str) -> bool,
    numeric: &'a dyn Fn(usize) -> bool,
}

impl Rows<'_> {
    fn same_row(&self, at: &str, want: &[String], got: &[String]) -> Result<(), String> {
        if want.len() != got.len() {
            return Err(format!(
                "{at}: {} has {} cells and {} {}",
                self.names[0],
                want.len(),
                self.names[1],
                got.len()
            ));
        }
        for (column, (a, b)) in want.iter().zip(got).enumerate() {
            if !(self.cell)(column, a, b) {
                return Err(format!(
                    "{at}, column {column}: {} `{a}`, {} `{b}`",
                    self.names[0], self.names[1]
                ));
            }
        }
        Ok(())
    }

    fn sequence(&self) -> Result<(), String> {
        for (at, (want, got)) in self.want.iter().zip(self.got).enumerate() {
            self.same_row(&format!("row {at}"), want, got)?;
        }
        Ok(())
    }

    /// Rows `from..to` of both sides as multisets: each side sorted by its text cells and then
    /// its numeric ones as numbers, then paired.
    fn multiset(&self, from: usize, to: usize) -> Result<(), String> {
        let (mut want, mut got): (Vec<&Vec<String>>, Vec<&Vec<String>>) = (
            self.want[from..to].iter().collect(),
            self.got[from..to].iter().collect(),
        );
        want.sort_by(|a, b| self.pairing(a, b));
        got.sort_by(|a, b| self.pairing(a, b));
        let at = format!("rows {from}..{to} as a multiset");
        for (want, got) in want.into_iter().zip(got) {
            self.same_row(&at, want, got)?;
        }
        Ok(())
    }

    fn pairing(&self, a: &[String], b: &[String]) -> Ordering {
        let key = |row: &[String]| {
            let mut text = Vec::new();
            let mut numbers = Vec::new();
            for (column, cell) in row.iter().enumerate() {
                match ((self.numeric)(column), cell.parse::<f64>()) {
                    (true, Ok(number)) => numbers.push(number),
                    _ => text.push(cell.clone()),
                }
            }
            (text, numbers)
        };
        let ((a_text, a_numbers), (b_text, b_numbers)) = (key(a), key(b));
        a_text.cmp(&b_text).then_with(|| {
            a_numbers
                .iter()
                .zip(&b_numbers)
                .map(|(p, q)| p.partial_cmp(q).unwrap_or(Ordering::Equal))
                .find(|order| *order != Ordering::Equal)
                .unwrap_or(Ordering::Equal)
        })
    }

    /// The keys' sequence row for row, then each run of equal keys as a multiset — except a run
    /// a cut can split (the first under an offset, the last when the answer fills the fetch),
    /// which only its keys and its count hold.
    fn keyed(&self, keys: &[usize], skip: usize, fetch: Option<usize>) -> Result<(), String> {
        let key_of = |row: &[String], key: usize| row.get(key).cloned().unwrap_or_default();
        for (at, (want, got)) in self.want.iter().zip(self.got).enumerate() {
            for &key in keys {
                let (a, b) = (key_of(want, key), key_of(got, key));
                if !(self.cell)(key, &a, &b) {
                    return Err(format!(
                        "row {at}: the sort key in column {key} is {} `{a}`, {} `{b}`",
                        self.names[0], self.names[1]
                    ));
                }
            }
        }
        let n = self.want.len();
        let tied = |i: usize, j: usize| {
            keys.iter().all(|&key| {
                (self.cell)(
                    key,
                    &key_of(&self.want[i], key),
                    &key_of(&self.want[j], key),
                )
            })
        };
        let cut_at_end = fetch.is_some_and(|fetch| n == fetch);
        let mut start = 0;
        for end in 1..=n {
            if end < n && tied(end - 1, end) {
                continue;
            }
            let cut = (skip > 0 && start == 0) || (cut_at_end && end == n);
            if !cut {
                self.multiset(start, end)?;
            }
            start = end;
        }
        Ok(())
    }
}
