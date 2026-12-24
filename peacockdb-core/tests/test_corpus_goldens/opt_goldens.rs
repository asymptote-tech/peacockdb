//! The committed `opt` goldens while `filters` is the one switch on: the plan of each section is
//! the written one, each cost is stage F's, and no fewer filters fire. Each check has planted
//! cases it must be red on.

use std::path::Path;

use peacockdb_core::test_support::{
    CORPUS_DATASETS, MODES, StageF, cost_golden, costs_off_stage_f, cpu_golden,
    fired_below_stage_f, line_difference, ordered_sections, planned_node_lines, stage_f,
    variant_golden,
};

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Where the `opt` `.cpu.txt` text has other sections than the `written` one, or a section whose
/// node lines differ in more than `output_rows` and `output_bytes`.
fn off_the_written_plan(opt: &str, written: &str) -> Vec<String> {
    let (opt, written) = (ordered_sections(opt), ordered_sections(written));
    let names = |sections: &[(String, String)]| -> Vec<String> {
        sections.iter().map(|(query, _)| query.clone()).collect()
    };
    if names(&opt) != names(&written) {
        return vec!["the two files hold other sections, or another order of them".to_string()];
    }
    let lines = |body: &str| planned_node_lines(body).join("\n");
    opt.iter()
        .zip(&written)
        .map(|((query, opt), (_, written))| (query, lines(opt), lines(written)))
        .filter(|(_, opt, written)| opt != written)
        .map(|(query, opt, written)| format!("{query}: {}", line_difference(&written, &opt)))
        .collect()
}

