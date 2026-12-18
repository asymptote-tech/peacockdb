//! One pass per table: row group by row group, every flat column read in the same batch, each
//! column's and each set's values counted, then the estimate held between its bounds. Memory is a
//! batch and the counters.

use std::collections::HashSet;
use std::fs::File;
use std::path::Path;

use datafusion::arrow::datatypes::DataType;
use datafusion::parquet::arrow::parquet_to_arrow_schema;
use datafusion::parquet::column::reader::{ColumnReader, ColumnReaderImpl};
use datafusion::parquet::data_type::DataType as ParquetType;
use datafusion::parquet::file::reader::{FileReader, SerializedFileReader};

use super::Method;
use super::encode::{Physical, Units, units};
use super::fingerprint::{self, flat_leaves};
use super::footer;
use super::hll::Registers;
use super::sidecar::{ColumnEntry, Fingerprint, SetEntry, TableEntry};

/// The values an estimated count holds exactly before it turns into a HyperLogLog.
const EXACT_UP_TO: usize = 65_536;

const BATCH_ROWS: usize = 8_192;

/// The distinct encodings seen: a set, or HyperLogLog's registers once an estimated count
/// passes [`EXACT_UP_TO`] values.
pub(crate) struct Distinct {
    method: Method,
    values: HashSet<Box<[u8]>>,
    sketch: Option<Box<Registers>>,
}

impl Distinct {
    pub(crate) fn new(method: Method) -> Self {
        Self {
            method,
            values: HashSet::new(),
            sketch: None,
        }
    }

    pub(crate) fn insert(&mut self, encoded: &[u8]) {
        if let Some(sketch) = self.sketch.as_mut() {
            sketch.add(encoded);
            return;
        }
        if self.values.contains(encoded) {
            return;
        }
        self.values.insert(encoded.into());
        if self.method == Method::Estimated && self.values.len() > EXACT_UP_TO {
            let mut sketch = Box::new(Registers::new());
            for value in std::mem::take(&mut self.values) {
                sketch.add(&value);
            }
            self.sketch = Some(sketch);
        }
    }

    /// The count, and whether it is exact.
    pub(crate) fn count(&self) -> (u64, Method) {
        match &self.sketch {
            Some(sketch) => (sketch.count(), Method::Estimated),
            None => (self.values.len() as u64, Method::Exact),
        }
    }
}

/// An estimate held at least at `lower` and at most at `upper`; `upper` wins a contradiction.
pub(crate) fn held(estimate: u64, lower: u64, upper: u64) -> u64 {
    estimate.max(lower).min(upper)
}

/// One flat column counted: its non-NULL rows, the count before the bounds and its entry.
#[cfg_attr(not(test), allow(dead_code))] // rows, raw and extent: the tests of the bounds
pub(crate) struct CountedColumn {
    pub(crate) name: String,
    pub(crate) rows: u64,
    pub(crate) raw: u64,
    pub(crate) entry: ColumnEntry,
    /// The least and greatest value, for an integer, date, timestamp or decimal column.
    pub(crate) extent: Option<(i128, i128)>,
}

/// One set counted: the rows where none of its columns is NULL, the count before the bound and
/// its entry.
#[cfg_attr(not(test), allow(dead_code))] // rows and raw: the tests of the bound
pub(crate) struct CountedSet {
    pub(crate) rows: u64,
    pub(crate) raw: u64,
    pub(crate) entry: SetEntry,
}

pub(crate) struct TableCount {
    pub(crate) fingerprint: Fingerprint,
    pub(crate) columns: Vec<CountedColumn>,
    pub(crate) sets: Vec<CountedSet>,
}

impl TableCount {
    pub(crate) fn entry(&self) -> TableEntry {
        TableEntry {
            fingerprint: self.fingerprint.clone(),
            columns: self
                .columns
                .iter()
                .map(|c| (c.name.clone(), c.entry))
                .collect(),
            sets: self.sets.iter().map(|s| s.entry.clone()).collect(),
        }
    }
}

