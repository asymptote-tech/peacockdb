//! The corpus goldens: where they live, how a case reads one section, and how a
//! regenerating case writes one without losing the others.
//!
//! One file per mode holds every query, so several test cases write one path. A whole-file
//! write would be last-writer-wins — every other query's section dropped, and the run
//! green. So a write takes an advisory lock on the directory, merges its own section into what
//! is there, and publishes by renaming a sibling onto the name.

use std::io::Write;
use std::path::{Path, PathBuf};

use super::corpus::line_row_order;
use super::golden_text::{line_difference, ordered_sections};
use super::{
    BENCHMARK_SETS, COMMITTED_CUDF_VERSION, CORPUS_DATASETS, CsvRow, MODES, Regeneration, RowOrder,
    SKIPPED, TIER, duckdb_oracle, golden_dir_for, registry,
};

#[cfg(test)]
mod tests;

/// `<mode>-<tier>.cpu.txt` — the per-node tree of every query that ran at this mode.
pub(crate) fn cpu_golden(dataset: &str, sf: &str, mode: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join(format!("{mode}-{}.cpu.txt", TIER.label()))
}

/// `<mode>-<tier>.cost.txt`, derived per section from the `.cpu.txt` beside it.
pub(crate) fn cost_golden(dataset: &str, sf: &str, mode: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join(format!("{mode}-{}.cost.txt", TIER.label()))
}

/// `<tier>.result.txt` — one entry per query, keyed by the query alone, because the
/// modes are supposed to agree on results. The tier is in the name for the same reason it
/// is in the others': a second tier would be a second file rather than a silent overwrite.
pub(crate) fn result_golden(dataset: &str, sf: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join(format!("{}.result.txt", TIER.label()))
}

/// `duckdb-result.txt` — DuckDB's answer to every query of this dataset, one section each,
/// written by `testdata/duckdb_result.py`. No `mode=` line: DuckDB has no planning modes.
pub(crate) fn duckdb_golden(dataset: &str, sf: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join("duckdb-result.txt")
}

/// `sirius-result.txt` — Sirius's answers on the H100, one section per query, rendered from
/// its answers database by `testdata/duckdb_result.py --answers`, so in `duckdb-result.txt`'s
/// format.
pub(crate) fn sirius_result_golden(dataset: &str, sf: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join("sirius-result.txt")
}

/// `fused-exec-result.txt` — the answers of the executor of the fused plan
/// (`scripts/fused_exec/execute.py`), in `duckdb-result.txt`'s format.
pub(crate) fn fused_exec_result_golden(dataset: &str, sf: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join("fused-exec-result.txt")
}

/// `gpu-result.txt` — the device's own answers, one section per (query, mode), written only
/// under `PCK_WRITE_GPU_RESULT` and brought home from whichever host held the card. A record,
/// never an authority. `version` names a cuDF other than the committed 25.02, whose file is
/// gitignored beside it.
pub(crate) fn gpu_result_golden(dataset: &str, sf: &str, version: Option<&str>) -> PathBuf {
    let name = match version {
        None => "gpu-result.txt".to_string(),
        Some(version) => format!("gpu-result-{version}.txt"),
    };
    golden_dir_for(dataset, sf).join(name)
}

/// The registry's `stored` cell for one corpus query, read off `.result.txt`,
/// `duckdb-result.txt` and the committed `gpu-result.txt`. A corpus line with no section on
/// any side panics through [`registry::stored_cell`]; none exists today.
pub(crate) fn stored_of(dataset: &str, sf: &str, query: &str) -> String {
    let read = |path: PathBuf| std::fs::read_to_string(path).unwrap_or_default();
    let one = |path: PathBuf| {
        ordered_sections(&read(path))
            .into_iter()
            .find(|(name, _)| name == query)
            .and_then(|(_, body)| registry::stored_format(&body))
    };
    let gpu: Vec<registry::Stored> =
        duckdb_oracle::gpu_result_sections(&read(gpu_result_golden(dataset, sf, None)))
            .into_iter()
            .filter(|section| section.query == query)
            .filter_map(|section| registry::stored_format(&section.body))
            .collect();
    registry::stored_cell(
        one(result_golden(dataset, sf)),
        one(duckdb_golden(dataset, sf)),
        &gpu,
    )
}

