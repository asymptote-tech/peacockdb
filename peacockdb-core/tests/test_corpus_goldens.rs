//! What proves the corpus infra, since every way it fails is quiet: a dropped section, a
//! filtered regeneration that deletes coverage, a marker a reader cannot tell from an absence.
//! Each has a deterministic case here, built from strings and temporary files.
//!
//! The second half reads the committed goldens back against their own redundancy: a file that
//! contradicts itself is one the renderer got wrong, and there is no other oracle.
//!
//! The benchmark tree read back is `benchmark`, one section's checks `benchmark_checks`, each
//! device tree against its case list `benchmark_lists`, the calibration record's format
//! `benchmark_record`, and what a run writes when a case fails or runs again `benchmark_run`.

// A test target's child modules resolve against tests/ itself, and a file there would be
// another target. The path keeps it under a directory named for this one.
#[path = "test_corpus_goldens/benchmark.rs"]
mod benchmark;
#[path = "test_corpus_goldens/benchmark_checks.rs"]
mod benchmark_checks;
#[path = "test_corpus_goldens/benchmark_lists.rs"]
mod benchmark_lists;
#[path = "test_corpus_goldens/benchmark_record.rs"]
mod benchmark_record;
#[path = "test_corpus_goldens/benchmark_run.rs"]
mod benchmark_run;

use std::path::{Path, PathBuf};

use peacockdb_core::test_support::{
    CORPUS_DATASETS, MODES, Regeneration, SKIPPED, VARIANTS, WRITTEN, assert_section, cost_golden,
    cpu_golden, fingerprint_of, knobs_are_off, load_csv, merge_section, merged_text, mode_named,
    ordered_sections, parse_node_line, parse_run_section, result_golden, section_holds_rows, stem,
    variant_golden,
};

// --- the write path ------------------------------------------------------------

/// A skeleton as `declared_sections` builds one: `None` where a run writes the section,
/// the marker where the declaration says it is not enabled.
fn skeleton(entries: &[(&str, bool)]) -> Vec<(String, Option<String>)> {
    entries
        .iter()
        .map(|(query, enabled)| {
            (
                query.to_string(),
                (!enabled).then(|| format!("{SKIPPED}not enabled at this mode\n")),
            )
        })
        .collect()
}

