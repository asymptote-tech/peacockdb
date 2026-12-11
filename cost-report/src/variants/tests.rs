//! The variants' goldens held to the written ones: bytes no more than 1.10 of the written plan's,
//! and an opt section for every written one. The checks read the committed goldens; each has a
//! planted case it must be red on.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{WRITTEN, golden_name};
use crate::{collect_cost_goldens, cost_sections, read_total_str};

const MARKER: &str = "skipped: ";

const DATASETS: [&str; 3] = ["tpch.sf1", "tpcds.sf1", "pbench.sf1"];

/// The content sections the `opt` `.cpu.txt` files hold over the three datasets. A task that
/// enables a cell raises it; none lowers it.
const OPT_SECTIONS_FLOOR: usize = 1047;

/// The kinds an opt cell writes per mode.
const OPT_KINDS: [&str; 3] = ["cpu", "cost", "decisions"];

fn committed(dataset: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../testdata/goldens")
        .join(dataset)
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect();
    names.sort();
    names
}

fn sections(path: &Path) -> Vec<(String, String)> {
    cost_sections(
        &std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
    )
}

/// Every section of every variant's `.cost.txt` in `dir` whose `peacockdb_cost` is above 1.10 of
/// the written section's, per query and mode. Markers are skipped; there is no exception list.
fn bytes_over(dir: &Path) -> Vec<String> {
    let mut found = Vec::new();
    for file in file_names(dir) {
        let Some(name) = golden_name(&file).filter(|n| n.kind == "cost" && n.variant != WRITTEN)
        else {
            continue;
        };
        let written: BTreeMap<String, String> =
            sections(&dir.join(format!("{}-mini.cost.txt", name.mode)))
                .into_iter()
                .collect();
        for (query, body) in sections(&dir.join(&file)) {
            if body.starts_with(MARKER) {
                continue;
            }
            let at = format!("{} {file} {query}", dir.display());
            let total = |text: &str| read_total_str(text, "peacockdb_cost=");
            match (
                total(&body),
                written.get(&query).and_then(|base| total(base)),
            ) {
                (Some(cost), Some(base)) if u128::from(cost) * 100 <= u128::from(base) * 110 => {}
                (Some(cost), Some(base)) => found.push(format!(
                    "{at}: peacockdb_cost={cost}, above 1.10 of the written {base}"
                )),
                _ => found.push(format!(
                    "{at}: no peacockdb_cost to compare, here or in the written file"
                )),
            }
        }
    }
    found
}

/// Where the `opt` files in `dir` differ from the written `.cpu.txt`'s sections and markers, and
/// how many content sections the `opt` `.cpu.txt` files hold.
fn coverage_gaps(dir: &Path) -> (Vec<String>, usize) {
    let (mut found, mut content) = (Vec::new(), 0);
    let names = file_names(dir);
    for file in &names {
        let Some(name) = golden_name(file).filter(|n| n.variant == "opt") else {
            continue;
        };
        if !names.contains(&format!("{}-mini.cpu.txt", name.mode)) {
            found.push(format!(
                "{} {file}: no written .cpu.txt beside it",
                dir.display()
            ));
        }
    }
    for file in &names {
        let Some(name) = golden_name(file).filter(|n| n.variant == WRITTEN && n.kind == "cpu")
        else {
            continue;
        };
        let marked = |sections: Vec<(String, String)>| -> Vec<(String, bool)> {
            sections
                .into_iter()
                .map(|(query, body)| (query, body.starts_with(MARKER)))
                .collect()
        };
        let written = marked(sections(&dir.join(file)));
        for kind in OPT_KINDS {
            let opt_file = format!("{}-mini.opt.{kind}.txt", name.mode);
            let at = format!("{} {opt_file}", dir.display());
            if !names.contains(&opt_file) {
                found.push(format!("{at}: missing beside {file}"));
                continue;
            }
            let opt = marked(sections(&dir.join(&opt_file)));
            if kind == "cpu" {
                content += opt.iter().filter(|(_, marker)| !marker).count();
            }
            let held: BTreeMap<&str, bool> = opt.iter().map(|(q, m)| (q.as_str(), *m)).collect();
            let wanted: BTreeMap<&str, bool> =
                written.iter().map(|(q, m)| (q.as_str(), *m)).collect();
            for (query, marker) in &wanted {
                match held.get(query) {
                    None => found.push(format!("{at} {query}: missing")),
                    Some(true) if !marker => found.push(format!(
                        "{at} {query}: a marker where the written cell is enabled"
                    )),
                    Some(false) if *marker => found.push(format!(
                        "{at} {query}: a section where the written cell is not enabled"
                    )),
                    Some(_) => {}
                }
            }
            for query in held.keys().filter(|q| !wanted.contains_key(*q)) {
                found.push(format!("{at} {query}: no such section in {file}"));
            }
            if held == wanted && opt != written {
                found.push(format!("{at}: its sections are out of {file}'s order"));
            }
        }
    }
    (found, content)
}

/// A directory of goldens under the system temp dir, empty but for `files`.
fn planted(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "cost-report-variants-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temp dir");
    for (file, text) in files {
        std::fs::write(dir.join(file), text).expect("a planted golden");
    }
    dir
}