/// The cuDF a `gpu-result` file's NAME promises: the suffix where it has one, and
/// [`COMMITTED_CUDF_VERSION`] where it does not. One rule, read by the writer deciding which
/// file a cycle may record into and by every reader asking whether a file is what its name says.
fn cudf_a_path_promises(version: Option<&str>) -> &str {
    version.unwrap_or(COMMITTED_CUDF_VERSION)
}

/// The knob that records a `gpu-result` file, as the operator must type it.
///
/// `=1` records the COMMITTED file, so a message that always said `=1` told a reader looking at
/// a missing `gpu-result-26.02.txt` to overwrite cuDF 25.02's answers — the one thing "one
/// version per file" forbids. The value and the path are one choice, formatted in one place.
pub(crate) fn recording_knob(version: Option<&str>) -> String {
    format!("PCK_WRITE_GPU_RESULT={}", version.unwrap_or("1"))
}

/// The knob that records the file a given cuDF owns — the committed one for
/// [`COMMITTED_CUDF_VERSION`], a versioned one for anything else.
fn recording_knob_for_cudf(cudf: &str) -> String {
    recording_knob((cudf != COMMITTED_CUDF_VERSION).then_some(cudf))
}

/// The cuDF a `gpu-result` file was recorded under: the `cudf=` provenance line [`merged_cells`]
/// writes before the first section. `None` for a file carrying none.
///
/// Every preamble line rather than the first `cudf=`: two provenance lines name two cuDFs, and
/// a reader stopping at the first would let the second contradict it unseen.
pub(crate) fn gpu_result_cudf(text: &str) -> Option<&str> {
    let stamps: Vec<&str> = text
        .lines()
        .take_while(|line| !line.starts_with("== "))
        .filter_map(|line| line.strip_prefix("cudf="))
        .collect();
    assert!(
        stamps.len() <= 1,
        "a gpu-result file carries one `cudf=` line, naming the cuDF that recorded its \
         sections; this one has {}",
        stamps.len()
    );
    stamps.first().copied()
}

/// A `gpu-result` file's provenance line against the path it was read as, which is the whole of
/// "one version per file" on the read side: `gpu-result.txt` holds cuDF 25.02's answers and
/// `gpu-result-<v>.txt` holds v's.
pub(crate) fn gpu_result_cudf_matches_path(
    text: &str,
    version: Option<&str>,
) -> Result<(), String> {
    let promised = cudf_a_path_promises(version);
    match gpu_result_cudf(text) {
        Some(recorded) if recorded == promised => Ok(()),
        Some(recorded) => Err(format!(
            "recorded under cuDF {recorded} and read as cuDF {promised}'s. Restore this file \
             (git checkout) and record {recorded}'s answers with {} instead",
            recording_knob_for_cudf(recorded)
        )),
        None => Err(format!(
            "no `cudf=` line, so nothing says which cuDF recorded it — re-record it with {}",
            recording_knob(version)
        )),
    }
}

/// Which file a recording cycle may write, given the cuDF the binary is linked against: the
/// committed one from [`COMMITTED_CUDF_VERSION`] alone, `gpu-result-<v>.txt` from v.
///
/// This is what takes "one version per file" off the operator. A 26.02 cycle that typed
/// `PCK_WRITE_GPU_RESULT=1` otherwise writes 26.02's answers over the committed 25.02 file, and
/// the only thing standing between that and a commit is the diff somebody reads.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn recording_cudf_suits_the_path(
    cudf: &str,
    version: Option<&str>,
) -> Result<(), String> {
    let promised = cudf_a_path_promises(version);
    match cudf == promised {
        true => Ok(()),
        false => Err(format!(
            "this binary is linked against cuDF {cudf} and {} records cuDF {promised}'s file — \
             record with {} instead",
            recording_knob(version),
            recording_knob_for_cudf(cudf)
        )),
    }
}

pub(crate) fn regeneration() -> Regeneration {
    match (
        std::env::var("UPDATE_CANONICAL").is_ok(),
        std::env::var("PCK_UPDATE_SECTIONS").is_ok(),
    ) {
        (_, true) => Regeneration::Sections,
        (true, false) => Regeneration::Whole,
        (false, false) => Regeneration::No,
    }
}