fn scratch(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("peacock-corpus-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// Two writers, forced rather than raced: the second merges with the first's section
/// already on disk, which is what the lock guarantees can be the only ordering.
#[test]
fn two_writers_at_the_merge_keep_both_sections() {
    let path = scratch("both");
    let declared = skeleton(&[("q1", true), ("q2", true)]);
    merge_section(&path, &declared, "q1", "one\n", Regeneration::Whole);
    merge_section(&path, &declared, "q2", "two\n", Regeneration::Whole);
    assert_eq!(
        std::fs::read_to_string(&path).expect("the file"),
        "== q1\none\n== q2\ntwo\n"
    );
}

/// The same pair with the lock's guarantee removed — a writer that read the file before the
/// other wrote, and published afterwards. Its section is the only one left. This is what the
/// lock buys, stated as the outcome it prevents rather than as a mechanism nobody checks.
#[test]
fn a_writer_that_read_before_the_other_wrote_loses_that_section() {
    let path = scratch("lost");
    let declared = skeleton(&[("q1", true), ("q2", true)]);
    // What a writer holding no lock would have read: the file before q2 arrived.
    let read_first = String::new();
    merge_section(&path, &declared, "q2", "two\n", Regeneration::Whole);
    let published = merged_text(&read_first, &declared, "q1", "one\n", Regeneration::Whole);
    std::fs::write(&path, &published).expect("the write that loses it");
    assert_eq!(
        std::fs::read_to_string(&path).expect("the file"),
        "== q1\none\n",
        "q2's section survived a write that could not have seen it"
    );
}

/// And the lock is what makes that ordering impossible: a second handle cannot take it
/// while the first holds it. Asserted with `try_lock` rather than by racing two threads —
/// two threads that merely start together prove nothing on a fast machine.
#[test]
fn the_lock_excludes_a_second_writer_of_the_same_file() {
    let path = scratch("exclusive");
    std::fs::write(&path, "").expect("the file");
    let held = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&path)
        .expect("open");
    held.lock().expect("the lock");
    let other = std::fs::File::options()
        .read(true)
        .write(true)
        .open(&path)
        .expect("open again");
    assert!(
        other.try_lock().is_err(),
        "a second writer took the lock while the first held it"
    );
    held.unlock().expect("unlock");
    assert!(
        other.try_lock().is_ok(),
        "and could not take it once the first let go"
    );
}

/// A filtered regeneration rewrites its own section and leaves every other byte alone,
/// including sections for queries no declaration accounts for — a filtered run has no
/// standing to call one stale.
#[test]
fn a_filtered_regeneration_leaves_every_other_byte_identical() {
    let before = "== q1\none\n== q2\ntwo\n== q9\nnine\n";
    let declared = skeleton(&[("q1", true), ("q2", true)]);
    let after = merged_text(before, &declared, "q1", "ONE\n", Regeneration::Sections);
    assert_eq!(after, "== q1\nONE\n== q2\ntwo\n== q9\nnine\n");
}

/// A whole-file regeneration is the one that may drop a section, and only one no
/// declaration accounts for.
#[test]
fn a_whole_regeneration_drops_only_what_no_declaration_accounts_for() {
    let before = "== q1\none\n== q2\ntwo\n== q9\nnine\n";
    let declared = skeleton(&[("q1", true), ("q2", true)]);
    let after = merged_text(before, &declared, "q1", "ONE\n", Regeneration::Whole);
    assert_eq!(after, "== q1\nONE\n== q2\ntwo\n");
}

/// A query enabled at this mode and absent from both the file and the run is left OUT, not
/// filled with a marker. The two absences are different facts: this run did not produce it,
/// which is not the same as the declaration saying it never runs here.
#[test]
fn a_section_the_run_did_not_produce_is_absent_rather_than_skipped() {
    let declared = skeleton(&[("q1", true), ("q2", true)]);
    let after = merged_text("", &declared, "q1", "one\n", Regeneration::Sections);
    assert_eq!(after, "== q1\none\n", "q2 was invented as skipped");
}

/// And the marker round-trips: a query whose bit is clear carries one, and clearing a bit
/// that was set turns a real section into a marker rather than deleting it.
#[test]
fn a_cleared_bit_turns_a_real_section_into_a_marker() {
    let both = skeleton(&[("q1", true), ("q2", true)]);
    let written = merged_text("", &both, "q2", "two\n", Regeneration::Whole);
    assert_eq!(written, "== q2\ntwo\n");

    let cleared = skeleton(&[("q1", true), ("q2", false)]);
    let after = merged_text(&written, &cleared, "q1", "one\n", Regeneration::Whole);
    assert_eq!(
        after,
        format!("== q1\none\n== q2\n{SKIPPED}not enabled at this mode\n"),
        "q2 was deleted rather than marked"
    );
}

/// The over-cap result keeps its section, holds its fingerprint, and names who wrote it —
/// in that order.
///
/// Several sites read a section's FIRST line as "does this hold rows", `corpus_gpu` among
/// them, so a mode line ahead of the fingerprint would let a `golden(…)` device case
/// compare against nothing. The body is built from the writer's own ingredients rather than
/// hand-formatted, which is what leaves that ordering asserted here and not in a twin.
#[test]
fn an_over_cap_result_is_a_fingerprint_and_not_a_deletion() {
    let declared = skeleton(&[("q1", true)]);
    let mode = mode_named("tp4_sized");
    let body = format!("{}mode={}\n", fingerprint_of(&[]), mode.name);
    let after = merged_text("", &declared, "q1", &body, Regeneration::Whole);
    assert_eq!(after, format!("== q1\n{body}"));
    let (_, held) = ordered_sections(&after).remove(0);
    assert!(
        !section_holds_rows(&held),
        "a reader takes this for a run and compares against nothing: {held}"
    );
    assert_eq!(
        held.lines().next_back(),
        Some(format!("mode={}", mode.name).as_str()),
        "the fingerprint must name its author on the LAST line: {held}"
    );
}

// --- the committed goldens, against their own redundancy ------------------------

/// Every variant's `.cpu.txt` at every mode, each with the mode and, past the written plan's, the
/// variant that the checks below name it by.
fn corpus_files() -> Vec<(String, String, String, PathBuf)> {
    let mut files = Vec::new();
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            for variant in &VARIANTS {
                files.push((
                    dataset.to_string(),
                    sf.to_string(),
                    at_variant(mode.name, variant.name),
                    variant_golden(dataset, sf, mode.name, variant.name, "cpu"),
                ));
            }
        }
    }
    files
}

