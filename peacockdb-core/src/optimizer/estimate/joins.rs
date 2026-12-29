//! The equi-join (`cardinality.py`, `Estimator.equi_join`): each side's key NDV, the domain both
//! sides spread over, the match shares; a join's rows by its type; and rule 3, the NDV of a set of
//! one table's keys (`rule_r.py`, `RuledStatistics`).

use std::sync::Arc;

use datafusion::common::JoinType;

use super::lookups::as_number;
use super::{Asks, Classes, Lookups};
use crate::optimizer::{Ask, Column, EquiJoin, Estimate, Estimator, Lineage, Resolution, whole};

/// The share of its rows less NULLs a column's NDV reaches to be a key: HyperLogLog's error.
const SLACK: f64 = 0.98;

/// What an equi-join reads: the lookups, the classes of its pass, and the recorder of rule 3's
/// asks, `None` while the passes run.
pub(crate) struct Reader<'p, 'a> {
    pub(crate) lookups: &'p Lookups<'a>,
    classes: &'p Classes,
    asks: Option<&'p Asks>,
}

/// A class of key columns: a base column's root, or a key of no base by its ordinal.
#[derive(Clone, PartialEq)]
enum Class {
    Base(Arc<Lineage>),
    Computed(usize),
}

impl Classes {
    /// The classes `edges` join.
    pub(crate) fn joined(edges: &[(Arc<Lineage>, Arc<Lineage>)]) -> Classes {
        let mut classes = Classes::default();
        for (a, b) in edges {
            let (a, b) = (classes.find(a), classes.find(b));
            classes.parent.insert(a, b);
        }
        classes
    }

    fn find(&self, column: &Arc<Lineage>) -> Arc<Lineage> {
        let mut at = Arc::clone(column);
        while let Some(parent) = self.parent.get(&at).filter(|p| **p != at) {
            at = Arc::clone(parent);
        }
        at
    }
}

impl<'p, 'a> Reader<'p, 'a> {
    pub(crate) fn new(
        lookups: &'p Lookups<'a>,
        classes: &'p Classes,
        asks: Option<&'p Asks>,
    ) -> Self {
        Reader {
            lookups,
            classes,
            asks,
        }
    }

    pub(crate) fn of(estimator: &'p Estimator<'a>) -> Self {
        Reader::new(
            &estimator.lookups,
            &estimator.classes,
            Some(&estimator.asks),
        )
    }

    pub(crate) fn equi_join(
        &self,
        build: &Estimate,
        probe: &Estimate,
        pairs: &[(usize, usize)],
        residual: f64,
    ) -> EquiJoin {
        let build_keys: Vec<usize> = pairs.iter().map(|&(b, _)| b).collect();
        let probe_keys: Vec<usize> = pairs.iter().map(|&(_, p)| p).collect();
        let build_ndv = self.key_ndv(build, &build_keys);
        let probe_ndv = self.key_ndv(probe, &probe_keys);
        let domain = self.domain(build, probe, pairs);
        // Each side's values spread over the larger key count or the shared domain, whichever is
        // wider; a value matches as often as the other's values fill that spread, and a match
        // survives the residual as often as it keeps a row.
        let spread = build_ndv.max(probe_ndv).max(domain).max(1.0);
        let rows = build.rows * probe.rows / spread * residual;
        let (build, probe) = matched_keys(build, probe, pairs);
        EquiJoin {
            rows,
            build_matched: probe_ndv / spread * residual,
            probe_matched: build_ndv / spread * residual,
            build,
            probe,
        }
    }

    pub(crate) fn key_ndv(&self, side: &Estimate, keys: &[usize]) -> f64 {
        self.keys_ndv(side, keys, false)
            .expect("a side's own NDV is always known")
    }