/// Read this query's section, or panic naming what a reader has to do next. A missing file
/// and a missing section are different failures and say so: the first is a golden nobody
/// has generated, the second is a query whose coverage is claimed and not recorded.
pub(crate) fn section_of(path: &Path, query: &str) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_else(|_| {
        panic!(
            "golden not found: {}\nRun with UPDATE_CANONICAL=1 to generate it.",
            path.display()
        )
    });
    ordered_sections(&text)
        .into_iter()
        .find(|(name, _)| name == query)
        .map(|(_, body)| body)
        .unwrap_or_else(|| {
            panic!(
                "{}: no `== {query}` section. A query enabled at this mode and absent from \
                 its golden is coverage claimed and not recorded; regenerate with \
                 PCK_UPDATE_SECTIONS=1 and a filter naming it.",
                path.display()
            )
        })
}

/// Verify one section against `body`, or write it, depending on the run.
pub(crate) fn assert_or_merge(
    path: &Path,
    dataset: &str,
    sf: &str,
    columns: &[&str],
    query: &str,
    body: &str,
) {
    // Every body ends with a newline, because a section read back always does: the
    // comparison would otherwise turn a caller's missing trailing byte into a moved section.
    let body = match body.ends_with('\n') {
        true => body.to_string(),
        false => format!("{body}\n"),
    };
    match regeneration() {
        Regeneration::No => assert_section(path, query, &body),
        mode => merge(path, dataset, sf, columns, query, &body, mode),
    }
}

/// Verify one section and never write, whatever the run was asked to regenerate. What the
/// device side uses: a device that can author its own golden proves nothing against it.
pub(crate) fn assert_section(path: &Path, query: &str, body: &str) {
    let canonical = section_of(path, query);
    assert!(
        canonical == body,
        "{}: `{query}` moved — {}",
        path.display(),
        line_difference(&canonical, body)
    );
}

/// Merge one section into the file under an advisory lock, and publish by rename.
///
/// The lock is on the file rather than in the process: libtest runs a binary's cases as
/// threads, so a `Mutex` would serialize those and nothing else — not `cargo nextest`, and
/// not two shells regenerating at once. The rename is for a crash mid-write, which must not
/// leave a truncated golden. The lock is on the directory, not the file: the rename
/// replaces the file's inode, so a lock on the file would stop serializing the moment
/// another writer published, and a writer holding it would merge into stale text (#213).
pub(crate) fn merge_section(
    path: &Path,
    declared: &[(String, Option<String>)],
    query: &str,
    body: &str,
    mode: Regeneration,
) {
    let dir = path.parent().expect("a golden directory");
    std::fs::create_dir_all(dir).expect("the directory");
    let lock = std::fs::File::open(dir)
        .unwrap_or_else(|e| panic!("cannot open {} to lock: {e}", dir.display()));
    lock.lock()
        .unwrap_or_else(|e| panic!("cannot lock {}: {e}", dir.display()));
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    };
    let merged = merged_text(&text, declared, query, body, mode);
    publish(path, &merged);
    // Explicit rather than left to the drop, so the unlock is ordered after the rename.
    let _ = lock.unlock();
}

/// Merge one `== <query> mode=<mode>` section into a file keyed by BOTH header fields, and
/// publish by rename under the same directory lock `merge_section` takes.
///
/// `gpu-result.txt`'s shape. One section per device cell, so a cycle that reran one cell
/// replaces that cell and no other; and the file is written in the registry's row order and
/// then the mode sequence, because the device cases run in whatever order libtest gives them
/// and a file ordered by that is a reordering to read on every pull home.
///
/// Its only caller outside this module's tests is the device corpus tier, which a rust-only
/// build does not compile.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn merge_mode_section(
    path: &Path,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    body: &str,
    cudf: &str,
) {
    let dir = path.parent().expect("a golden directory");
    std::fs::create_dir_all(dir).expect("the directory");
    let lock = std::fs::File::open(dir)
        .unwrap_or_else(|e| panic!("cannot open {} to lock: {e}", dir.display()));
    lock.lock()
        .unwrap_or_else(|e| panic!("cannot lock {}: {e}", dir.display()));
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => panic!("cannot read {}: {e}", path.display()),
    };
    publish(
        path,
        &merged_cells(&text, dataset, sf, query, mode, body, cudf),
    );
    // Explicit rather than left to the drop, so the unlock is ordered after the rename.
    let _ = lock.unlock();
}