fn at_variant(mode: &str, variant: &str) -> String {
    match variant {
        WRITTEN => mode.to_string(),
        _ => format!("{mode} {variant}"),
    }
}

/// The checks over the cpu goldens read every variant's file, not the written one alone: a rule
/// turned on moves its variant's file away from the written one, and only these hold it then.
#[test]
fn the_checks_read_every_variants_cpu_golden() {
    let files = corpus_files();
    assert_eq!(
        files.len(),
        CORPUS_DATASETS.len() * MODES.len() * VARIANTS.len()
    );
    for (_, _, at, path) in &files {
        assert!(path.is_file(), "{at}: {} is missing", path.display());
    }
    assert!(
        files
            .iter()
            .any(|(_, _, _, path)| path.to_string_lossy().contains(".opt.cpu.txt"))
    );
}

fn sections_with_content(path: &Path) -> Vec<(String, String)> {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    ordered_sections(&text)
        .into_iter()
        .filter(|(_, body)| !body.starts_with(SKIPPED))
        .collect()
}

/// Every node's totals are the sums of its own per-batch lists, and the lane count of those
/// lists is the `lanes=N` the node declares.
#[test]
fn a_nodes_totals_are_the_sums_of_its_batches() {
    for (_, _, mode, path) in corpus_files() {
        for (query, body) in sections_with_content(&path) {
            let (_, nodes) = parse_run_section(&body);
            for node in &nodes {
                let at = format!("{mode} {query} {}", node.line.name);
                assert_eq!(
                    node.line.count("output_rows"),
                    Some(node.batch_rows.iter().flatten().sum()),
                    "{at}: output_rows is not the sum of batch_rows"
                );
                assert_eq!(
                    node.line.count("output_bytes"),
                    Some(node.batch_bytes.iter().flatten().sum()),
                    "{at}: output_bytes is not the sum of batch_bytes"
                );
                assert_eq!(
                    node.batch_rows.len(),
                    node.batch_bytes.len(),
                    "{at}: the two lists span different lanes"
                );
                // A node that declares no layout — the unload — declares no lane count
                // either, and its one lane is the list's own.
                if let Some(lanes) = node.line.count("lanes") {
                    assert_eq!(
                        node.batch_rows.len() as u64,
                        lanes,
                        "{at}: {} lanes of batches against lanes={lanes}",
                        node.batch_rows.len()
                    );
                }
            }
        }
    }
}

/// The conservation law over the file: what a node consumed from a child, plus what that
/// child abandoned, is what the child emitted — per the child's own lane, which is why
/// `in_rows` is indexed by it.
#[test]
fn every_row_a_node_emitted_was_consumed_or_abandoned() {
    let mut checked = 0;
    for (_, _, mode, path) in corpus_files() {
        for (query, body) in sections_with_content(&path) {
            let (_, nodes) = parse_run_section(&body);
            for node in &nodes {
                assert_eq!(
                    node.in_rows.len(),
                    node.children.len(),
                    "{mode} {query} {}: in_rows spans {} children and the node has {}",
                    node.line.name,
                    node.in_rows.len(),
                    node.children.len()
                );
                for (slot, child) in node.children.iter().enumerate() {
                    let child = &nodes[*child];
                    for (lane, emitted) in child.batch_rows.iter().enumerate() {
                        let consumed = node.in_rows[slot][lane];
                        let abandoned = child.abandoned.get(lane).copied().unwrap_or(0);
                        assert_eq!(
                            consumed + abandoned,
                            emitted.iter().sum::<u64>(),
                            "{mode} {query} {} lane {lane}: against {}",
                            node.line.name,
                            child.line.name
                        );
                        checked += 1;
                    }
                }
            }
        }
    }
    assert!(checked > 0, "the law was asserted over nothing");
}

