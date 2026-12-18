//! The comparison with stage F on hand-made sections, and the compiled reference read whole.

use super::{compare, facts_of_section, parity, reference};
use crate::test_support::MODES;

const SURVIVORS: &str = "\
== q1
no build
== q2
build 0 keys=k estimated=9 rows=7 outside_started=no
  scan 1 unstarted survivors=0,2
  scan 2 unstarted untouched
build 0,1 keys=a,b estimated=3 rows=0 outside_started=yes
  scan 2 unstarted survivors=-
== q3
skipped: refused: unsupported: WindowAggExec: window functions (#143)
";

const COSTS: &str = "\
== q1
planned peacockdb_cost=1
fired filters=0 pruned=0 reordered=0 walled=0 reverts=0
== q2
planned peacockdb_cost=2
fired filters=2 pruned=2 reordered=0 walled=0 reverts=0
";

/// The engine's log of q2, in the log's order.
const Q2: &str = "\
rules=filters
build loaders=0 keys=k rows=7 outside_started=no
build loaders=0,1 keys=a,b rows=0 outside_started=yes
fired filters=2 pruned=2
scan scan=1 build=0 started=no reached=yes survivors=0,2
scan scan=2 build=0 started=no reached=no
scan scan=2 build=0,1 started=no reached=yes survivors=-
";

#[test]
fn a_section_gives_a_build_and_a_scan_fact_per_line() {
    let section = "build 0,1 keys=a estimated=3 rows=0 outside_started=yes\n  \
                   scan 2 unstarted survivors=-\n  scan 3 unstarted untouched\n";
    assert_eq!(
        facts_of_section(section),
        Ok(vec![
            "build loaders=0,1 keys=a rows=0 outside_started=yes".to_string(),
            "scan scan=2 build=0,1 started=no reached=yes survivors=-".to_string(),
            "scan scan=3 build=0,1 started=no reached=no".to_string(),
        ])
    );
    assert_eq!(facts_of_section("no build\n"), Ok(Vec::new()));
}

#[test]
fn the_engine_s_facts_equal_to_stage_f_s_pass() {
    assert_eq!(compare(SURVIVORS, COSTS, "q2", Q2, &[]), Ok(()));
    let none = "rules=filters\nfired filters=0 pruned=0\n";
    assert_eq!(compare(SURVIVORS, COSTS, "q1", none, &[]), Ok(()));
}

#[test]
fn the_order_the_engine_wrote_its_facts_in_is_not_compared() {
    let mut lines: Vec<&str> = Q2.lines().collect();
    lines[1..].reverse();
    let shuffled = lines.join("\n");
    assert_eq!(compare(SURVIVORS, COSTS, "q2", &shuffled, &[]), Ok(()));
}

#[test]
fn a_different_fact_is_red_and_names_both_texts() {
    let engine = Q2.replace("survivors=0,2", "survivors=0,1,2");
    let said = compare(SURVIVORS, COSTS, "q2", &engine, &[]).expect_err("a difference");
    assert!(
        said.contains("survivors=0,2") && said.contains("survivors=0,1,2"),
        "{said}"
    );
    let missing = Q2.replace("scan scan=2 build=0 started=no reached=no\n", "");
    assert!(compare(SURVIVORS, COSTS, "q2", &missing, &[]).is_err());
}

#[test]
fn a_listed_difference_skips_its_field_alone() {
    let engine = Q2.replace("rows=0 outside_started=yes", "rows=0 outside_started=no");
    assert!(compare(SURVIVORS, COSTS, "q2", &engine, &[]).is_err());
    assert_eq!(
        compare(SURVIVORS, COSTS, "q2", &engine, &["outside_started"]),
        Ok(())
    );
    let also = engine.replace("rows=7", "rows=8");
    assert!(compare(SURVIVORS, COSTS, "q2", &also, &["outside_started"]).is_err());
    let fired = Q2.replace("fired filters=2", "fired filters=1");
    assert!(compare(SURVIVORS, COSTS, "q2", &fired, &[]).is_err());
    assert_eq!(
        compare(SURVIVORS, COSTS, "q2", &fired, &["filters"]),
        Ok(())
    );
}

#[test]
fn fired_is_compared_with_the_first_two_fields_of_stage_f_s() {
    let engine = Q2.replace("fired filters=2 pruned=2", "fired filters=2 pruned=1");
    let said = compare(SURVIVORS, COSTS, "q2", &engine, &[]).expect_err("a difference");
    assert!(
        said.contains("pruned=1") && said.contains("pruned=2"),
        "{said}"
    );
    let unfired = Q2.replace("fired filters=2 pruned=2\n", "");
    assert!(compare(SURVIVORS, COSTS, "q2", &unfired, &[]).is_err());
    let repeated = COSTS.replace(
        "fired filters=2 pruned=2 reordered=0 walled=0 reverts=0\n",
        "fired filters=2 pruned=2 reordered=0 walled=0 reverts=0\nfired filters=9 pruned=9\n",
    );
    assert!(compare(SURVIVORS, &repeated, "q2", Q2, &[]).is_err());
}

#[test]
fn a_missing_twice_written_or_skipped_section_is_red() {
    assert!(compare(SURVIVORS, COSTS, "q9", Q2, &[]).is_err());
    let twice = format!("{SURVIVORS}== q2\nno build\n");
    assert!(compare(&twice, COSTS, "q2", Q2, &[]).is_err());
    assert!(compare(SURVIVORS, COSTS, "q3", Q2, &[]).is_err());
}

#[test]
fn pbench_has_no_stage_f_and_fires_nothing() {
    for mode in MODES.iter().map(|mode| mode.name) {
        assert!(reference("pbench", mode).is_none(), "{mode}");
        let none = "rules=filters\nfired filters=0 pruned=0\n";
        assert_eq!(parity("pbench", mode, "q1", none), Ok(()));
        let fired = "rules=filters\nfired filters=1 pruned=0\n";
        assert!(parity("pbench", mode, "q1", fired).is_err());
    }
}

/// Every section of the 20 compiled files converts, and its counts are the reference's.
#[test]
fn the_compiled_reference_holds_stage_f_s_counts() {
    let expected = [("tpch", 84, 164, 3, 0), ("tpcds", 661, 1541, 163, 149)];
    for (dataset, builds, scans, filters, pruned) in expected {
        for mode in MODES.iter().map(|mode| mode.name) {
            let (survivors, costs) = reference(dataset, mode).expect("a reference");
            let mut facts = Vec::new();
            for section in survivors.split("\n== ").filter(|s| !s.contains("skipped:")) {
                let body = section.split_once('\n').map_or("", |(_, body)| body);
                facts.extend(facts_of_section(body).expect("a section of facts"));
            }
            let count = |kind: &str| facts.iter().filter(|f| f.starts_with(kind)).count();
            assert_eq!(
                (count("build "), count("scan ")),
                (builds, scans),
                "{dataset} {mode}"
            );
            let fired: Vec<(u64, u64)> = costs
                .lines()
                .filter_map(|line| line.strip_prefix("fired filters="))
                .map(|rest| {
                    let mut words = rest.split(' ');
                    let filters = words.next().and_then(|n| n.parse().ok());
                    let pruned = words.next().and_then(|w| w.strip_prefix("pruned="));
                    (
                        filters.expect("a count"),
                        pruned.and_then(|n| n.parse().ok()).expect("a count"),
                    )
                })
                .collect();
            let sums = fired.iter().fold((0, 0), |(f, p), (a, b)| (f + a, p + b));
            assert_eq!(sums, (filters, pruned), "{dataset} {mode}");
        }
    }
}