#[test]
fn every_opt_section_has_the_node_lines_of_its_written_one() {
    let mut found = Vec::new();
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            let opt = read(&variant_golden(dataset, sf, mode.name, "opt", "cpu"));
            let written = read(&cpu_golden(dataset, sf, mode.name));
            let off = off_the_written_plan(&opt, &written);
            found.extend(
                off.into_iter()
                    .map(|said| format!("{dataset} {} {said}", mode.name)),
            );
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

const WRITTEN_RUN: &str = "\
== q1
early_exit=none
GpuUnload: output_rows=3, output_bytes=24
  in_rows=[[3]] batch_rows=[[3]] batch_bytes=[[24]]
  GpuLoadParquet: table=a, partition_groups=[[[0,1]]], lanes=1, output_rows=9, output_bytes=72
    in_rows=[] batch_rows=[[9]] batch_bytes=[[72]]
== q2
skipped: not enabled at this mode
";

#[test]
fn a_pruned_run_of_the_written_plan_keeps_its_node_lines() {
    let pruned = WRITTEN_RUN
        .replace(
            "output_rows=9, output_bytes=72",
            "output_rows=4, output_bytes=32",
        )
        .replace(
            "[[9]] batch_bytes=[[72]]",
            "[[4]] batch_bytes=[[32]] executed_groups=[[[1]]]",
        );
    assert_ne!(pruned, WRITTEN_RUN);
    assert!(off_the_written_plan(&pruned, WRITTEN_RUN).is_empty());
}

#[test]
fn another_plan_than_the_written_one_is_red() {
    for (from, to) in [
        ("partition_groups=[[[0,1]]]", "partition_groups=[[[1]]]"),
        ("  GpuLoadParquet", "    GpuLoadParquet"),
        ("GpuLoadParquet: ", "GpuEmpty: "),
        (", lanes=1", ", lanes=2"),
    ] {
        let moved = WRITTEN_RUN.replace(from, to);
        let found = off_the_written_plan(&moved, WRITTEN_RUN);
        assert!(
            found.len() == 1 && found[0].starts_with("q1: "),
            "{to}: {found:?}"
        );
    }
    let marker = WRITTEN_RUN.replace("skipped: not enabled at this mode", "GpuUnload: lanes=1");
    assert_eq!(off_the_written_plan(&marker, WRITTEN_RUN).len(), 1);
    let missing = WRITTEN_RUN.replace("== q2\nskipped: not enabled at this mode\n", "");
    assert_eq!(off_the_written_plan(&missing, WRITTEN_RUN).len(), 1);
}

// --- at the most, and the named differences of value `cost` ---------------------

#[test]
fn every_opt_cost_is_stage_f_s() {
    let (mut found, mut files) = (Vec::new(), 0);
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            let Some(reference) = stage_f(dataset, mode.name) else {
                continue;
            };
            let opt = read(&variant_golden(dataset, sf, mode.name, "opt", "cost"));
            let written = read(&cost_golden(dataset, sf, mode.name));
            let off = costs_off_stage_f(mode.name, &opt, &written, &reference);
            found.extend(
                off.into_iter()
                    .map(|said| format!("{dataset} {} {said}", mode.name)),
            );
            files += 1;
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
    assert_eq!(files, 10, "tpch and tpcds at the five modes");
}

/// A `.cost.txt` text of `costs`, one section per query, and a marker after them.
fn cost_text(costs: &[(&str, u64)]) -> String {
    let sections = costs.iter().map(|(query, cost)| {
        format!("== {query}\nstorage_read_bytes={cost} # GpuLoadParquet\npeacockdb_cost={cost}\n")
    });
    sections.collect::<String>() + "== q9\nskipped: not enabled at this mode\n"
}

/// A stage F `.costs.txt` text: per query its `planned` and `optimized` costs and what fired.
fn stage_f_text(costs: &[(&str, u64, u64)], fired: &str) -> String {
    let sections = costs.iter().map(|(query, planned, optimized)| {
        format!(
            "== {query}\nplanned peacockdb_cost={planned} storage_read_bytes={planned}\n\
             optimized peacockdb_cost={optimized} storage_read_bytes={optimized}\n\
             fired {fired} reordered=0 walled=0 reverts=0\n"
        )
    });
    sections.collect::<String>() + "== q9\nskipped: refused: unsupported (#143)\n"
}

/// What the check says of q1 and q2 at `tp1-single`, whose stage F costs are 60 of 100 and 200
/// of 200.
fn off(opt: &[(&str, u64)], differences: &str) -> Vec<String> {
    let costs = stage_f_text(&[("q1", 100, 60), ("q2", 200, 200)], "filters=1 pruned=1");
    let reference = StageF {
        survivors: "",
        costs: &costs,
        differences,
    };
    let written = cost_text(&[("q1", 100), ("q2", 200)]);
    costs_off_stage_f("tp1-single", &cost_text(opt), &written, &reference)
}

/// The one finding, which must hold each of `words`.
fn assert_one(found: &[String], words: &[&str]) {
    assert!(
        found.len() == 1 && words.iter().all(|word| found[0].contains(word)),
        "{words:?}: {found:?}"
    );
}

const AS_STAGE_F: [(&str, u64); 2] = [("q1", 60), ("q2", 200)];

#[test]
fn an_opt_cost_one_off_stage_f_s_is_red_on_either_side() {
    assert!(off(&AS_STAGE_F, "# a comment\n").is_empty());
    assert_one(&off(&[("q1", 61), ("q2", 200)], ""), &["q1", "61", "60"]);
    assert_one(&off(&[("q1", 59), ("q2", 200)], ""), &["q1", "59", "60"]);
}

#[test]
fn a_cost_difference_that_is_listed_is_not_compared() {
    let opt = [("q1", 61), ("q2", 200)];
    assert!(off(&opt, "q1 * cost a cause\n").is_empty());
    assert!(off(&opt, "q1 tp1-single cost a cause\n").is_empty());
    assert_one(&off(&opt, "q1 tp4-sized cost a cause\n"), &["q1", "61"]);
    assert_eq!(off(&opt, "q2 * cost a cause\n").len(), 2);
}

#[test]
fn a_listed_cost_that_is_equal_is_red() {
    assert_one(
        &off(&AS_STAGE_F, "q1 * cost a cause\n"),
        &["q1", "listed", "60"],
    );
}

#[test]
fn a_section_on_one_side_alone_is_red() {
    assert_one(&off(&[("q1", 60)], ""), &["q2", "no opt section"]);
    assert_one(
        &off(&[("q1", 60), ("q2", 200), ("q3", 7)], ""),
        &["q3", "stage F"],
    );
}

#[test]
fn a_planned_cost_that_is_not_the_written_one_is_red() {
    let costs = stage_f_text(&[("q1", 100, 60)], "filters=1 pruned=1");
    for (written, word) in [
        (cost_text(&[("q1", 101)]), "101"),
        (cost_text(&[]), "no written"),
    ] {
        for differences in ["", "q1 * cost a cause\n"] {
            let reference = StageF {
                survivors: "",
                costs: &costs,
                differences,
            };
            let opt = match differences {
                "" => 60,
                _ => 61,
            };
            let found = costs_off_stage_f(
                "tp1-single",
                &cost_text(&[("q1", opt)]),
                &written,
                &reference,
            );
            assert_one(&found, &["q1", "100", word]);
        }
    }
}

#[test]
fn a_difference_of_a_query_stage_f_does_not_price_is_red() {
    for line in ["q7 * cost", "q9 tp1-single cost", "q7 * fact:build.rows"] {
        assert_one(&off(&AS_STAGE_F, &format!("{line} a cause\n")), &[line]);
    }
    assert!(off(&AS_STAGE_F, "q1 * fact:build.rows a cause\n").is_empty());
}

#[test]
fn a_difference_outside_the_grammar_is_red() {
    for line in [
        "q1 * answer a cause",
        "q1 * fact:build.survivors a cause",
        "q1 tp2-single cost a cause",
    ] {
        assert_one(&off(&AS_STAGE_F, &format!("{line}\n")), &[line]);
    }
}

// --- the floor ------------------------------------------------------------------

#[test]
fn no_fewer_filters_fire_than_in_stage_f() {
    let mut found = Vec::new();
    for &(dataset, sf) in CORPUS_DATASETS {
        for mode in &MODES {
            let Some(reference) = stage_f(dataset, mode.name) else {
                continue;
            };
            let decisions = read(&variant_golden(dataset, sf, mode.name, "opt", "decisions"));
            if let Err(said) = fired_below_stage_f(&decisions, reference.costs) {
                found.push(format!("{dataset} {}: {said}", mode.name));
            }
        }
    }
    assert!(found.is_empty(), "{}", found.join("\n"));
}

#[test]
fn sums_below_stage_f_s_are_red() {
    let costs = stage_f_text(&[("q1", 100, 60), ("q2", 200, 200)], "filters=2 pruned=1");
    let log = |q1: &str, q2: &str| {
        format!(
            "== q1\nrules=filters\nfired {q1}\n== q2\nrules=filters\nfired {q2}\n\
             == q9\nskipped: not enabled at this mode\n"
        )
    };
    let held = |text: &str| fired_below_stage_f(text, &costs);
    assert_eq!(
        held(&log("filters=2 pruned=1", "filters=2 pruned=1")),
        Ok(())
    );
    assert_eq!(
        held(&log("filters=4 pruned=3", "filters=0 pruned=0")),
        Ok(())
    );
    for (q1, q2) in [
        ("filters=2 pruned=1", "filters=1 pruned=1"),
        ("filters=2 pruned=1", "filters=2 pruned=0"),
        ("filters=0 pruned=0", "filters=0 pruned=0"),
    ] {
        assert!(held(&log(q1, q2)).is_err(), "{q1}, {q2}");
    }
    let silent = "== q1\nrules=none\n== q2\nrules=none\n";
    assert!(held(silent).is_err(), "a log with no fired fact");
}
