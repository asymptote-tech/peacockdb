//! `peacockdb analyze`: a dataset directory's tables counted into its sidecar, with the sets its
//! composite list names and, from a decision log, the sets the estimator asked for; and its string
//! columns sampled beside it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::Method;
use super::composites::CompositeList;
use super::count::{TableCount, count_table};
use super::samples::sampled_text;
use super::sidecar::{Sidecar, sidecar_of, text};
use crate::optimizer::DecisionLog;

/// The directory's own name, `tpch.sf1`.
pub(crate) fn dataset_name(dir: &Path) -> Result<&str, String> {
    dir.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("{}: not a dataset directory", dir.display()))
}

/// `<dir>/../stats`, taken from the path as written: a dataset directory is often a link, and
/// its target's parent is another tree's.
pub(crate) fn stats_dir(dir: &Path) -> PathBuf {
    dir.parent().unwrap_or(Path::new("")).join("stats")
}

/// The directory's `*.parquet` files by stem.
pub(crate) fn parquet_files(dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut files = BTreeMap::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if path.extension().is_some_and(|e| e == "parquet") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                files.insert(stem.to_string(), path.clone());
            }
        }
    }
    Ok(files)
}

pub(crate) fn analyze(
    dir: &Path,
    method: Method,
    out: Option<&Path>,
    composites: Option<&Path>,
    asked: Option<&Path>,
) -> Result<String, String> {
    let name = dataset_name(dir)?;
    let stats = stats_dir(dir);
    let bench = name.split('.').next().unwrap_or(name);
    let listed = stats.join(format!("{bench}.composites"));
    let list_path = match (composites, asked) {
        (Some(path), _) => Some(path.to_path_buf()),
        (None, Some(_)) => {
            return Err("--asked needs --composites, the list it inserts into".to_string());
        }
        (None, None) => listed.exists().then_some(listed),
    };
    let mut list = match &list_path {
        Some(path) => CompositeList::read(path)?,
        None => CompositeList::default(),
    };
    let mut inserted = 0;
    if let Some(log_path) = asked {
        let in_log = |e: &dyn std::fmt::Display| format!("{}: {e}", log_path.display());
        let text = std::fs::read_to_string(log_path).map_err(|e| in_log(&e))?;
        let log = DecisionLog::parse(&text).map_err(|e| in_log(&e))?;
        for (table, columns) in log.asked().map_err(|e| in_log(&e))? {
            let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
            inserted += usize::from(list.insert(&table, &columns));
        }
    }

    // Nothing is written until the sets have counted and the strings are sampled: a logged set
    // the data lacks, or a table the sampler cannot read, fails here and leaves every file as it
    // was.
    let sidecar = count_dataset(dir, method, &list)?;
    let sampled = sampled_text(dir)?;
    let suffix = match method {
        Method::Exact => "json",
        Method::Estimated => "hll.json",
    };
    let out = out.map_or_else(|| stats.join(format!("{name}.{suffix}")), Path::to_path_buf);
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&out, text(&sidecar)).map_err(|e| format!("{}: {e}", out.display()))?;
    let samples = out.with_file_name(format!("{name}.samples"));
    std::fs::write(&samples, sampled).map_err(|e| format!("{}: {e}", samples.display()))?;
    if let Some(path) = list_path.as_ref().filter(|_| inserted > 0) {
        std::fs::write(path, list.text()).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let columns: usize = sidecar.tables.iter().map(|(_, t)| t.columns.len()).sum();
    let sets: usize = sidecar.tables.iter().map(|(_, t)| t.sets.len()).sum();
    Ok(format!(
        "{}: {} tables, {columns} columns, {sets} sets ({inserted} inserted from the log); {}",
        out.display(),
        sidecar.tables.len(),
        samples.display()
    ))
}

/// Every table of `dir` counted with its sets in `list`. A table or column the list names and
/// the data lacks is an error.
pub(crate) fn count_tables(
    dir: &Path,
    method: Method,
    list: &CompositeList,
) -> Result<Vec<(String, TableCount)>, String> {
    let files = parquet_files(dir)?;
    if files.is_empty() {
        return Err(format!("no parquet under {}", dir.display()));
    }
    if let Some(table) = list.tables().find(|table| !files.contains_key(*table)) {
        return Err(format!(
            "the composite list names {table}, which {} lacks",
            dir.display()
        ));
    }
    files
        .iter()
        .map(|(stem, path)| {
            Ok((
                stem.clone(),
                count_table(path, &list.sets_of(stem), method)?,
            ))
        })
        .collect()
}

pub(crate) fn count_dataset(
    dir: &Path,
    method: Method,
    list: &CompositeList,
) -> Result<Sidecar, String> {
    count_tables(dir, method, list).map(|tables| sidecar_of(method, &tables))
}