/// A flat column while its table is read.
struct Column {
    name: String,
    max_level: i16,
    units: Units,
    is_string: bool,
    distinct: Distinct,
    rows: u64,
    bytes: u64,
    extent: Option<(i128, i128)>,
    /// The greatest distinct count a chunk's footer records.
    chunk_distinct: u64,
}

impl Column {
    fn observe(&mut self, value: &impl Physical) {
        self.rows += 1;
        self.bytes += value.byte_len() as u64;
        if let Some(v) = value.as_i128(self.units) {
            self.extent = Some(match self.extent {
                Some((least, greatest)) => (least.min(v), greatest.max(v)),
                None => (v, v),
            });
        }
    }

    fn counted(self) -> CountedColumn {
        let (raw, method) = self.distinct.count();
        let ndv = match method {
            Method::Exact => raw,
            Method::Estimated => held(raw, self.chunk_distinct, self.rows.min(self.span())),
        };
        let avg_bytes = self.is_string.then(|| match self.rows {
            0 => 0.0,
            rows => self.bytes as f64 / rows as f64,
        });
        CountedColumn {
            name: self.name,
            rows: self.rows,
            raw,
            entry: ColumnEntry {
                ndv,
                method,
                avg_bytes,
            },
            extent: self.extent,
        }
    }

    /// The greatest value less the least plus one, `u64::MAX` past it or with no extent.
    fn span(&self) -> u64 {
        match self.extent {
            Some((least, greatest)) => {
                let span = (greatest.wrapping_sub(least) as u128).saturating_add(1);
                u64::try_from(span).unwrap_or(u64::MAX)
            }
            None => u64::MAX,
        }
    }
}

struct Set {
    columns: Vec<String>,
    at: Vec<usize>,
    distinct: Distinct,
    rows: u64,
}

/// One column's rows of a batch: the encodings one after another, where each row ends, and
/// whether it holds a value.
#[derive(Default)]
struct Batch {
    bytes: Vec<u8>,
    ends: Vec<usize>,
    present: Vec<bool>,
}

impl Batch {
    fn value(&self, row: usize) -> &[u8] {
        let start = if row == 0 { 0 } else { self.ends[row - 1] };
        &self.bytes[start..self.ends[row]]
    }
}

