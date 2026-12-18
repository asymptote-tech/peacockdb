//! A sidecar opened against its data. A table is refused when its fingerprint differs from its
//! footers', as the prototype refuses one when it is read; an entry is dropped when the footers
//! contradict it. Neither is repaired.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use datafusion::arrow::datatypes::DataType;

use super::convert::scalar_as_i128;
use super::encode::{Units, units};
use super::footer::{self, Decoded, chunk_distinct, flat_leaf};
use super::sidecar::{self, TableEntry};
use super::{ColumnStatistics, Listed, StatisticsCatalog, fingerprint};

pub(crate) fn open(path: &Path, data: &Path) -> Result<StatisticsCatalog, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let sidecar = sidecar::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let files = super::analyze::parquet_files(data)?;
    let mut recorded: BTreeMap<String, TableEntry> = sidecar.tables.into_iter().collect();
    let names: BTreeSet<String> = files.keys().chain(recorded.keys()).cloned().collect();
    let (mut tables, mut listed) = (HashMap::new(), Vec::new());
    for name in names {
        let refused = |reason: String| Listed {
            table: name.clone(),
            entry: None,
            reason,
        };
        match (files.get(&name), recorded.remove(&name)) {
            (Some(_), None) => listed.push(refused("not in the sidecar".to_string())),
            (None, Some(_)) => listed.push(refused(format!("no file in {}", data.display()))),
            (Some(file), Some(entry)) => match footer::decode(file) {
                Err(e) => listed.push(refused(format!("its footer cannot be read: {e}"))),
                Ok(decoded)
                    if fingerprint::of(&decoded.metadata, &decoded.nulls) != entry.fingerprint =>
                {
                    listed.push(refused(
                        "its fingerprint differs from its footers'".to_string(),
                    ))
                }
                Ok(decoded) => {
                    let entry = checked(&name, entry, &decoded, &mut listed);
                    tables.insert(name, entry);
                }
            },
            (None, None) => unreachable!("a name is a file's or the sidecar's"),
        }
    }
    Ok(StatisticsCatalog {
        method: sidecar.method,
        tables,
        listed,
    })
}

pub(crate) fn open_beside(data: &Path) -> Result<StatisticsCatalog, String> {
    let name = super::analyze::dataset_name(data)?;
    let stats = super::analyze::stats_dir(data);
    let exact = stats.join(format!("{name}.json"));
    let path: PathBuf = match exact.exists() {
        true => exact,
        false => stats.join(format!("{name}.hll.json")),
    };
    open(&path, data)
}

/// `entry` less what the footers contradict, each dropped entry listed.
fn checked(
    table: &str,
    mut entry: TableEntry,
    footer: &Decoded,
    listed: &mut Vec<Listed>,
) -> TableEntry {
    let rows = footer.metadata.file_metadata().num_rows() as u64;
    let mut drop = |entry: String, reason: String| {
        listed.push(Listed {
            table: table.to_string(),
            entry: Some(entry),
            reason,
        })
    };
    entry.columns.retain(
        |(column, counted)| match contradiction(footer, column, counted.ndv) {
            Some(reason) => {
                drop(column.clone(), reason);
                false
            }
            None => true,
        },
    );
    entry.sets.retain(|set| match set.ndv > rows {
        true => {
            drop(
                set.columns.join(","),
                format!("NDV {} is over its table's rows, {rows}", set.ndv),
            );
            false
        }
        false => true,
    });
    entry
}

/// Why the footers contradict `ndv` of `column`, if they do. A check whose figure some chunk
/// lacks is not made.
fn contradiction(footer: &Decoded, column: &str, ndv: u64) -> Option<String> {
    let leaf = flat_leaf(footer, column)?;
    let groups = footer::ranges(footer, column).ok()?;
    let rows: u64 = groups.iter().map(|g| g.rows).sum();
    let nulls: Option<u64> = groups.iter().map(|g| g.nulls).sum();
    let values = rows.saturating_sub(nulls.unwrap_or(0));
    if ndv > values {
        return Some(format!("NDV {ndv} is over its rows less NULLs, {values}"));
    }
    let chunk = chunk_distinct(footer, leaf);
    if ndv < chunk {
        return Some(format!(
            "NDV {ndv} is under a chunk's distinct count, {chunk}"
        ));
    }
    let data_type = footer.schema.field_with_name(column).ok()?.data_type();
    if units(data_type) == Units::None {
        return None;
    }
    // A dictionary hint's bounds are of its value type.
    let declared = match data_type {
        DataType::Dictionary(_, values) => values.as_ref(),
        plain => plain,
    };
    let mut extent: Option<(i128, i128)> = None;
    for group in groups
        .iter()
        .filter(|g| g.nulls != Some(g.rows) && g.rows > 0)
    {
        let least = scalar_as_i128(group.min.as_ref()?, declared)?;
        let greatest = scalar_as_i128(group.max.as_ref()?, declared)?;
        extent = Some(extent.map_or((least, greatest), |(l, g)| (l.min(least), g.max(greatest))));
    }
    let (least, greatest) = extent?;
    let span = (greatest.wrapping_sub(least) as u128).saturating_add(1);
    (u128::from(ndv) > span).then(|| format!("NDV {ndv} is over its range, {span}"))
}

pub(crate) fn column(
    catalog: &StatisticsCatalog,
    table: &str,
    column: &str,
) -> Option<ColumnStatistics> {
    let entry = catalog.tables.get(table)?;
    let (_, counted) = entry.columns.iter().find(|(c, _)| c == column)?;
    Some(ColumnStatistics {
        ndv: counted.ndv,
        avg_bytes: counted.avg_bytes,
    })
}

pub(crate) fn set_ndv(catalog: &StatisticsCatalog, table: &str, columns: &[&str]) -> Option<u64> {
    let mut wanted: Vec<&str> = columns.to_vec();
    wanted.sort_unstable();
    let entry = catalog.tables.get(table)?;
    entry
        .sets
        .iter()
        .find(|set| {
            let mut listed: Vec<&str> = set.columns.iter().map(String::as_str).collect();
            listed.sort_unstable();
            listed == wanted
        })
        .map(|set| set.ndv)
}
