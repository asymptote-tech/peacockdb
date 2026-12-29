//! The footer reader: a file's footer decoded through the planner's reader, which tells an
//! absent NULL count from 0, and per flat column and row group its rows, NULLs and bounds as
//! Arrow scalars of the file's type.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use datafusion::arrow::array::ArrayRef;
use datafusion::arrow::datatypes::Schema;
use datafusion::parquet::arrow::arrow_reader::statistics::StatisticsConverter;
use datafusion::parquet::arrow::parquet_to_arrow_schema;
use datafusion::parquet::file::metadata::ParquetMetaData;
use datafusion::scalar::ScalarValue;

use super::fingerprint::{bounds, flat_leaves};
use super::{FooterCache, GroupRange};

/// A footer as parquet decodes it, per row group and leaf its NULL count where recorded, and the
/// Arrow schema its bounds convert to.
pub(crate) struct Decoded {
    pub(crate) metadata: ParquetMetaData,
    pub(crate) nulls: Vec<Vec<Option<u64>>>,
    pub(crate) schema: Schema,
}

pub(crate) fn decode(path: &Path) -> Result<Decoded, String> {
    let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let name = path.to_str().ok_or_else(|| at(&"not a UTF-8 path"))?;
    let (metadata, nulls) = crate::planner::footer_null_counts(name).map_err(|e| e.to_string())?;
    let file = metadata.file_metadata();
    let schema = parquet_to_arrow_schema(file.schema_descr(), file.key_value_metadata())
        .map_err(|e| at(&e))?;
    Ok(Decoded {
        metadata,
        nulls,
        schema,
    })
}

/// The leaf of the flat column `column`, matched by path, never by a leaf's name.
pub(crate) fn flat_leaf(footer: &Decoded, column: &str) -> Option<usize> {
    let descriptors = footer.metadata.file_metadata().schema_descr();
    flat_leaves(descriptors)
        .into_iter()
        .find(|&leaf| descriptors.column(leaf).path().string() == column)
}

pub(crate) fn ranges(footer: &Decoded, column: &str) -> Result<Vec<GroupRange>, String> {
    let leaf = flat_leaf(footer, column).ok_or_else(|| format!("no flat column {column}"))?;
    let descriptors = footer.metadata.file_metadata().schema_descr();
    let converter = StatisticsConverter::try_new(column, &footer.schema, descriptors)
        .map_err(|e| format!("{column}: {e}"))?;
    let groups = footer.metadata.row_groups();
    let mins = converter
        .row_group_mins(groups.iter())
        .map_err(|e| format!("{column}: {e}"))?;
    let maxes = converter
        .row_group_maxes(groups.iter())
        .map_err(|e| format!("{column}: {e}"))?;
    groups
        .iter()
        .enumerate()
        .map(|(at, group)| {
            let statistics = group.column(leaf).statistics();
            let exact = statistics.is_some_and(|s| s.min_is_exact() && s.max_is_exact());
            let recorded = bounds(statistics).is_some() && exact;
            let (min, max) = match recorded {
                true => (scalar(&mins, at)?, scalar(&maxes, at)?),
                false => (None, None),
            };
            let (min, max) = match (min, max) {
                (Some(min), Some(max)) if !is_nan(&min) && !is_nan(&max) => (Some(min), Some(max)),
                _ => (None, None),
            };
            Ok(GroupRange {
                rows: group.num_rows() as u64,
                statistics: statistics.is_some(),
                nulls: footer.nulls[at][leaf],
                min,
                max,
            })
        })
        .collect()
}

/// The greatest distinct count a chunk of `leaf` records, 0 where none does.
pub(crate) fn chunk_distinct(footer: &Decoded, leaf: usize) -> u64 {
    let groups = footer.metadata.row_groups().iter();
    groups
        .filter_map(|group| group.column(leaf).statistics()?.distinct_count_opt())
        .max()
        .unwrap_or(0)
}

fn scalar(values: &ArrayRef, at: usize) -> Result<Option<ScalarValue>, String> {
    let value = ScalarValue::try_from_array(values, at).map_err(|e| e.to_string())?;
    Ok((!value.is_null()).then_some(value))
}

fn is_nan(value: &ScalarValue) -> bool {
    match value {
        ScalarValue::Float16(Some(v)) => v.is_nan(),
        ScalarValue::Float32(Some(v)) => v.is_nan(),
        ScalarValue::Float64(Some(v)) => v.is_nan(),
        _ => false,
    }
}

pub(crate) fn empty_cache() -> FooterCache {
    FooterCache {
        footers: Mutex::new(HashMap::new()),
        decodes: AtomicU64::new(0),
        hits: AtomicU64::new(0),
    }
}

pub(crate) fn cached_ranges(
    cache: &FooterCache,
    path: &Path,
    column: &str,
) -> Result<Vec<GroupRange>, String> {
    ranges(cached(cache, path)?.as_ref(), column)
}

pub(crate) fn cached_group_rows(cache: &FooterCache, path: &Path) -> Result<Vec<u64>, String> {
    let footer = cached(cache, path)?;
    let groups = footer.metadata.row_groups();
    Ok(groups.iter().map(|group| group.num_rows() as u64).collect())
}

pub(crate) fn cached_flat_columns(cache: &FooterCache, path: &Path) -> Result<Vec<String>, String> {
    let footer = cached(cache, path)?;
    let descriptors = footer.metadata.file_metadata().schema_descr();
    let leaves = flat_leaves(descriptors).into_iter();
    Ok(leaves
        .map(|leaf| descriptors.column(leaf).path().string())
        .collect())
}

fn cached(cache: &FooterCache, path: &Path) -> Result<Arc<Decoded>, String> {
    let mut footers = cache.footers.lock().unwrap_or_else(PoisonError::into_inner);
    match footers.get(path) {
        Some(footer) => {
            cache.hits.fetch_add(1, Ordering::Relaxed);
            Ok(Arc::clone(footer))
        }
        None => {
            let footer = Arc::new(decode(path)?);
            cache.decodes.fetch_add(1, Ordering::Relaxed);
            footers.insert(path.to_path_buf(), Arc::clone(&footer));
            Ok(footer)
        }
    }
}

pub(crate) fn counts(cache: &FooterCache) -> (u64, u64) {
    (
        cache.decodes.load(Ordering::Relaxed),
        cache.hits.load(Ordering::Relaxed),
    )
}