/// The file as it will be written: the `cudf=` provenance line, then this cell's section
/// replaced or added, every other ENABLED cell's kept, a cell the registry no longer enables
/// dropped, and the whole sorted by the registry's row order and then the mode sequence.
///
/// Dropped by enablement and never by "what this run wrote": a filtered cycle
/// (`PCK_TEST_FILTER`) legitimately writes a subset of the enabled cells, so a writer that
/// pruned whatever it had not just written would destroy a correct file. Pruning at all is
/// what makes `every_enabled_device_cell_has_its_gpu_result_section_and_no_other`'s "regenerate"
/// true for a cell turned off, which nothing but a hand edit used to clear.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
fn merged_cells(
    text: &str,
    dataset: &str,
    sf: &str,
    query: &str,
    mode: &str,
    body: &str,
    cudf: &str,
) -> String {
    let header = format!("{query} mode={mode}");
    let rows: Vec<CsvRow> = registry::load_csv()
        .into_iter()
        .filter(|row| row.dataset == dataset && row.sf == declared_sf(dataset, sf))
        .collect();
    // Nothing is carried out of a file another cuDF recorded: the provenance line covers the
    // whole file, so keeping those sections would make the one line a lie about them.
    let carried = match gpu_result_cudf(text) == Some(cudf) {
        true => text,
        false => "",
    };
    let mut held: Vec<(String, String)> = ordered_sections(carried)
        .into_iter()
        .filter(|(name, _)| name == &header || enables_gpu_cell(&rows, name))
        .collect();
    match held.iter_mut().find(|(name, _)| *name == header) {
        Some(section) => section.1 = body.to_string(),
        None => held.push((header, body.to_string())),
    }
    let order: Vec<String> = rows.iter().map(|row| registry::stem(&row.query)).collect();
    let at = |name: &str| -> (usize, usize) {
        let (query, mode) = name.split_once(" mode=").unwrap_or((name, ""));
        (
            order
                .iter()
                .position(|row| row == query)
                .unwrap_or(order.len()),
            MODES
                .iter()
                .position(|m| m.name == mode)
                .unwrap_or(MODES.len()),
        )
    };
    held.sort_by_key(|(name, _)| at(name));
    let mut out = format!("cudf={cudf}\n");
    for (name, body) in &held {
        push_section(&mut out, name, body);
    }
    out
}

/// The sf a file's cells are declared at in the registry. The benchmark times a corpus
/// dataset's cells at its set's sf (`BENCHMARK_SETS`) and records its answers there. The registry
/// has no rows at that sf, so read there, every recorded answer would drop the others.
pub(crate) fn declared_sf<'a>(dataset: &str, sf: &'a str) -> &'a str {
    if !BENCHMARK_SETS
        .iter()
        .any(|&(name, at)| name == dataset && at == sf)
    {
        return sf;
    }
    CORPUS_DATASETS
        .iter()
        .find(|(name, _)| *name == dataset)
        .map(|(_, corpus_sf)| *corpus_sf)
        .unwrap_or_else(|| panic!("{dataset} is benchmarked and in no CORPUS_DATASETS entry"))
}

/// The row order a benchmark case's answer is recorded in: its line's. The line is the registry
/// row the benchmark's cell is declared at, sf1 for sf40 and sf10 (`declared_sf`). Its caller,
/// `corpus_benchmark`, is not built under rust-only; its test is.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
pub(crate) fn answer_order(dataset: &str, sf: &str, query: &str) -> RowOrder {
    let declared = declared_sf(dataset, sf);
    let row = registry::load_csv()
        .into_iter()
        .find(|row| {
            row.dataset == dataset && row.sf == declared && registry::stem(&row.query) == query
        })
        .unwrap_or_else(|| {
            panic!("{dataset}/{query}: no sf{declared} registry row to read its row order from")
        });
    line_row_order(&row.duckdb_oracle, &row.gpu_oracle)
}

/// Whether `rows` still enable the device cell a `<query> mode=<mode>` header names. `skip`
/// counts: the cell has a case, and that case writes its section.
#[cfg_attr(feature = "rust-only", allow(dead_code))]
fn enables_gpu_cell(rows: &[CsvRow], header: &str) -> bool {
    let Some((query, mode)) = header.split_once(" mode=") else {
        return false;
    };
    let Some(mode) = MODES.iter().find(|m| m.name == mode) else {
        return false;
    };
    let column = format!("gpu_{}", mode.ident());
    rows.iter().any(|row| {
        registry::stem(&row.query) == query
            && row
                .states
                .get(&column)
                .is_some_and(|state| matches!(state.as_str(), "enabled" | "skip"))
    })
}

