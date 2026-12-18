//! A table's fingerprint: its rows and the sha256 of a text both languages write alike from the
//! footer, one line per flat column and row group — the column's path, the group, its rows, its
//! NULL count or `-`, its minimum and maximum or `-` for both. The prototype's `stats.py` writes
//! the same text; `testdata/fixtures/fingerprint.txt` holds the two to it.

use std::fmt::Write;

use datafusion::parquet::file::metadata::ParquetMetaData;
use datafusion::parquet::file::statistics::Statistics;
use datafusion::parquet::schema::types::SchemaDescriptor;
use sha2::{Digest, Sha256};

use super::sidecar::Fingerprint;

/// The leaves whose path has no `.`, in footer order: a list's or a struct's leaves are never
/// read, so a sidecar fits a dataset whichever embeddings it holds.
pub(crate) fn flat_leaves(descriptors: &SchemaDescriptor) -> Vec<usize> {
    (0..descriptors.num_columns())
        .filter(|&leaf| !descriptors.column(leaf).path().string().contains('.'))
        .collect()
}

pub(crate) fn of(metadata: &ParquetMetaData, nulls: &[Vec<Option<u64>>]) -> Fingerprint {
    let digest = Sha256::digest(text(metadata, nulls).as_bytes());
    Fingerprint {
        rows: metadata.file_metadata().num_rows() as u64,
        statistics_sha256: hex(&digest),
    }
}

pub(crate) fn text(metadata: &ParquetMetaData, nulls: &[Vec<Option<u64>>]) -> String {
    let mut out = String::new();
    for leaf in flat_leaves(metadata.file_metadata().schema_descr()) {
        let path = metadata
            .file_metadata()
            .schema_descr()
            .column(leaf)
            .path()
            .string();
        for (at, group) in metadata.row_groups().iter().enumerate() {
            let null_count = nulls[at][leaf].map_or("-".to_string(), |n| n.to_string());
            let (min, max) = bounds(group.column(leaf).statistics())
                .unwrap_or_else(|| ("-".to_string(), "-".to_string()));
            writeln!(
                out,
                "{path} {at} {} {null_count} {min} {max}",
                group.num_rows()
            )
            .expect("a String takes a write");
        }
    }
    out
}

/// A chunk's minimum and maximum as the text writes them, where it records both: none read from
/// the deprecated fields, and none of an INT96.
pub(crate) fn bounds(statistics: Option<&Statistics>) -> Option<(String, String)> {
    let statistics = statistics.filter(|s| !s.is_min_max_deprecated())?;
    let float = |v: f64| format!("{:016x}", v.to_bits());
    let bytes = |v: &[u8]| format!("x{}", hex(v));
    match statistics {
        Statistics::Boolean(v) => both(v.min_opt(), v.max_opt(), |b| u8::from(*b).to_string()),
        Statistics::Int32(v) => both(v.min_opt(), v.max_opt(), i32::to_string),
        Statistics::Int64(v) => both(v.min_opt(), v.max_opt(), i64::to_string),
        Statistics::Int96(_) => None,
        Statistics::Float(v) => both(v.min_opt(), v.max_opt(), |f| float(f64::from(*f))),
        Statistics::Double(v) => both(v.min_opt(), v.max_opt(), |f| float(*f)),
        Statistics::ByteArray(v) => both(v.min_opt(), v.max_opt(), |b| bytes(b.data())),
        Statistics::FixedLenByteArray(v) => both(v.min_opt(), v.max_opt(), |b| bytes(b.data())),
    }
}

fn both<T>(
    min: Option<&T>,
    max: Option<&T>,
    show: impl Fn(&T) -> String,
) -> Option<(String, String)> {
    Some((show(min?), show(max?)))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
