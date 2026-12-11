//! The statistics component's tests: the counting on crafted files and on the committed sf1
//! sidecars, the sidecar's text, the catalog's checks and the footer reader.

mod bounds;
mod catalog;
mod composites;
mod encoding;
mod fingerprint;
mod footer;
mod format;
mod recount;
mod samples;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use datafusion::arrow::array::{ArrayRef, RecordBatch};
use datafusion::arrow::datatypes::{Field, Schema};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::file::properties::WriterProperties;
use datafusion::parquet::format::FileMetaData;
use datafusion::parquet::thrift::{TCompactOutputProtocol, TSerializable};
use thrift::protocol::TCompactInputProtocol;

/// A fresh directory under the temp dir, named for the test and the process, and numbered so that
/// two calls of one name, which parallel tests may make, never share it.
pub(crate) fn scratch(name: &str) -> PathBuf {
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let process = std::process::id();
    let dir = std::env::temp_dir().join(format!("stats_{name}_{process}_{call}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

/// `columns` written as `<dir>/<table>.parquet`, `rows_per_group` rows to a row group.
pub(crate) fn write_table(
    dir: &Path,
    table: &str,
    columns: Vec<(&str, ArrayRef)>,
    rows_per_group: usize,
) -> PathBuf {
    let fields: Vec<Field> = columns
        .iter()
        .map(|(name, array)| Field::new(*name, array.data_type().clone(), true))
        .collect();
    let schema = Arc::new(Schema::new(fields));
    let batch = RecordBatch::try_new(
        Arc::clone(&schema),
        columns.into_iter().map(|(_, array)| array).collect(),
    )
    .expect("the batch");
    let properties = WriterProperties::builder()
        .set_max_row_group_size(rows_per_group)
        .build();
    let path = dir.join(format!("{table}.parquet"));
    let file = std::fs::File::create(&path).expect("the file");
    let mut writer = ArrowWriter::try_new(file, schema, Some(properties)).expect("a writer");
    writer.write(&batch).expect("the rows");
    writer.close().expect("the footer");
    path
}

/// The parquet file at `path` with its footer's thrift rewritten by `edit`.
pub(crate) fn rewrite_footer(path: &Path, edit: impl FnOnce(&mut FileMetaData)) {
    let bytes = std::fs::read(path).expect("the file");
    let end = bytes.len() - 8;
    let length = u32::from_le_bytes(bytes[end..end + 4].try_into().expect("four bytes")) as usize;
    let (data, footer) = (&bytes[..end - length], &bytes[end - length..end]);
    let mut metadata = FileMetaData::read_from_in_protocol(&mut TCompactInputProtocol::new(footer))
        .expect("the footer decodes");
    edit(&mut metadata);
    let mut rewritten = Vec::new();
    metadata
        .write_to_out_protocol(&mut TCompactOutputProtocol::new(&mut rewritten))
        .expect("the footer encodes");
    let mut out = data.to_vec();
    out.extend_from_slice(&rewritten);
    out.extend_from_slice(&(rewritten.len() as u32).to_le_bytes());
    out.extend_from_slice(b"PAR1");
    std::fs::write(path, out).expect("the rewritten file");
}
