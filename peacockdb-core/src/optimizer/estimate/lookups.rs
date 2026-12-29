//! The scans' figures, read before either pass: each scan's rows and columns over the row groups
//! it reads, and every base column's whole-table figures.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

use datafusion::common::ScalarValue;

use super::{Lookups, Whole};
use crate::optimizer::{Bound, Column, Estimate, Figures, Lineage};
use crate::plan::{GpuLoadParquet, GpuNode, NodeRef, PlanError, try_as_node_ref};
use crate::planner::PlanStatistics;
use crate::stats::{GroupRange, Samples};

/// Days from 0001-01-01, day 1, to 1970-01-01: a date's place on the prototype's number line.
const EPOCH_ORDINAL: i64 = 719_163;

impl<'a> Lookups<'a> {
    pub(crate) fn gather(
        tree: &dyn GpuNode,
        statistics: PlanStatistics<'a>,
    ) -> Result<Self, PlanError> {
        let mut lookups = Lookups {
            statistics,
            scans: HashMap::new(),
            whole: HashMap::new(),
            tables: HashMap::new(),
        };
        let mut at = 0;
        lookups.walk(tree, &mut at)?;
        Ok(lookups)
    }

    fn walk(&mut self, node: &dyn GpuNode, at: &mut usize) -> Result<(), PlanError> {
        let here = *at;
        *at += 1;
        if let Some(NodeRef::LoadParquet(load)) = try_as_node_ref(node) {
            let names: Vec<String> = match node.kind().schema() {
                Some(schema) => schema
                    .fields
                    .fields()
                    .iter()
                    .map(|f| f.name().clone())
                    .collect(),
                None => Vec::new(),
            };
            let estimate = self.scan(load, &names)?;
            self.scans.insert(here, estimate);
        }
        for child in node.children() {
            self.walk(child, at)?;
        }
        Ok(())
    }

    /// A scan's rows over its row groups, and per column its base and figures; a column the
    /// catalog has no NDV for, or no flat column of the file, is lacking.
    fn scan(&mut self, load: &GpuLoadParquet, names: &[String]) -> Result<Estimate, PlanError> {
        let footers = self.statistics.footers;
        let path = Path::new(&load.file);
        let unreadable = |e: String| PlanError::Invalid(format!("{}: {e}", load.table));
        let group_rows = footers.group_rows(path).map_err(unreadable)?;
        let flat = footers.flat_columns(path).map_err(unreadable)?;
        let groups: BTreeSet<usize> = (load.partition_groups.iter().flatten().flatten())
            .map(|&g| g as usize)
            .collect();
        let rows = groups.iter().map(|&g| group_rows[g]).sum::<u64>() as f64;
        let every: Vec<usize> = (0..group_rows.len()).collect();
        let total = group_rows.iter().sum();
        let table_entry = (total, flat.clone());
        self.tables.entry(load.table.clone()).or_insert(table_entry);
        if load.projection.is_empty() {
            return Ok(Estimate {
                rows,
                columns: vec![new_column(rows.min(1.0))],
                marks: Vec::new(),
            });
        }
        let mut columns = Vec::with_capacity(names.len());
        for name in names {
            let lineage = Arc::new(Lineage {
                file: load.file.clone(),
                table: load.table.clone(),
                column: name.clone(),
            });
            let counted = self.statistics.catalog.column(&load.table, name);
            let Some(counted) = counted.filter(|_| flat.contains(name)) else {
                columns.push(Column {
                    lacking: Some(lineage),
                    ..new_column(rows)
                });
                continue;
            };
            let ranges = footers.ranges(path, name).map_err(unreadable)?;
            let (nulls, least, greatest) = over(&ranges, groups.iter().copied());
            let key = (load.table.clone(), name.clone());
            self.whole.entry(key).or_insert_with(|| {
                let (nulls, least, greatest) = over(&ranges, every.iter().copied());
                Whole {
                    ndv: counted.ndv,
                    nulls,
                    least,
                    greatest,
                }
            });
            let null_share = match nulls {
                Some(nulls) if rows != 0.0 => nulls as f64 / rows,
                _ => 0.0,
            };
            columns.push(Column {
                lineage: Some(lineage),
                ndv: (counted.ndv as f64).min(rows),
                null_share,
                figures: Some(Arc::new(Figures {
                    nulls,
                    least,
                    greatest,
                    mean_length: counted.avg_bytes,
                })),
                lacking: None,
            });
        }
        Ok(Estimate {
            rows,
            columns,
            marks: Vec::new(),
        })
    }

    pub(crate) fn scan_at(&self, at: usize) -> &Estimate {
        &self.scans[&at]
    }

    pub(crate) fn whole(&self, lineage: &Lineage) -> Option<&Whole> {
        self.whole
            .get(&(lineage.table.clone(), lineage.column.clone()))
    }

    pub(crate) fn whole_of(&self, table: &str, column: &str) -> Option<&Whole> {
        self.whole.get(&(table.to_string(), column.to_string()))
    }

    /// A table's rows over every row group, and its flat columns in schema order.
    pub(crate) fn table(&self, table: &str) -> Option<&(u64, Vec<String>)> {
        self.tables.get(table)
    }