    /// The NDV of a side's keys: of the values it holds here, or (`of_tables`) of its base tables'
    /// whole columns, `None` there where a key has no base column.
    fn keys_ndv(&self, side: &Estimate, keys: &[usize], of_tables: bool) -> Option<f64> {
        let bases: Vec<Option<&Arc<Lineage>>> = keys
            .iter()
            .map(|&at| side.columns[at].lineage.as_ref())
            .collect();
        if of_tables && bases.iter().any(Option::is_none) {
            return None;
        }
        let mut per_class: Vec<(Class, f64)> = Vec::new();
        for (&at, base) in keys.iter().zip(&bases) {
            let ndv = match (of_tables, base) {
                (true, Some(base)) => self.lookups.whole(base).map_or(0, |w| w.ndv()) as f64,
                _ => side.columns[at].ndv,
            };
            let class = match base {
                None => Class::Computed(at),
                Some(base) => Class::Base(self.classes.find(base)),
            };
            raise(&mut per_class, class, ndv);
        }
        if let [(_, ndv)] = per_class.as_slice() {
            return Some(*ndv);
        }
        let cap = if of_tables {
            f64::INFINITY
        } else {
            side.rows.max(1.0)
        };
        let tables: Option<Vec<&Arc<Lineage>>> = bases.iter().copied().collect();
        // No key is no table's set: its NDV is the empty product, 1.
        let one_table = |b: &Vec<&Arc<Lineage>>| b.iter().all(|l| l.table == b[0].table);
        if let Some(bases) = tables.filter(|b| !b.is_empty() && one_table(b)) {
            let mut columns: Vec<&str> = bases.iter().map(|l| l.column.as_str()).collect();
            columns.sort_unstable();
            columns.dedup();
            if let Some(counted) = self.set_ndv(&bases[0].table, &columns) {
                return Some(counted.min(cap));
            }
        }
        Some(
            per_class
                .iter()
                .fold(1.0, |product, (_, ndv)| product * ndv)
                .min(cap),
        )
    }

    /// Rule 3's NDV of the set, recorded where the recorder is on.
    fn set_ndv(&self, table: &str, columns: &[&str]) -> Option<f64> {
        let found = resolution(self.lookups, table, columns);
        if let Some(asks) = self.asks {
            if let Some(asks) = asks.borrow_mut().as_mut() {
                let order = self
                    .lookups
                    .table(table)
                    .map(|(_, o)| o.as_slice())
                    .unwrap_or(&[]);
                let mut named: Vec<String> = columns.iter().map(|c| c.to_string()).collect();
                named.sort_by_key(|c| order.iter().position(|o| o == c));
                if !asks.iter().any(|a| a.table == table && a.columns == named) {
                    asks.push(Ask {
                        table: table.to_string(),
                        columns: named,
                        resolution: found,
                    });
                }
            }
        }
        match found {
            Resolution::Counted(ndv) => Some(ndv as f64),
            Resolution::Key(ndv) => Some(ndv),
            Resolution::Bounded | Resolution::Unknown => None,
        }
    }

    /// The key values the two sides can share, over which each spreads its own: per class the
    /// larger of the two base columns' NDVs thinned to where their ranges overlap; with several
    /// classes, a side's whole-table key set where it is a table key, else their product. 0 where
    /// a key has no base.
    fn domain(&self, build: &Estimate, probe: &Estimate, pairs: &[(usize, usize)]) -> f64 {
        let build_keys: Vec<usize> = pairs.iter().map(|&(b, _)| b).collect();
        let probe_keys: Vec<usize> = pairs.iter().map(|&(_, p)| p).collect();
        let (Some(build_whole), Some(probe_whole)) = (
            self.keys_ndv(build, &build_keys, true),
            self.keys_ndv(probe, &probe_keys, true),
        ) else {
            return 0.0;
        };
        let mut per_class: Vec<(Class, f64)> = Vec::new();
        for &(b, p) in pairs {
            let (Some(left), Some(right)) = (&build.columns[b].lineage, &probe.columns[p].lineage)
            else {
                unreachable!("every key has a base where both whole NDVs are known");
            };
            let class = Class::Base(self.classes.find(left));
            raise(&mut per_class, class, self.overlapping(left, right));
        }
        if let [(_, domain)] = per_class.as_slice() {
            return *domain;
        }
        if self.is_table_key(build, &build_keys, build_whole)
            || self.is_table_key(probe, &probe_keys, probe_whole)
        {
            return build_whole.max(probe_whole);
        }
        per_class
            .iter()
            .fold(1.0, |product, (_, ndv)| product * ndv)
    }

