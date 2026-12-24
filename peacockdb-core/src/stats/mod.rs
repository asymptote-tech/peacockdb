//! Table statistics: `peacockdb analyze` counts a dataset into its sidecar and samples its string
//! columns, the catalog reads a sidecar back against the data's footers, the footer cache serves
//! rows, NULLs and bounds per row group, and the samples answer a `LIKE`'s share.
//!
//! The planner takes the catalog, the cache and the samples through `planner::PlanStatistics`; no
//! rule reads them yet, so their callers are the corpus's opt cells and `optimizer::Estimator`'s
//! tests, and each says so with a `cfg_attr`. The filter in flight reads the cache when it is
//! made. The formats, the estimate and its bounds are `llm-wiki/architecture.md`, *Table
//! statistics*.

mod analyze;
mod catalog;
mod composites;
mod convert;
mod count;
mod encode;
mod fingerprint;
mod footer;
mod hll;
mod samples;
mod sidecar;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};

use datafusion::arrow::datatypes::DataType;
use datafusion::scalar::ScalarValue;

/// How a sidecar, or one of its entries, was counted: a set of every value, or HyperLogLog
/// above 65,536 values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Exact,
    Estimated,
}

/// Counts every table of the dataset directory `dir` and writes its sidecar, by default
/// `<dir>/../stats/<dir name>.json`, or `.hll.json` when estimated. `composites` names the sets to
/// count, by default `<dir>/../stats/<bench>.composites` where it exists; `asked` names a decision
/// log whose `asked` sets are inserted into `composites` first, which it then needs. Returns the
/// line the CLI prints.
pub fn analyze(
    dir: &Path,
    method: Method,
    out: Option<&Path>,
    composites: Option<&Path>,
    asked: Option<&Path>,
) -> Result<String, String> {
    analyze::analyze(dir, method, out, composites, asked)
}

/// A dataset's string columns sampled, as `analyze` writes them beside the sidecar: per column
/// its NULL share and 1,024 values at fixed positions.
#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
pub(crate) struct Samples {
    columns: HashMap<(String, String), samples::ColumnSample>,
}

#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
impl Samples {
    /// The samples at `path`; a missing or unreadable file, or a line the format has not, is an
    /// error.
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        samples::open(path)
    }

    /// [`Self::open`] over `<data>/../stats/<data name>.samples`.
    pub(crate) fn open_beside(data: &Path) -> Result<Self, String> {
        samples::open_beside(data)
    }

    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        samples::parse(text)
    }

    /// The share of `table.column`'s rows `LIKE pattern` keeps, `NOT LIKE` where `negated`: of the
    /// sampled non-NULL values, those it matches, at least 1/2,048, times one less the column's
    /// NULL share over the whole table. `None` where the column has no sample.
    pub(crate) fn share(
        &self,
        table: &str,
        column: &str,
        pattern: &str,
        negated: bool,
    ) -> Option<f64> {
        samples::share(self, table, column, pattern, negated)
    }
}

/// A sidecar opened against its data: each table's entries, the dropped ones gone, and what was
/// refused. `Sync`, so one catalog serves every thread of a test binary.
#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
pub(crate) struct StatisticsCatalog {
    method: Method,
    tables: HashMap<String, sidecar::TableEntry>,
    listed: Vec<Listed>,
}

/// A table, or an entry of one, that answers none, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) table: String,
    /// The column, or a set's columns joined by `,`; `None` for the whole table.
    pub(crate) entry: Option<String>,
    pub(crate) reason: String,
}

/// One column's counts: its NDV, and a string or binary column's mean length in bytes.
#[cfg_attr(not(test), allow(dead_code))] // callers: the tests, until a rule
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ColumnStatistics {
    pub(crate) ndv: u64,
    pub(crate) avg_bytes: Option<f64>,
}

#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
impl StatisticsCatalog {
    /// The sidecar at `sidecar` over the parquet files of `data`. A missing or unreadable sidecar,
    /// or another format, is an error; a stale or missing table, and an entry the footers
    /// contradict, is listed and answers none.
    pub(crate) fn open(sidecar: &Path, data: &Path) -> Result<Self, String> {
        catalog::open(sidecar, data)
    }

    /// [`Self::open`] over `<data>/../stats/<data name>.json`, else its `.hll.json`.
    pub(crate) fn open_beside(data: &Path) -> Result<Self, String> {
        catalog::open_beside(data)
    }

    pub(crate) fn method(&self) -> Method {
        self.method
    }

    pub(crate) fn column(&self, table: &str, column: &str) -> Option<ColumnStatistics> {
        catalog::column(self, table, column)
    }

    /// The NDV of a set of one table's columns, given in any order.
    pub(crate) fn set_ndv(&self, table: &str, columns: &[&str]) -> Option<u64> {
        catalog::set_ndv(self, table, columns)
    }

    pub(crate) fn listed(&self) -> &[Listed] {
        &self.listed
    }
}

/// One flat column over one row group, off the footer: its rows, its NULL count where the footer
/// records one, and its bounds as Arrow scalars of the file's type where it records both. A bound
/// the footer does not mark exact is not recorded. parquet reads an absent flag on a byte-array
/// chunk as inexact.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GroupRange {
    pub(crate) rows: u64,
    /// Whether the chunk records statistics at all: one that does not could hold any value, even
    /// in a group of no rows.
    pub(crate) statistics: bool,
    pub(crate) nulls: Option<u64>,
    pub(crate) min: Option<ScalarValue>,
    pub(crate) max: Option<ScalarValue>,
}

/// A footer's bound in the units of a key's summary. An integer is itself, a date its days or
/// milliseconds, a timestamp its count in its unit, a decimal its unscaled value. `None`
/// where `value` is NULL, or not of `declared`, the type the plan declares for the column. A
/// decimal of `declared`'s scale is read at `declared`'s precision first.
pub(crate) fn scalar_as_i128(value: &ScalarValue, declared: &DataType) -> Option<i128> {
    convert::scalar_as_i128(value, declared)
}

/// Footers decoded once per file and kept for as long as the cache lives, keyed by path.
#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
pub(crate) struct FooterCache {
    footers: Mutex<HashMap<PathBuf, Arc<footer::Decoded>>>,
    decodes: AtomicU64,
    hits: AtomicU64,
}

#[cfg_attr(not(test), allow(dead_code))] // callers: the opt cells and the tests, until a rule
impl FooterCache {
    pub(crate) fn new() -> Self {
        footer::empty_cache()
    }

    /// Per row group, `column`'s range in the parquet file at `path`: a flat column, matched by
    /// path. An unreadable footer, or no such column, is an error.
    pub(crate) fn ranges(&self, path: &Path, column: &str) -> Result<Vec<GroupRange>, String> {
        footer::cached_ranges(self, path, column)
    }

    /// The rows of each row group of the parquet file at `path`, in file order.
    pub(crate) fn group_rows(&self, path: &Path) -> Result<Vec<u64>, String> {
        footer::cached_group_rows(self, path)
    }

    /// The flat columns of the parquet file at `path`, by path, in schema order.
    pub(crate) fn flat_columns(&self, path: &Path) -> Result<Vec<String>, String> {
        footer::cached_flat_columns(self, path)
    }

    /// How many footers were decoded, and how many reads found one decoded already.
    pub(crate) fn counts(&self) -> (u64, u64) {
        footer::counts(self)
    }
}