fn cost(total: u64) -> String {
    format!("storage_read_bytes=1\npeacockdb_cost={total} # GpuLoadParquet\n")
}

#[test]
fn a_golden_name_reads_mode_variant_and_kind() {
    let read = |file| golden_name(file).map(|n| (n.mode, n.variant, n.kind));
    assert_eq!(
        read("tp1-single-mini.cost.txt"),
        Some(("tp1-single", WRITTEN, "cost"))
    );
    assert_eq!(
        read("tp4-sized-mini.opt.decisions.txt"),
        Some(("tp4-sized", "opt", "decisions"))
    );
    assert_eq!(
        read("tp1-single-mini.order-on.cpu.txt"),
        Some(("tp1-single", "order-on", "cpu"))
    );
    assert_eq!(read("mini.result.txt"), None);
    assert_eq!(read("q1.duckdb_cost.txt"), None);
}

#[test]
fn every_variant_costs_at_most_1_10_of_the_written_plan() {
    let found: Vec<String> = DATASETS
        .iter()
        .flat_map(|d| bytes_over(&committed(d)))
        .collect();
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn a_variant_section_at_1_11_of_the_written_is_red_and_one_at_1_10_is_not() {
    let written = format!(
        "== q1\n{}== q2\n{}== q3\nskipped: not enabled at this mode\n",
        cost(1000),
        cost(100)
    );
    for variant in ["opt", "order-on"] {
        let over = format!(
            "== q1\n{}== q2\n{}== q3\nskipped: not enabled at this mode\n",
            cost(1100),
            cost(111)
        );
        let dir = planted(
            &format!("bytes-{variant}"),
            &[
                ("tp1-single-mini.cost.txt", written.as_str()),
                (
                    &format!("tp1-single-mini.{variant}.cost.txt"),
                    over.as_str(),
                ),
            ],
        );
        let found = bytes_over(&dir);
        assert_eq!(found.len(), 1, "{variant}: {found:?}");
        assert!(
            found[0].contains(" q2: peacockdb_cost=111, above 1.10 of the written 100"),
            "{found:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn every_opt_file_has_the_written_sections_and_markers() {
    let (mut found, mut content) = (Vec::new(), 0);
    for dataset in DATASETS {
        let (gaps, sections) = coverage_gaps(&committed(dataset));
        found.extend(gaps);
        content += sections;
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert!(
        content >= OPT_SECTIONS_FLOOR,
        "the opt files hold {content} content sections, below the floor of {OPT_SECTIONS_FLOOR}"
    );
}

/// The planted `opt` files for one mode: the written `.cpu.txt` is q1 and q2 enabled, q3 not.
fn coverage_case(name: &str, opt_cpu: &str) -> Vec<String> {
    let written = "== q1\nnode\n== q2\nnode\n== q3\nskipped: not enabled at this mode\n";
    let dir = planted(
        name,
        &[
            ("tp1-single-mini.cpu.txt", written),
            ("tp1-single-mini.opt.cpu.txt", opt_cpu),
            ("tp1-single-mini.opt.cost.txt", written),
            ("tp1-single-mini.opt.decisions.txt", written),
        ],
    );
    let (found, _) = coverage_gaps(&dir);
    let _ = std::fs::remove_dir_all(&dir);
    found
}

#[test]
fn an_opt_file_as_its_written_one_is_covered() {
    let found = coverage_case(
        "covered",
        "== q1\nx\n== q2\ny\n== q3\nskipped: not enabled at this mode\n",
    );
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn an_opt_file_missing_a_section_is_red() {
    let found = coverage_case(
        "missing",
        "== q1\nx\n== q3\nskipped: not enabled at this mode\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].ends_with("tp1-single-mini.opt.cpu.txt q2: missing"),
        "{found:?}"
    );
}

#[test]
fn a_marker_where_the_written_cell_is_enabled_is_red() {
    let found = coverage_case(
        "marker",
        "== q1\nx\n== q2\nskipped: not enabled at this mode\n== q3\nskipped: not enabled at this mode\n",
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0].ends_with("q2: a marker where the written cell is enabled"),
        "{found:?}"
    );
}

/// The gate judges a base against a head per file it reads, so a variant's `.cost.txt`, which an
/// enabling task moves whole, is left to the bytes check above.
#[test]
fn the_regression_gate_reads_no_variants_cost() {
    let root = planted("gate", &[]);
    let dir = root.join("goldens/tpch.sf1");
    std::fs::create_dir_all(&dir).expect("a temp dir");
    std::fs::write(
        dir.join("tp1-single-mini.cost.txt"),
        format!("== q1\n{}", cost(10)),
    )
    .expect("written");
    std::fs::write(
        dir.join("tp1-single-mini.opt.cost.txt"),
        format!("== q1\n{}", cost(10)),
    )
    .expect("opt");
    let read: Vec<PathBuf> = collect_cost_goldens(&root)
        .into_iter()
        .map(|entry| entry.path)
        .collect();
    assert_eq!(read, vec![dir.join("tp1-single-mini.cost.txt")]);
    let _ = std::fs::remove_dir_all(&root);
}
