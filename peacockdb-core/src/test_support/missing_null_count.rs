//! A parquet file whose column chunks carry statistics and no NULL count, as a writer may leave
//! them: the parquet crate writes one, so its footer is rewritten without (#323).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use datafusion::arrow::array::{Int32Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema};
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::file::properties::{EnabledStatistics, WriterProperties};
use datafusion::parquet::format::FileMetaData;
use datafusion::parquet::thrift::{TCompactOutputProtocol, TSerializable};
use thrift::protocol::TCompactInputProtocol;

/// The file's name, which is its table's.
pub(crate) const TABLE: &str = "nulls_unrecorded";

const ROWS: i32 = 400;
const ROWS_PER_GROUP: usize = 100;

/// `k` is NULL on every seventh row of the second and fourth row groups and `i` elsewhere, so
/// two groups hold NULLs and every `g` (`i % 4`) holds one.
fn k_is_null(i: i32) -> bool {
    (i / ROWS_PER_GROUP as i32) % 2 == 1 && i % 7 == 0
}

/// Writes `nulls_unrecorded.parquet` (`g`, `id`, `k`, all INT) into `dir` and returns its path.
pub(crate) fn write(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).expect("the file's directory");
    let path = dir.join(format!("{TABLE}.parquet"));
    let schema = Arc::new(Schema::new(vec![
        Field::new("g", DataType::Int32, false),
        Field::new("id", DataType::Int32, false),
        Field::new("k", DataType::Int32, true),
    ]));
    let batch = RecordBatch::try_new(
        Arc::clone(&schema),
        vec![
            Arc::new(Int32Array::from_iter_values((0..ROWS).map(|i| i % 4))),
            Arc::new(Int32Array::from_iter_values(0..ROWS)),
            Arc::new(Int32Array::from_iter(
                (0..ROWS).map(|i| (!k_is_null(i)).then_some(i)),
            )),
        ],
    )
    .expect("the batch");
    // Chunk statistics only: no page index, whose own NULL counts are another reader's.
    let properties = WriterProperties::builder()
        .set_max_row_group_size(ROWS_PER_GROUP)
        .set_statistics_enabled(EnabledStatistics::Chunk)
        .build();
    let mut bytes = Vec::new();
    let mut writer = ArrowWriter::try_new(&mut bytes, schema, Some(properties)).expect("a writer");
    writer.write(&batch).expect("the rows");
    writer.close().expect("the footer");

    let (data, footer) = split_footer(&bytes);
    let mut metadata = FileMetaData::read_from_in_protocol(&mut TCompactInputProtocol::new(footer))
        .expect("the footer decodes");
    for group in &mut metadata.row_groups {
        for chunk in &mut group.columns {
            let statistics = chunk
                .meta_data
                .as_mut()
                .and_then(|meta| meta.statistics.as_mut())
                .expect("the writer records chunk statistics");
            statistics.null_count = None;
        }
    }
    let mut rewritten = Vec::new();
    metadata
        .write_to_out_protocol(&mut TCompactOutputProtocol::new(&mut rewritten))
        .expect("the footer encodes");
    let mut out = data.to_vec();
    out.extend_from_slice(&rewritten);
    out.extend_from_slice(&(rewritten.len() as u32).to_le_bytes());
    out.extend_from_slice(b"PAR1");
    std::fs::write(&path, out).expect("the file");
    path
}

/// A parquet file's bytes up to its footer, and the footer's thrift.
pub(crate) fn split_footer(bytes: &[u8]) -> (&[u8], &[u8]) {
    let end = bytes.len() - 8;
    let length = u32::from_le_bytes(bytes[end..end + 4].try_into().expect("four bytes")) as usize;
    (&bytes[..end - length], &bytes[end - length..end])
}

/// Per row group, per column chunk: whether the chunk has statistics, and whether they record
/// a NULL count.
pub(crate) fn chunk_statistics(path: &Path) -> Vec<Vec<(bool, bool)>> {
    let bytes = std::fs::read(path).expect("the file");
    let (_, footer) = split_footer(&bytes);
    let metadata = FileMetaData::read_from_in_protocol(&mut TCompactInputProtocol::new(footer))
        .expect("the footer decodes");
    metadata
        .row_groups
        .iter()
        .map(|group| {
            group
                .columns
                .iter()
                .map(|chunk| {
                    let statistics = chunk.meta_data.as_ref().and_then(|m| m.statistics.as_ref());
                    (
                        statistics.is_some(),
                        statistics.is_some_and(|s| s.null_count.is_some()),
                    )
                })
                .collect()
        })
        .collect()
}