/// Merge one section into a file whose skeleton is the registry's declared queries.
pub(crate) fn merge_declared(
    path: &Path,
    dataset: &str,
    sf: &str,
    columns: &[&str],
    query: &str,
    body: &str,
) {
    merge(path, dataset, sf, columns, query, body, regeneration());
}

fn merge(
    path: &Path,
    dataset: &str,
    sf: &str,
    columns: &[&str],
    query: &str,
    body: &str,
    mode: Regeneration,
) {
    let declared = declared_sections(dataset, sf, columns);
    merge_section(path, &declared, query, body, mode);
}

/// The file as it will be written: every declared query in declaration order, this one's
/// section replaced, and each of the others kept as it stands.
///
/// A query enabled at this mode and absent from both the file and this run is left out
/// rather than filled with a marker: a filtered run cannot produce it and has no standing
/// to say it is skipped, and the read path names it as missing, which is what a golden is
/// for. A disabled one always renders its marker, since that fact needs no run.
pub(crate) fn merged_text(
    text: &str,
    declared: &[(String, Option<String>)],
    query: &str,
    body: &str,
    mode: Regeneration,
) -> String {
    let mut held: Vec<(String, String)> = ordered_sections(text);
    match held.iter_mut().find(|(name, _)| name == query) {
        Some(section) => section.1 = body.to_string(),
        None => held.push((query.to_string(), body.to_string())),
    }
    let mut out = String::new();
    for (name, marker) in declared {
        match (marker, held.iter().find(|(held, _)| held == name)) {
            (Some(marker), _) => push_section(&mut out, name, marker),
            (None, Some((_, body))) => push_section(&mut out, name, body),
            (None, None) => continue,
        }
    }
    if mode == Regeneration::Sections {
        // Nothing the declarations do not account for is dropped: a filtered run has no
        // standing to say a section is stale.
        for (name, body) in &held {
            if !declared.iter().any(|(declared, _)| declared == name) {
                push_section(&mut out, name, body);
            }
        }
    }
    out
}

fn push_section(out: &mut String, name: &str, body: &str) {
    out.push_str(&format!("== {name}\n"));
    out.push_str(body);
    if !body.ends_with('\n') {
        out.push('\n');
    }
}

/// Every query that should have a section in this file, in the registry's row order, with
/// the marker for those whose cells are not enabled. The registry is the skeleton because
/// it is the one place that knows a query is declared and disabled — a disabled mode
/// submits no registration, so the inventory cannot say it.
///
/// `columns` is one column for a per-mode file and all five for the result golden, which
/// holds one entry per query across the modes: enabled anywhere is enabled there.
pub(crate) fn declared_sections(
    dataset: &str,
    sf: &str,
    columns: &[&str],
) -> Vec<(String, Option<String>)> {
    registry::load_csv()
        .into_iter()
        .filter(|row| row.dataset == dataset && row.sf == sf)
        .filter_map(|row| {
            let states: Vec<&str> = columns
                .iter()
                .map(|column| row.states.get(*column).map(String::as_str).unwrap_or("na"))
                .collect();
            if states
                .iter()
                .any(|state| matches!(*state, "enabled" | "skip"))
            {
                return Some((registry::stem(&row.query), None));
            }
            // The result golden spans the modes, so its marker cannot say "this mode" —
            // absent for one reason reading as absent for another is the whole thing these
            // markers exist to stop.
            let where_ = match columns.len() {
                1 => "at this mode",
                _ => "at any mode",
            };
            states.contains(&"disabled").then(|| {
                (
                    registry::stem(&row.query),
                    Some(format!("{SKIPPED}not enabled {where_}\n")),
                )
            })
        })
        .collect()
}

/// Write a sibling and rename onto the name, so a reader of the path sees the whole file or
/// the previous one and never a partial write. The sibling carries the process id: two
/// binaries reaching one path at the same time is what `canonical_root` records the same
/// surprise about.
fn publish(path: &Path, text: &str) {
    let staged = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut file = std::fs::File::create(&staged)
        .unwrap_or_else(|e| panic!("cannot stage {}: {e}", staged.display()));
    file.write_all(text.as_bytes())
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", staged.display()));
    file.sync_all()
        .unwrap_or_else(|e| panic!("cannot flush {}: {e}", staged.display()));
    std::fs::rename(&staged, path)
        .unwrap_or_else(|e| panic!("cannot publish {}: {e}", path.display()));
}