    pub(crate) fn set_ndv(&self, table: &str, columns: &[&str]) -> Option<u64> {
        self.statistics.catalog.set_ndv(table, columns)
    }

    pub(crate) fn samples(&self) -> Option<&'a Samples> {
        self.statistics.samples
    }
}

impl Whole {
    pub(crate) fn ndv(&self) -> u64 {
        self.ndv
    }

    pub(crate) fn nulls(&self) -> Option<u64> {
        self.nulls
    }

    pub(crate) fn least(&self) -> Option<&Bound> {
        self.least.as_ref()
    }

    pub(crate) fn greatest(&self) -> Option<&Bound> {
        self.greatest.as_ref()
    }
}

/// A column of no base: `ndv` values, no NULL, nothing carried.
pub(crate) fn new_column(ndv: f64) -> Column {
    Column {
        lineage: None,
        ndv,
        null_share: 0.0,
        figures: None,
        lacking: None,
    }
}

/// The NULLs, least and greatest of one column over `groups`: NULLs summed only where every group
/// records a count; no bounds where a group records no statistics, even one of no rows, or holds a
/// non-NULL row and no bounds, an all-NULL group bounding nothing (`stats.py`).
fn over(
    ranges: &[GroupRange],
    groups: impl Iterator<Item = usize> + Clone,
) -> (Option<u64>, Option<Bound>, Option<Bound>) {
    let nulls = groups.clone().map(|g| ranges[g].nulls).sum::<Option<u64>>();
    let unbounded = groups.clone().any(|g| {
        let range = &ranges[g];
        let non_null = range.rows.saturating_sub(range.nulls.unwrap_or(0));
        !range.statistics || range.min.is_none() && non_null > 0
    });
    if unbounded {
        return (nulls, None, None);
    }
    let (mut least, mut greatest): (Option<Bound>, Option<Bound>) = (None, None);
    for g in groups {
        let (Some(min), Some(max)) = (&ranges[g].min, &ranges[g].max) else {
            continue;
        };
        let (min, max) = (bound_of(min), bound_of(max));
        if least.as_ref().is_none_or(|l| is_below(&min, l)) {
            least = Some(min);
        }
        if greatest.as_ref().is_none_or(|g| is_below(g, &max)) {
            greatest = Some(max);
        }
    }
    (nulls, least, greatest)
}

fn is_below(a: &Bound, b: &Bound) -> bool {
    match (a, b) {
        (Bound::Number(a), Bound::Number(b)) => a < b,
        (Bound::Text(a), Bound::Text(b)) => a < b,
        _ => false,
    }
}

/// A value on the prototype's number line: a date or timestamp as its proleptic day ordinal, a
/// decimal as its exact text parsed to the nearest `f64`, a boolean 0 or 1; a string as itself.
pub(crate) fn bound_of(value: &ScalarValue) -> Bound {
    let day = |v: i64, per_day: i64| Bound::Number((v.div_euclid(per_day) + EPOCH_ORDINAL) as f64);
    let decimal = |digits: String, scale: i8| {
        let text = format!("{digits}e{}", -i32::from(scale));
        text.parse().map_or(Bound::Unordered, Bound::Number)
    };
    match value {
        ScalarValue::Boolean(Some(v)) => Bound::Number(f64::from(u8::from(*v))),
        ScalarValue::Int8(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::Int16(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::Int32(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::Int64(Some(v)) => Bound::Number(*v as f64),
        ScalarValue::UInt8(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::UInt16(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::UInt32(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::UInt64(Some(v)) => Bound::Number(*v as f64),
        ScalarValue::Float16(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::Float32(Some(v)) => Bound::Number(f64::from(*v)),
        ScalarValue::Float64(Some(v)) => Bound::Number(*v),
        ScalarValue::Decimal128(Some(v), _, scale) => decimal(v.to_string(), *scale),
        ScalarValue::Decimal256(Some(v), _, scale) => decimal(v.to_string(), *scale),
        ScalarValue::Date32(Some(v)) => day(i64::from(*v), 1),
        ScalarValue::Date64(Some(v)) => day(*v, 86_400_000),
        ScalarValue::TimestampSecond(Some(v), _) => day(*v, 86_400),
        ScalarValue::TimestampMillisecond(Some(v), _) => day(*v, 86_400_000),
        ScalarValue::TimestampMicrosecond(Some(v), _) => day(*v, 86_400_000_000),
        ScalarValue::TimestampNanosecond(Some(v), _) => day(*v, 86_400_000_000_000),
        ScalarValue::Utf8(Some(v)) | ScalarValue::LargeUtf8(Some(v)) => Bound::Text(v.clone()),
        ScalarValue::Utf8View(Some(v)) => Bound::Text(v.clone()),
        ScalarValue::Dictionary(_, inner) => bound_of(inner),
        _ => Bound::Unordered,
    }
}

/// `bound` on the number line, `None` for a string or a value with no order.
pub(crate) fn as_number(bound: &Bound) -> Option<f64> {
    match bound {
        Bound::Number(v) => Some(*v),
        Bound::Text(_) | Bound::Unordered => None,
    }
}
