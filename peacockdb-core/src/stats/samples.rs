//! The samples of a dataset's string columns: written by `analyze` beside the sidecar, read back
//! for the estimate of a `LIKE`. The format is `architecture.md`, *Table statistics*.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::File;
use std::path::Path;

use datafusion::arrow::array::{Array, AsArray};
use datafusion::arrow::datatypes::DataType;
use datafusion::parquet::arrow::ProjectionMask;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;

use super::Samples;
use super::analyze::{dataset_name, parquet_files, stats_dir};

/// Values sampled per column; a table of fewer rows gives every row.
const SIZE: u64 = 1024;

/// One column's sample: its NULL share over the whole table, in parts per million, and its
/// values, `None` for a NULL.
pub(crate) struct ColumnSample {
    null_ppm: u64,
    values: Vec<Option<String>>,
}

/// Every table of `dir`, by file name, each top-level string column's section.
pub(crate) fn sampled_text(dir: &Path) -> Result<String, String> {
    let mut files: Vec<_> = parquet_files(dir)?.into_values().collect();
    files.sort();
    let mut text = String::new();
    for file in files {
        table_text(&file, &mut text)?;
    }
    Ok(text)
}

/// `<dir>/../stats/<dir name>.samples`, where `analyze` writes it.
pub(crate) fn path_beside(dir: &Path) -> Result<std::path::PathBuf, String> {
    Ok(stats_dir(dir).join(format!("{}.samples", dataset_name(dir)?)))
}

fn table_text(path: &Path, text: &mut String) -> Result<(), String> {
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let table = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or_else(|| at(&"no table name"))?;
    let file = File::open(path).map_err(|e| at(&e))?;
    let builder = ParquetRecordBatchReaderBuilder::try_new(file).map_err(|e| at(&e))?;
    let strings: Vec<(usize, String)> = (builder.schema().fields().iter().enumerate())
        .filter(|(_, field)| {
            matches!(
                field.data_type(),
                DataType::Utf8 | DataType::LargeUtf8 | DataType::Utf8View
            )
        })
        .map(|(at, field)| (at, field.name().clone()))
        .collect();
    if strings.is_empty() {
        return Ok(());
    }
    let rows = builder.metadata().file_metadata().num_rows() as u64;
    let wanted = positions(rows);
    let roots = strings.iter().map(|(at, _)| *at);
    let mask = ProjectionMask::roots(builder.parquet_schema(), roots);
    let reader = (builder.with_projection(mask).with_batch_size(65_536))
        .build()
        .map_err(|e| at(&e))?;
    let mut columns: Vec<ColumnSample> = (0..strings.len())
        .map(|_| ColumnSample {
            null_ppm: 0,
            values: Vec::with_capacity(wanted.len()),
        })
        .collect();
    let (mut start, mut next) = (0u64, 0usize);
    for batch in reader {
        let batch = batch.map_err(|e| at(&e))?;
        let end = start + batch.num_rows() as u64;
        let taken: Vec<usize> = (wanted[next..].iter())
            .take_while(|&&row| row < end)
            .map(|&row| (row - start) as usize)
            .collect();
        for (sample, array) in columns.iter_mut().zip(batch.columns()) {
            sample.null_ppm += array.null_count() as u64;
            sample
                .values
                .extend(taken.iter().map(|&row| string_at(array.as_ref(), row)));
        }
        next += taken.len();
        start = end;
    }
    for ((_, name), sample) in strings.iter().zip(columns) {
        // `null_ppm` holds the NULL count until here.
        let null_ppm = match rows {
            0 => 0,
            _ => crate::optimizer::whole(sample.null_ppm as f64 * 1e6 / rows as f64) as u64,
        };
        let _ = writeln!(text, "== {table}.{name} null_ppm={null_ppm}");
        for value in &sample.values {
            match value {
                Some(value) => {
                    let _ = writeln!(text, "{}", escaped(value));
                }
                None => text.push_str("\\N\n"),
            }
        }
    }
    Ok(())
}

/// The rows sampled of a table of `rows`, ascending.
fn positions(rows: u64) -> Vec<u64> {
    match rows < SIZE {
        true => (0..rows).collect(),
        false => (0..SIZE).map(|i| i * rows / SIZE).collect(),
    }
}