/// A loader emits one batch per entry of its own lane's mapping, and a prefix of it where
/// the run stopped early: the scheduler stops where it is, so one run can have lane 0
/// complete and lane 1 short. Compared per lane rather than over the flattened shape, which
/// is what the nesting was chosen for.
#[test]
fn a_loaders_batches_line_up_with_the_row_groups_that_made_them() {
    for (_, _, mode, path) in corpus_files() {
        for (query, body) in sections_with_content(&path) {
            loaders_line_up(&format!("{mode} {query}"), &body);
        }
    }
}

/// One section's loaders against the mapping each read: the executed one where the figure
/// line prints it, else the planned `partition_groups` of the node line.
fn loaders_line_up(at: &str, body: &str) {
    let (marker, nodes) = parse_run_section(body);
    for node in &nodes {
        let Some(groups) = node.line.field("partition_groups") else {
            continue;
        };
        let planned: Vec<usize> = match &node.executed_groups {
            Some(executed) => executed.iter().map(Vec::len).collect(),
            None => lane_batch_counts(groups),
        };
        let at = format!("{at} {}", node.line.name);
        assert_eq!(
            node.batch_rows.len(),
            planned.len(),
            "{at}: the mapping and the batches span different lanes"
        );
        for (lane, count) in planned.iter().enumerate() {
            let emitted = node.batch_rows[lane].len();
            match marker == "none" {
                true => assert_eq!(
                    emitted, *count,
                    "{at} lane {lane}: {emitted} batches against {count} in the mapping"
                ),
                false => assert!(
                    emitted <= *count,
                    "{at} lane {lane}: {emitted} batches, more than the {count} planned"
                ),
            }
        }
    }
}

/// A pruned load read two batches where its node line plans three.
const PRUNED_SECTION: &str = "\
early_exit=none
GpuUnload: output_rows=6, output_bytes=48
  in_rows=[[6]] batch_rows=[[3,3]] batch_bytes=[[24,24]]
  GpuLoadParquet: table=a, projections=[a@0], partition_groups=[[[0],[1]],[[2]]], lanes=2, \
batches=multiple, output_rows=6, output_bytes=48
    in_rows=[] batch_rows=[[3,3],[]] batch_bytes=[[24,24],[]] executed_groups=[[[0],[1]],[]]
";

#[test]
fn a_pruned_loader_lines_up_with_its_executed_mapping() {
    loaders_line_up("made-up", PRUNED_SECTION);
}

#[test]
#[should_panic(expected = "lane 1: 0 batches against 1")]
fn a_pruned_loader_read_against_its_planned_mapping_does_not_line_up() {
    loaders_line_up(
        "made-up",
        &PRUNED_SECTION.replace(" executed_groups=[[[0],[1]],[]]", ""),
    );
}

/// How many batches each lane of `partition_groups=[[[0,1],[2]],[[3]]]` plans: the count of
/// second-level lists, per first-level one.
fn lane_batch_counts(groups: &str) -> Vec<usize> {
    let inner = groups
        .strip_prefix('[')
        .and_then(|text| text.strip_suffix(']'))
        .unwrap_or_else(|| panic!("not a mapping: {groups}"));
    let mut lanes = Vec::new();
    let mut depth = 0usize;
    let mut batches = 0usize;
    for c in inner.chars() {
        match c {
            '[' => {
                depth += 1;
                if depth == 2 {
                    batches += 1;
                }
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    lanes.push(batches);
                    batches = 0;
                }
            }
            _ => {}
        }
    }
    lanes
}