/// Counts the parquet file at `path`: every flat column, and each of `sets`, named by column.
pub(crate) fn count_table(
    path: &Path,
    sets: &[Vec<String>],
    method: Method,
) -> Result<TableCount, String> {
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let reader = File::open(path)
        .map_err(|e| at(&e))
        .and_then(|file| SerializedFileReader::new(file).map_err(|e| at(&e)))?;
    let metadata = reader.metadata();
    let file = metadata.file_metadata();
    // The prototype's reader takes the deprecated bounds where no column order is recorded, and
    // the fingerprint would then differ between the two languages.
    if file.column_orders().is_none() {
        return Err(at(&"its footer records no column orders"));
    }
    let footer = footer::decode(path)?;
    let descriptors = file.schema_descr();
    let arrow =
        parquet_to_arrow_schema(descriptors, file.key_value_metadata()).map_err(|e| at(&e))?;
    let leaves = flat_leaves(descriptors);
    let mut columns: Vec<Column> = leaves
        .iter()
        .map(|&leaf| {
            let descriptor = descriptors.column(leaf);
            let name = descriptor.path().string();
            let data_type = arrow
                .field_with_name(&name)
                .map_err(|e| at(&e))?
                .data_type();
            Ok(Column {
                units: units(data_type),
                is_string: is_string(data_type),
                max_level: descriptor.max_def_level(),
                distinct: Distinct::new(method),
                rows: 0,
                bytes: 0,
                extent: None,
                chunk_distinct: footer::chunk_distinct(&footer, leaf),
                name,
            })
        })
        .collect::<Result<_, String>>()?;
    let mut sets: Vec<Set> = sets
        .iter()
        .map(|names| {
            let at = names
                .iter()
                .map(|name| {
                    columns.iter().position(|c| &c.name == name).ok_or_else(|| {
                        at(&format!(
                            "the set ({}) names no flat column {name}",
                            names.join(", ")
                        ))
                    })
                })
                .collect::<Result<_, String>>()?;
            Ok(Set {
                columns: names.clone(),
                at,
                distinct: Distinct::new(method),
                rows: 0,
            })
        })
        .collect::<Result<_, String>>()?;

    let mut batches: Vec<Batch> = columns.iter().map(|_| Batch::default()).collect();
    let mut tuple = Vec::new();
    for group in 0..metadata.num_row_groups() {
        let group_reader = reader.get_row_group(group).map_err(|e| at(&e))?;
        let mut readers = leaves
            .iter()
            .map(|&leaf| group_reader.get_column_reader(leaf).map_err(|e| at(&e)))
            .collect::<Result<Vec<_>, String>>()?;
        let mut left = metadata.row_group(group).num_rows() as usize;
        while left > 0 {
            let rows = left.min(BATCH_ROWS);
            for ((reader, column), batch) in readers.iter_mut().zip(&mut columns).zip(&mut batches)
            {
                read(reader, rows, column, batch).map_err(|e| at(&e))?;
                for row in (0..rows).filter(|&row| batch.present[row]) {
                    column.distinct.insert(batch.value(row));
                }
            }
            for set in &mut sets {
                for row in (0..rows).filter(|&row| set.at.iter().all(|&c| batches[c].present[row]))
                {
                    tuple.clear();
                    for &c in &set.at {
                        tuple.extend_from_slice(batches[c].value(row));
                    }
                    set.distinct.insert(&tuple);
                    set.rows += 1;
                }
            }
            left -= rows;
        }
    }

    Ok(TableCount {
        fingerprint: fingerprint::of(&footer.metadata, &footer.nulls),
        columns: columns.into_iter().map(Column::counted).collect(),
        sets: sets
            .into_iter()
            .map(|set| {
                let (raw, method) = set.distinct.count();
                let ndv = match method {
                    Method::Exact => raw,
                    Method::Estimated => raw.min(set.rows),
                };
                let entry = SetEntry {
                    columns: set.columns,
                    ndv,
                    method,
                };
                CountedSet {
                    rows: set.rows,
                    raw,
                    entry,
                }
            })
            .collect(),
    })
}

fn is_string(data_type: &DataType) -> bool {
    if let DataType::Dictionary(_, values) = data_type {
        return is_string(values);
    }
    matches!(
        data_type,
        DataType::Utf8
            | DataType::LargeUtf8
            | DataType::Utf8View
            | DataType::Binary
            | DataType::LargeBinary
            | DataType::BinaryView
            | DataType::FixedSizeBinary(_)
    )
}

fn read(
    reader: &mut ColumnReader,
    rows: usize,
    column: &mut Column,
    batch: &mut Batch,
) -> Result<(), String> {
    match reader {
        ColumnReader::BoolColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::Int32ColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::Int64ColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::Int96ColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::FloatColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::DoubleColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::ByteArrayColumnReader(r) => read_typed(r, rows, column, batch),
        ColumnReader::FixedLenByteArrayColumnReader(r) => read_typed(r, rows, column, batch),
    }
}

fn read_typed<T: ParquetType>(
    reader: &mut ColumnReaderImpl<T>,
    rows: usize,
    column: &mut Column,
    batch: &mut Batch,
) -> Result<(), String>
where
    T::T: Physical,
{
    let optional = column.max_level > 0;
    let (mut levels, mut values) = (Vec::with_capacity(rows), Vec::with_capacity(rows));
    let (read, _, _) = reader
        .read_records(rows, optional.then_some(&mut levels), None, &mut values)
        .map_err(|e| format!("{}: {e}", column.name))?;
    if read != rows {
        return Err(format!("{}: {read} of {rows} rows read", column.name));
    }
    batch.bytes.clear();
    batch.ends.clear();
    batch.present.clear();
    let mut values = values.iter();
    for row in 0..rows {
        let present = !optional || levels[row] == column.max_level;
        if present {
            let value = values
                .next()
                .ok_or_else(|| format!("{}: fewer values than levels", column.name))?;
            value.encode(&mut batch.bytes);
            column.observe(value);
        }
        batch.ends.push(batch.bytes.len());
        batch.present.push(present);
    }
    Ok(())
}
