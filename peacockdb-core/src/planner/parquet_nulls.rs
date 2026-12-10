//! Does a column hold a NULL? One reader, off the parquet footers, at plan time.
//!
//! Four callers ask it and must not drift, because the answer decides a rewrite, a refusal,
//! which row groups a scan reads and whether `count(c)` is folded: the partitioner reads it
//! per surviving row group in the pass that also reads bytes and rows
//! (`translator/scan_mapping/parquet_meta.rs`), the row-group pruning reads the counts
//! themselves (`rowgroup_prune.rs`), the file statistics read whether they are recorded
//! (`null_count_format.rs`), and the logical nullability tracer has only a path and a column
//! name. [`Footer`] is what they share.

use std::io::{Read, Seek, SeekFrom};

use datafusion::parquet::file::FOOTER_SIZE;
use datafusion::parquet::file::metadata::{ParquetMetaData, ParquetMetaDataReader};
use datafusion::parquet::format::FileMetaData;
use datafusion::parquet::thrift::TSerializable;
use thrift::protocol::TCompactInputProtocol;

use crate::plan::PlanError;

/// A parquet file's footer, decoded twice: as parquet reads it, and as its thrift records
/// whether each column chunk has a NULL count. parquet 54.2.1 reads a missing count as zero
/// (#323), so the second reading is what tells an unknown count from a zero one.
pub(crate) struct Footer {
    pub(crate) metadata: ParquetMetaData,
    /// Per row group, per column chunk.
    null_count_recorded: Vec<Vec<bool>>,
}

impl Footer {
    /// The chunk's NULL count, `None` where its footer records none.
    pub(crate) fn null_count(&self, group: usize, column: usize) -> Option<u64> {
        if !self.null_count_recorded[group][column] {
            return None;
        }
        self.metadata
            .row_group(group)
            .column(column)
            .statistics()
            .and_then(|statistics| statistics.null_count_opt())
    }

    /// Whether the chunk may hold a NULL: an unknown count is not a promise of none.
    pub(crate) fn nulls_possible(&self, group: usize, column: usize) -> bool {
        self.null_count(group, column).is_none_or(|count| count > 0)
    }

    pub(crate) fn null_count_recorded_in_every_group(&self, column: usize) -> bool {
        self.null_count_recorded.iter().all(|group| group[column])
    }

    /// The position of `column` among the leaves, which is its chunk's position in every row
    /// group: a flat schema, as `parquet_meta.rs` assumes for bytes.
    pub(crate) fn leaf(&self, column: &str) -> Option<usize> {
        self.metadata
            .file_metadata()
            .schema_descr()
            .columns()
            .iter()
            .position(|descriptor| descriptor.name() == column)
    }
}

/// The footer of the parquet at `path`, its tail read once.
pub(crate) fn read_footer(path: &str) -> Result<Footer, PlanError> {
    let invalid = |e: &dyn std::fmt::Display| PlanError::Invalid(format!("{path}: {e}"));
    let mut file = std::fs::File::open(path).map_err(|e| invalid(&e))?;
    let mut tail = [0u8; FOOTER_SIZE];
    file.seek(SeekFrom::End(-(FOOTER_SIZE as i64)))
        .and_then(|_| file.read_exact(&mut tail))
        .map_err(|e| invalid(&e))?;
    let length = ParquetMetaDataReader::decode_footer(&tail).map_err(|e| invalid(&e))?;
    let mut thrift = vec![0u8; length];
    file.seek(SeekFrom::End(-((FOOTER_SIZE + length) as i64)))
        .and_then(|_| file.read_exact(&mut thrift))
        .map_err(|e| invalid(&e))?;
    let metadata = ParquetMetaDataReader::decode_metadata(&thrift).map_err(|e| invalid(&e))?;
    let raw = FileMetaData::read_from_in_protocol(&mut TCompactInputProtocol::new(&thrift[..]))
        .map_err(|e| invalid(&e))?;
    let null_count_recorded = raw
        .row_groups
        .iter()
        .map(|group| {
            group
                .columns
                .iter()
                .map(|chunk| {
                    chunk
                        .meta_data
                        .as_ref()
                        .and_then(|meta| meta.statistics.as_ref())
                        .is_some_and(|statistics| statistics.null_count.is_some())
                })
                .collect()
        })
        .collect();
    Ok(Footer {
        metadata,
        null_count_recorded,
    })
}

/// The footer of the parquet at `path` as parquet decodes it, and per row group and column
/// chunk its NULL count, `None` where the footer records none.
pub(crate) fn footer_null_counts(
    path: &str,
) -> Result<(ParquetMetaData, Vec<Vec<Option<u64>>>), PlanError> {
    let footer = read_footer(path)?;
    let counts = (0..footer.metadata.num_row_groups())
        .map(|group| {
            let columns = footer.metadata.row_group(group).num_columns();
            (0..columns)
                .map(|column| footer.null_count(group, column))
                .collect()
        })
        .collect();
    Ok((footer.metadata, counts))
}

/// Whether `column` of the parquet at `path` holds a NULL in any row group.
///
/// Every group is read: pruning belongs to the partitioner, which has a predicate, and this
/// answers about the column as the data holds it.
pub(crate) fn column_may_hold_null(path: &str, column: &str) -> Result<bool, PlanError> {
    let footer = read_footer(path)?;
    let position = footer
        .leaf(column)
        .ok_or_else(|| PlanError::Invalid(format!("{path}: no column {column}")))?;
    Ok((0..footer.metadata.num_row_groups()).any(|group| footer.nulls_possible(group, position)))
}