    /// The larger of two base columns' NDVs, each thinned to the share of its own range the
    /// other's covers.
    fn overlapping(&self, left: &Lineage, right: &Lineage) -> f64 {
        let mut found = f64::NEG_INFINITY;
        for (mine, theirs) in [(left, right), (right, left)] {
            let (Some(own), Some(other)) = (self.lookups.whole(mine), self.lookups.whole(theirs))
            else {
                continue;
            };
            let span = [own.least(), own.greatest(), other.least(), other.greatest()]
                .map(|b| b.and_then(as_number));
            let mut share = 1.0;
            if let [Some(low), Some(high), Some(other_low), Some(other_high)] = span {
                if high > low {
                    share = (high.min(other_high) - low.max(other_low)).max(0.0) / (high - low);
                }
            }
            found = found.max(own.ndv() as f64 * share);
        }
        found
    }

    /// Whether the keys are one table's and tell its rows apart, every row with no NULL among
    /// them.
    fn is_table_key(&self, side: &Estimate, keys: &[usize], ndv: f64) -> bool {
        let bases: Vec<&Arc<Lineage>> = keys
            .iter()
            .filter_map(|&at| side.columns[at].lineage.as_ref())
            .collect();
        // A set joined by no key edge has no key, and no key is no table's key.
        let Some(first) = bases.first() else {
            return false;
        };
        if bases.iter().any(|l| l.table != first.table) {
            return false;
        }
        let table = &first.table;
        let nulls: u64 = (bases.iter())
            .map(|l| self.lookups.whole(l).and_then(|w| w.nulls()).unwrap_or(0))
            .sum();
        let rows = self.lookups.table(table).map_or(0, |(rows, _)| *rows);
        ndv >= rows as f64 - nulls as f64
    }
}

fn raise(per_class: &mut Vec<(Class, f64)>, class: Class, ndv: f64) {
    match per_class.iter_mut().find(|(c, _)| *c == class) {
        Some((_, found)) => *found = found.max(ndv),
        None => per_class.push((class, 0.0f64.max(ndv))),
    }
}

/// Both sides with each key's NDV cut to the smaller side's: only matched values go on.
fn matched_keys(
    build: &Estimate,
    probe: &Estimate,
    pairs: &[(usize, usize)],
) -> (Estimate, Estimate) {
    let (mut build_columns, mut probe_columns) = (build.columns.clone(), probe.columns.clone());
    for &(b, p) in pairs {
        let ndv = build_columns[b].ndv.min(probe_columns[p].ndv);
        build_columns[b].ndv = ndv;
        probe_columns[p].ndv = ndv;
    }
    let side = |rows: f64, columns: Vec<Column>| Estimate {
        rows,
        columns,
        marks: Vec::new(),
    };
    (
        side(build.rows, build_columns),
        side(probe.rows, probe_columns),
    )
}