/// The root's `out_rows` against the row count in `.result.txt` — the one check in the file
/// with an external oracle behind it, since that result was compared to DataFusion. Only
/// the mode that authored the section can be held to it: where the SQL does not fix the row
/// set, another mode's answer is not the same answer.
#[test]
fn the_root_emitted_the_rows_the_result_golden_holds() {
    let mut checked = 0;
    for &(dataset, sf) in CORPUS_DATASETS {
        let results =
            std::fs::read_to_string(result_golden(dataset, sf)).expect("the result golden");
        for (query, result) in ordered_sections(&results) {
            // A marker and the fingerprint over the cap both stand in for the rows rather
            // than holding them, so neither has a row count to compare.
            if !section_holds_rows(&result) {
                continue;
            }
            let mode = result
                .lines()
                .next()
                .and_then(|line| line.strip_prefix("mode="))
                .expect("a result section names the mode that wrote it")
                .to_string();
            for variant in &VARIANTS {
                let at = at_variant(&mode, variant.name);
                let path = variant_golden(dataset, sf, &mode, variant.name, "cpu");
                let body = sections_with_content(&path)
                    .into_iter()
                    .find(|(name, _)| *name == query)
                    .map(|(_, body)| body)
                    .unwrap_or_else(|| {
                        panic!("{at}: no run for {query}, which authored its result")
                    });
                let (_, nodes) = parse_run_section(&body);
                assert_eq!(
                    nodes[0].line.count("output_rows"),
                    Some(rendered_rows(&result) as u64),
                    "{dataset}/{query} at {at}: the root's rows and the result's disagree"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "no result section was checked");
}

/// Data rows in a rendered result: the bordered table's `|` lines, less its header.
fn rendered_rows(result: &str) -> usize {
    result
        .lines()
        .filter(|line| line.starts_with('|'))
        .count()
        .saturating_sub(1)
}

/// Every cost section is derived from a `.cpu.txt` section that exists, and a skipped query
/// is skipped in both, a variant's `.cost.txt` against its own `.cpu.txt`. The two files are
/// written by different calls, so nothing else holds them to the same set of queries.
#[test]
fn the_cost_golden_holds_the_same_queries_as_its_cpu_golden() {
    let read = |path: PathBuf| {
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            for variant in &VARIANTS {
                let cpu = read(variant_golden(dataset, sf, mode.name, variant.name, "cpu"));
                let cost = read(variant_golden(dataset, sf, mode.name, variant.name, "cost"));
                let names = |text: &str| -> Vec<(String, bool)> {
                    ordered_sections(text)
                        .into_iter()
                        .map(|(name, body)| (name, body.starts_with(SKIPPED)))
                        .collect()
                };
                assert_eq!(
                    names(&cpu),
                    names(&cost),
                    "{dataset} {}: the two goldens disagree about which queries ran",
                    at_variant(mode.name, variant.name)
                );
            }
        }
    }
}

/// While every `opt` knob is off an opt cell plans the written tree, so each of its files is the
/// written one section for section, the decision log aside since the written cell keeps none. The
/// first task that turns a knob on ends this, and the bytes rule holds the files from then on.
#[test]
fn every_opt_file_is_its_written_one_while_the_opt_knobs_are_off() {
    if !knobs_are_off("opt") {
        return;
    }
    let read = |path: &Path| {
        let text =
            std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        ordered_sections(&text)
    };
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            for (kind, written) in [
                ("cpu", cpu_golden(dataset, sf, mode.name)),
                ("cost", cost_golden(dataset, sf, mode.name)),
            ] {
                let opt = variant_golden(dataset, sf, mode.name, "opt", kind);
                let (written, opt) = (read(&written), read(&opt));
                let names = |sections: &[(String, String)]| -> Vec<String> {
                    sections.iter().map(|(name, _)| name.clone()).collect()
                };
                assert_eq!(
                    names(&opt),
                    names(&written),
                    "{dataset} {} {kind}: the opt file holds other sections than the written one",
                    mode.name
                );
                for ((query, opt), (_, written)) in opt.iter().zip(&written) {
                    assert_eq!(
                        opt, written,
                        "{dataset} {} {kind} {query}: the opt section differs from the written \
                         one with every opt knob off",
                        mode.name
                    );
                }
            }
        }
    }
}