fn string_at(array: &dyn Array, row: usize) -> Option<String> {
    if array.is_null(row) {
        return None;
    }
    let value = match array.data_type() {
        DataType::Utf8 => array.as_string::<i32>().value(row),
        DataType::LargeUtf8 => array.as_string::<i64>().value(row),
        _ => array.as_string_view().value(row),
    };
    Some(value.to_string())
}

fn escaped(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn open(path: &Path) -> Result<Samples, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub(crate) fn open_beside(data: &Path) -> Result<Samples, String> {
    open(&path_beside(data)?)
}

pub(crate) fn parse(text: &str) -> Result<Samples, String> {
    let mut columns: HashMap<(String, String), ColumnSample> = HashMap::new();
    let mut current: Option<((String, String), ColumnSample)> = None;
    let lines = text.strip_suffix('\n').unwrap_or(text);
    for (at, line) in lines.split('\n').enumerate().filter(|_| !text.is_empty()) {
        if let Some(heading) = heading(line) {
            columns.extend(current.take());
            current = Some(heading);
            continue;
        }
        let Some((_, sample)) = current.as_mut() else {
            return Err(format!(
                "line {}: a sampled value before any heading",
                at + 1
            ));
        };
        let value = match line {
            "\\N" => None,
            _ => Some(unescaped(line).map_err(|e| format!("line {}: {e}", at + 1))?),
        };
        sample.values.push(value);
    }
    columns.extend(current);
    Ok(Samples { columns })
}

/// `== <table>.<column> null_ppm=<n>`, the column named after the last dot as the prototype's
/// greedy pattern names it.
fn heading(line: &str) -> Option<((String, String), ColumnSample)> {
    let rest = line.strip_prefix("== ")?;
    let (name, ppm) = rest.split_once(" null_ppm=")?;
    let (table, column) = name.rsplit_once('.')?;
    let whitespace = |s: &str| s.is_empty() || s.chars().any(char::is_whitespace);
    if whitespace(table) || whitespace(column) || !ppm.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let null_ppm = ppm.parse().ok()?;
    let sample = ColumnSample {
        null_ppm,
        values: Vec::new(),
    };
    Some(((table.to_string(), column.to_string()), sample))
}

fn unescaped(line: &str) -> Result<String, String> {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            other => return Err(format!("`\\{}` is no escape", other.unwrap_or(' '))),
        }
    }
    Ok(out)
}

/// The least share a `LIKE` keeps: half of one sampled value.
const FLOOR: f64 = 1.0 / (2.0 * SIZE as f64);

pub(crate) fn share(
    samples: &Samples,
    table: &str,
    column: &str,
    pattern: &str,
    negated: bool,
) -> Option<f64> {
    let sample = samples
        .columns
        .get(&(table.to_string(), column.to_string()))?;
    let present: Vec<&str> = sample.values.iter().flatten().map(String::as_str).collect();
    let pattern: Vec<char> = pattern.chars().collect();
    let matched = present
        .iter()
        .filter(|value| is_like(value, &pattern))
        .count();
    let share = match present.len() {
        0 => FLOOR,
        n => (matched as f64 / n as f64).max(FLOOR),
    };
    let kept = if negated { 1.0 - share } else { share };
    Some(kept * (1.0 - sample.null_ppm as f64 / 1e6))
}

/// Whether all of `value` matches `pattern`: `%` any run, `_` one character, every other
/// character itself, a newline included.
fn is_like(value: &str, pattern: &[char]) -> bool {
    let value: Vec<char> = value.chars().collect();
    let (mut v, mut p) = (0, 0);
    // The last `%` seen, and where in `value` it was last made to end.
    let mut star: Option<(usize, usize)> = None;
    while v < value.len() {
        match pattern.get(p) {
            Some('%') => {
                star = Some((p, v));
                p += 1;
            }
            Some(&c) if c == '_' || c == value[v] => {
                p += 1;
                v += 1;
            }
            _ => match star {
                Some((at, from)) => {
                    star = Some((at, from + 1));
                    p = at + 1;
                    v = from + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&c| c == '%')
}