/// A join's rows by its type, and its own output's columns: a semi or anti join keeps its side's
/// matched or unmatched share, an outer join adds its preserved side's unmatched rows, which carry
/// NULL in the other side's columns.
pub(crate) fn typed(
    join_type: JoinType,
    build: &Estimate,
    probe: &Estimate,
    inner: f64,
    build_matched: f64,
    probe_matched: f64,
) -> (f64, Vec<Column>) {
    let kept = match join_type {
        JoinType::LeftSemi => Some(build.rows * build_matched),
        JoinType::LeftAnti => Some(build.rows * (1.0 - build_matched)),
        JoinType::LeftMark => Some(build.rows),
        JoinType::RightSemi => Some(probe.rows * probe_matched),
        JoinType::RightAnti => Some(probe.rows * (1.0 - probe_matched)),
        JoinType::Inner | JoinType::Left | JoinType::Right | JoinType::Full => None,
    };
    let keeps_build = matches!(join_type, JoinType::Left | JoinType::Full);
    let keeps_probe = matches!(join_type, JoinType::Right | JoinType::Full);
    let rows = kept.unwrap_or_else(|| {
        let mut rows = inner;
        if keeps_build {
            rows += build.rows * (1.0 - build_matched);
        }
        if keeps_probe {
            rows += probe.rows * (1.0 - probe_matched);
        }
        rows
    });
    let mut build_columns = build.columns.clone();
    let mut probe_columns = probe.columns.clone();
    if keeps_build {
        padded(&mut probe_columns, build.rows * (1.0 - build_matched), rows);
    }
    if keeps_probe {
        padded(&mut build_columns, probe.rows * (1.0 - probe_matched), rows);
    }
    let columns = match join_type {
        JoinType::LeftSemi | JoinType::LeftAnti => build_columns,
        JoinType::LeftMark => {
            build_columns.push(super::lookups::new_column(2.0));
            build_columns
        }
        JoinType::RightSemi | JoinType::RightAnti => probe_columns,
        JoinType::Inner | JoinType::Left | JoinType::Right | JoinType::Full => {
            build_columns.extend(probe_columns);
            build_columns
        }
    };
    (rows, columns)
}

/// A side's columns as an outer join emits them: `unmatched` of `rows` rows are NULL.
fn padded(columns: &mut [Column], unmatched: f64, rows: f64) {
    if rows <= 0.0 {
        return;
    }
    for column in columns {
        column.null_share = ((column.null_share * (rows - unmatched) + unmatched) / rows).min(1.0);
    }
}

/// Rule 3 on a set of one table's columns: counted in the sidecar; else a key of the table's rows
/// less the most NULLs, if a column's NDV, or a counted proper subset's, reaches [`SLACK`] of the
/// rows less its NULLs; else bounded, if the product of the NDVs is within that; else unknown.
pub(crate) fn resolution(lookups: &Lookups, table: &str, columns: &[&str]) -> Resolution {
    let mut columns: Vec<&str> = columns.to_vec();
    columns.sort_unstable();
    columns.dedup();
    if let Some(counted) = lookups.set_ndv(table, &columns) {
        return Resolution::Counted(counted);
    }
    let Some((rows, _)) = lookups.table(table) else {
        return Resolution::Unknown;
    };
    let rows = whole(*rows as f64);
    let found: Option<Vec<(u64, u64)>> = (columns.iter())
        .map(|c| {
            lookups
                .whole_of(table, c)
                .map(|w| (w.ndv(), w.nulls().unwrap_or(0)))
        })
        .collect();
    let Some(found) = found else {
        return Resolution::Unknown;
    };
    let mut keyed = found
        .iter()
        .any(|&(ndv, nulls)| ndv as f64 >= SLACK * (rows - nulls as f64));
    for size in 2..columns.len() {
        for subset in combinations(columns.len(), size) {
            let names: Vec<&str> = subset.iter().map(|&i| columns[i]).collect();
            let most = subset.iter().map(|&i| found[i].1).max().unwrap_or(0);
            keyed |= lookups
                .set_ndv(table, &names)
                .is_some_and(|ndv| ndv as f64 >= SLACK * (rows - most as f64));
        }
    }
    let cap = rows - found.iter().map(|&(_, nulls)| nulls).max().unwrap_or(0) as f64;
    if keyed {
        return Resolution::Key(cap);
    }
    match found
        .iter()
        .fold(1.0, |product, &(ndv, _)| product * ndv as f64)
        <= cap
    {
        true => Resolution::Bounded,
        false => Resolution::Unknown,
    }
}

/// Every `size`-subset of `0..n`, as ascending indices.
fn combinations(n: usize, size: usize) -> Vec<Vec<usize>> {
    let mut found = Vec::new();
    let mut current: Vec<usize> = (0..size).collect();
    loop {
        found.push(current.clone());
        let Some(at) = (0..size).rev().find(|&i| current[i] < n - size + i) else {
            return found;
        };
        current[at] += 1;
        for i in at + 1..size {
            current[i] = current[i - 1] + 1;
        }
    }
}