/// Every node line in every corpus golden parses, and carries the fields the arithmetic
/// above reads. A section that stopped parsing would make each of those checks pass over
/// nothing, which is the failure a count assertion cannot see from inside one test.
#[test]
fn every_node_line_in_every_corpus_golden_parses() {
    let mut nodes = 0;
    for (_, _, mode, path) in corpus_files() {
        for (query, body) in sections_with_content(&path) {
            let (_, parsed) = parse_run_section(&body);
            assert!(!parsed.is_empty(), "{mode} {query}: no nodes");
            for node in &parsed {
                let at = format!("{mode} {query} {}", node.line.name);
                assert!(
                    node.line.count("output_rows").is_some(),
                    "{at}: no output_rows"
                );
                assert!(
                    node.line.count("output_bytes").is_some(),
                    "{at}: no output_bytes"
                );
                nodes += 1;
            }
            // Every line is either a node or a per-batch line under one, so the count of
            // node lines is half the section's non-blank lines less the marker.
            let lines = body.lines().filter(|line| !line.trim().is_empty()).count();
            assert_eq!(
                parsed.len() * 2 + 1,
                lines,
                "{mode} {query}: {lines} lines against {} nodes",
                parsed.len()
            );
        }
    }
    assert!(nodes > 100, "only {nodes} nodes were read back");
}

/// The tree the parser rebuilds is the tree the indentation draws: every node but the root
/// has exactly one parent, and the root is the only node at depth zero.
#[test]
fn the_parsed_tree_is_the_one_the_indentation_draws() {
    for (_, _, mode, path) in corpus_files() {
        for (query, body) in sections_with_content(&path) {
            let (_, nodes) = parse_run_section(&body);
            let mut parents = vec![0usize; nodes.len()];
            for node in &nodes {
                for child in &node.children {
                    parents[*child] += 1;
                }
            }
            assert_eq!(parents[0], 0, "{mode} {query}: the root has a parent");
            assert!(
                parents[1..].iter().all(|count| *count == 1),
                "{mode} {query}: a node has {:?} parents",
                parents
            );
            assert_eq!(
                nodes[0].line.depth, 0,
                "{mode} {query}: the root is indented"
            );
            assert_eq!(
                nodes.iter().filter(|node| node.line.depth == 0).count(),
                1,
                "{mode} {query}: more than one node at depth zero"
            );
        }
    }
}

/// A section a reader takes for a run is one, and a marker is not: the two are told apart by
/// the prefix rather than by whether the parse happens to fail.
#[test]
fn a_marker_is_never_read_as_a_run() {
    let mut markers = 0;
    for (_, _, mode, path) in corpus_files() {
        let text = std::fs::read_to_string(&path).expect("a golden");
        for (query, body) in ordered_sections(&text) {
            if !body.starts_with(SKIPPED) {
                continue;
            }
            assert_eq!(
                body.lines().count(),
                1,
                "{mode} {query}: a marker is one line"
            );
            assert!(
                parse_node_line(body.lines().next().expect("the line")).is_none(),
                "{mode} {query}: a marker reads as a node line"
            );
            markers += 1;
        }
    }
    assert!(markers > 0, "no marker was checked, so nothing here ran");
}

/// The third leg of the three that have to agree. The registry is held to the macro by each
/// binary's inventory check, and the goldens are written FROM the registry — but nothing
/// read them back against it, so a hand-edited section or a stale file agreed with nobody
/// and went green.
///
/// Every enabled cell means a section carrying content; every disabled one means a marker.
/// The converse matters as much: a disabled cell whose section is full is coverage nobody
/// is reading.
#[test]
fn every_enabled_cell_has_a_section_with_content_and_every_disabled_one_a_marker() {
    let rows = load_csv();
    let mut wrong: Vec<String> = Vec::new();
    let mut checked = 0;
    for &(dataset, sf) in CORPUS_DATASETS {
        for (mode, variant) in MODES
            .iter()
            .flat_map(|mode| VARIANTS.iter().map(move |v| (mode, v)))
        {
            let column = format!("cpu_{}", mode.ident());
            let text = std::fs::read_to_string(variant_golden(
                dataset,
                sf,
                mode.name,
                variant.name,
                "cpu",
            ))
            .expect("the mode's golden");
            let sections: std::collections::BTreeMap<String, String> =
                ordered_sections(&text).into_iter().collect();
            for row in rows.iter().filter(|r| r.dataset == dataset && r.sf == sf) {
                let state = row.states.get(&column).map(String::as_str).unwrap_or("na");
                let held = sections.get(&stem(&row.query));
                let at = format!(
                    "{dataset} {} {}",
                    at_variant(mode.name, variant.name),
                    stem(&row.query)
                );
                match (state, held) {
                    ("enabled", None) => wrong.push(format!("{at}: enabled and has no section")),
                    ("enabled", Some(body)) if body.starts_with(SKIPPED) => {
                        wrong.push(format!("{at}: enabled and its section is a marker"))
                    }
                    ("disabled", None) => wrong.push(format!("{at}: disabled and has no section")),
                    ("disabled", Some(body)) if !body.starts_with(SKIPPED) => wrong.push(format!(
                        "{at}: disabled and its section holds a run — coverage \
                                       nobody is reading"
                    )),
                    ("na", Some(_)) => wrong.push(format!("{at}: not declared and has a section")),
                    _ => {}
                }
                checked += 1;
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert!(checked > 500, "only {checked} cells were checked");
}

/// Every section's `mode=` is the mode that would author it today.
///
/// The author is the LAST mode a query declares, so a cut removing trailing modes moves the
/// authorship — and a section written by the old author is correct-looking, current and stale. The
/// absent case is caught by the two tests that read the section; this is the present one, which
/// nothing else looks at.
///
/// Read off `ordered_sections` rather than `sections_with_content`, and discriminating on a `mode=`
/// line being PRESENT rather than on the rows being there: an over-cap section names its author
/// under a fingerprint, and it is the section this guard most needs to see.
#[test]
fn every_result_section_names_the_mode_that_would_author_it_now() {
    let rows = load_csv();
    let mut compared = 0;
    let mut markers = 0;
    for &(dataset, sf) in CORPUS_DATASETS {
        let path = result_golden(dataset, sf);
        let text = std::fs::read_to_string(&path).expect("the result golden");
        for (query, body) in ordered_sections(&text) {
            let Some(wrote) = body.lines().find_map(|l| l.strip_prefix("mode=")) else {
                markers += 1;
                continue;
            };
            let row = rows
                .iter()
                .find(|r| r.dataset == dataset && r.sf == sf && stem(&r.query) == query)
                .unwrap_or_else(|| panic!("{dataset}/{query}: a section with no registry row"));
            // `enabled | skip` is the pair `declared_sections` uses to decide a query has a
            // section at all, so counting only `enabled` would disagree with the writer about
            // who the author is — and disagree on the rarest cells.
            let author = MODES.iter().rev().find(|mode| {
                let column = format!("cpu_{}", mode.ident());
                row.states
                    .get(&column)
                    .is_some_and(|s| s == "enabled" || s == "skip")
            });
            assert_eq!(
                Some(wrote),
                author.map(|mode| mode.name),
                "{dataset}/{query}: the section says {wrote} and the last mode it declares is {}",
                author.map(|mode| mode.name).unwrap_or("none")
            );
            compared += 1;
        }
    }
    // The exact count, derived rather than floored: every row with an authority has a
    // section carrying that mode, so the two numbers are the same set counted twice. A
    // floor of one passes on the day all but one stop being compared, which is the failure
    // a guard over a whole corpus is most likely to have.
    let expected = rows
        .iter()
        .filter(|r| {
            CORPUS_DATASETS
                .iter()
                .any(|(d, s)| *d == r.dataset && *s == r.sf)
        })
        .filter(|r| {
            MODES.iter().any(|mode| {
                let column = format!("cpu_{}", mode.ident());
                r.states
                    .get(&column)
                    .is_some_and(|s| s == "enabled" || s == "skip")
            })
        })
        .count();
    println!("compared {compared} sections, {markers} markers");
    assert_eq!(
        compared, expected,
        "every row with an authority has one section naming it"
    );
}

/// The one golden whose key carries no mode names the mode that wrote it, and that mode has
/// to be the authority: the LAST the query declares, in the fixed sequence. A section
/// written by any other mode is one a filtered regeneration re-authored from a run that was
/// not entitled to, which is the failure the authority rule exists to prevent — and the
/// body's own line would say so while nobody read it.
#[test]
fn each_result_section_was_written_by_the_mode_entitled_to_write_it() {
    let rows = load_csv();
    for &(dataset, sf) in CORPUS_DATASETS {
        let text = std::fs::read_to_string(result_golden(dataset, sf)).expect("the result golden");
        for (query, body) in ordered_sections(&text) {
            let row = rows
                .iter()
                .find(|r| r.dataset == dataset && r.sf == sf && stem(&r.query) == query)
                .unwrap_or_else(|| panic!("{dataset}/{query}: a section with no registry row"));
            let entitled = MODES.iter().rev().find(|mode| {
                let column = format!("cpu_{}", mode.ident());
                row.states.get(&column).map(String::as_str) == Some("enabled")
            });
            // An enabled query's section names its author whether it holds the rows or
            // the fingerprint an over-cap answer leaves, so the author line is what the two
            // cases are told apart by — not the `skipped:` prefix, which only a query no
            // mode enables carries.
            match (
                entitled,
                body.lines().find_map(|line| line.strip_prefix("mode=")),
            ) {
                (None, None) => {}
                (None, Some(author)) => panic!(
                    "{dataset}/{query}: no mode is enabled and its section was written at \
                     {author}"
                ),
                (Some(mode), None) => panic!(
                    "{dataset}/{query}: enabled at {} and its section names no author:\n{body}",
                    mode.name
                ),
                (Some(mode), Some(author)) => assert_eq!(
                    author, mode.name,
                    "{dataset}/{query}: written at {author}, and {} is the last mode it \
                     declares",
                    mode.name
                ),
            }
        }
    }
}

/// The read-only path is read-only under a regeneration, which is what the device side
/// rests on: it calls `assert_section` and never `assert_or_merge`, and a device that can
/// author its own golden proves nothing against it.
///
/// Both variables set, a body that does NOT match, and the file must come back byte for
/// byte with the verification still failing. Asserting the property rather than trusting
/// that nothing on that path happens to call the write — the gpu binary links the write
/// path through `test_support` exactly like every other binary.
#[test]
fn a_regeneration_does_not_make_the_read_only_path_write() {
    let path = scratch("read-only");
    let before = "== q1\nthe committed body\n";
    std::fs::write(&path, before).expect("the file");
    // SAFETY: this binary's other cases drive the merge with an explicit `Regeneration`
    // and never read the environment, so nothing else here observes these.
    unsafe {
        std::env::set_var("UPDATE_CANONICAL", "1");
        std::env::set_var("PCK_UPDATE_SECTIONS", "1");
    }
    let wrote_anyway = std::panic::catch_unwind(|| {
        assert_section(&path, "q1", "a body from a run\n");
    });
    unsafe {
        std::env::remove_var("UPDATE_CANONICAL");
        std::env::remove_var("PCK_UPDATE_SECTIONS");
    }
    assert!(wrote_anyway.is_err(), "it did not even verify");
    assert_eq!(
        std::fs::read_to_string(&path).expect("the file"),
        before,
        "the read-only path wrote under a regeneration"
    );
}
