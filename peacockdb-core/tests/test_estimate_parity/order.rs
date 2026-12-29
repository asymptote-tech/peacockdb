//! The plan with the order alone against stage O's `tp1-single.ordered.txt`, tpch and tpcds: each
//! section's `cluster`, `relation`, `asked`, `condition` and `order` lines and its `guard` line
//! whole, each node line whole and its count of default marks, and the `plan` block against the
//! engine's plan text. Over the HyperLogLog sidecar the cluster blocks alone are compared, and
//! three tpcds orders move.

use peacockdb_core::test_support::{
    Counts, EstimatedPlan, EstimatedTree, ordered_plans, ordered_sections,
};

use super::{Tally, compared_tree};

macro_rules! stage_o {
    ($bench:literal) => {
        include_str!(concat!(
            "../../../scripts/exec_model/testdata/reference/",
            $bench,
            "/O/tp1-single.ordered.txt"
        ))
    };
}

/// What one bench compared, as the counts of the spec's table, and every difference found.
#[derive(Debug, Default, PartialEq)]
struct Counted {
    sections: usize,
    skipped: usize,
    clusters: usize,
    relations: usize,
    reordered: usize,
    kept: usize,
    walled: usize,
    guards: usize,
    nodes: usize,
    defaults: usize,
    plans: usize,
}

const CLUSTER_LINES: [&str; 5] = [
    "cluster ",
    "  relation ",
    "  asked ",
    "  condition ",
    "  order ",
];

/// The section's cluster blocks: its `cluster`, `relation`, `asked`, `condition` and `order` lines.
fn reference_clusters(body: &str) -> String {
    (body.lines())
        .filter(|line| CLUSTER_LINES.iter().any(|start| line.starts_with(start)))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// The section's `plan` block, its two spaces of indent gone; `None` where it has none.
fn reference_plan(body: &str) -> Option<String> {
    let (_, block) = body.split_once("\nplan\n")?;
    let lines = block
        .lines()
        .map(|line| line.strip_prefix("  ").unwrap_or(line));
    Some(lines.map(|line| format!("{line}\n")).collect())
}

/// The first line that differs between two texts, or their lengths.
fn first_difference(query: &str, what: &str, reference: &str, found: &str) -> Option<String> {
    let pairs = reference.lines().zip(found.lines());
    if let Some((line, other)) = pairs.clone().find(|(line, other)| line != other) {
        return Some(format!(
            "{query} {what}:\n  stage O {line}\n  engine  {other}"
        ));
    }
    (reference.lines().count() != found.lines().count())
        .then(|| format!("{query} {what}: the text differs in length"))
}

/// The engine's section of `query` held to stage O's `body`, every count tallied.
fn compared_section(
    query: &str,
    body: &str,
    tree: &EstimatedTree,
    counted: &mut Counted,
    tally: &mut Tally,
) {
    let clusters = reference_clusters(body);
    for line in clusters.lines().filter(|line| line.starts_with("cluster ")) {
        counted.clusters += 1;
        match line.split(' ').nth(2) {
            Some("reordered") => counted.reordered += 1,
            Some("kept") => counted.kept += 1,
            Some("walled") => counted.walled += 1,
            _ => tally
                .differences
                .push(format!("{query}: `{line}` has no verdict")),
        }
    }
    counted.relations += clusters
        .lines()
        .filter(|l| l.starts_with("  relation "))
        .count();
    tally.differences.extend(first_difference(
        query,
        "clusters",
        &clusters,
        &tree.clusters,
    ));
    let guard = body.lines().find(|line| line.starts_with("guard "));
    counted.guards += guard.is_some() as usize;
    if guard != tree.guard.as_deref() {
        let said = format!("{query}: stage O {guard:?}, the engine {:?}", tree.guard);
        tally.differences.push(said);
    }
    compared_tree(query, body, tree, &[], tally);
    match (reference_plan(body), &tree.plan) {
        (Some(reference), Some(found)) => {
            counted.plans += 1;
            tally
                .differences
                .extend(first_difference(query, "plan", &reference, found));
        }
        (None, None) => {}
        (Some(_), None) => {
            counted.plans += 1;
            tally
                .differences
                .push(format!("{query}: a plan block, and the written tree ran"));
        }
        (None, Some(_)) => {
            let said = format!("{query}: no plan block, and the engine's tree is not the written");
            tally.differences.push(said);
        }
    }
}

fn compared(reference: &str, ordered: &[(String, EstimatedPlan)]) -> (Counted, Vec<String>) {
    let (mut counted, mut tally) = (Counted::default(), Tally::default());
    for (query, body) in ordered_sections(reference) {
        counted.sections += 1;
        let refused = body.starts_with("skipped: refused");
        counted.skipped += refused as usize;
        match (
            ordered.iter().find(|(q, _)| *q == query).map(|(_, p)| p),
            refused,
        ) {
            (Some(EstimatedPlan::Refused(_)), true) => {}
            (Some(EstimatedPlan::Estimated(tree)), false) => {
                compared_section(&query, &body, tree, &mut counted, &mut tally)
            }
            (None, _) => tally.differences.push(format!("{query}: no such query")),
            (Some(EstimatedPlan::Unestimated(why)), _) => tally
                .differences
                .push(format!("{query}: no estimate: {why}")),
            (Some(EstimatedPlan::Refused(why)), false) => {
                tally.differences.push(format!("{query}: refused: {why}"))
            }
            (Some(EstimatedPlan::Estimated(_)), true) => tally
                .differences
                .push(format!("{query}: planned, stage O skips it")),
        }
    }
    counted.nodes = tally.nodes;
    counted.defaults = tally.defaults;
    (counted, tally.differences)
}

async fn parity(bench: &str, reference: &str, expected: Counted) {
    let ordered = ordered_plans(bench, "1", "tp1-single", Counts::Exact).await;
    let (counted, differences) = compared(reference, &ordered);
    let shown: Vec<&str> = differences.iter().take(40).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{bench}: {} differences\n{}",
        differences.len(),
        shown.join("\n")
    );
    assert_eq!(counted, expected, "{bench}: the counts compared");
}

#[tokio::test]
async fn tpch_at_tp1_single_is_stage_o_s() {
    let expected = Counted {
        sections: 48,
        skipped: 0,
        clusters: 33,
        relations: 111,
        reordered: 16,
        kept: 16,
        walled: 1,
        guards: 48,
        nodes: 567,
        defaults: 107,
        plans: 14,
    };
    parity("tpch", stage_o!("tpch"), expected).await;
}

#[tokio::test]
async fn tpcds_at_tp1_single_is_stage_o_s() {
    let expected = Counted {
        sections: 99,
        skipped: 17,
        clusters: 221,
        relations: 841,
        reordered: 127,
        kept: 94,
        walled: 0,
        guards: 82,
        nodes: 3505,
        defaults: 622,
        plans: 65,
    };
    parity("tpcds", stage_o!("tpcds"), expected).await;
}

const SECTION: &str = "== q1\ncluster MJ1 reordered\n  relation 0 t\n  relation 1 u (f)\n  asked -\n  \
                       condition sampled held\n  order (1 0)\nguard ordered written=9 ordered=7\n\
                       node 0 GpuUnload rows=1 width=0 ndv=1 null_ppm=0\n  default x\nplan\n  \
                       GpuUnload\n    GpuHashJoin: on=[(b@0, a@0)]\n";
const CLUSTERS: &str = "cluster MJ1 reordered\n  relation 0 t\n  relation 1 u (f)\n  asked -\n  \
                        condition sampled held\n  order (1 0)\n";

fn planted(clusters: &str, guard: &str, marks: usize, plan: Option<&str>) -> Vec<String> {
    let tree = EstimatedTree {
        lines: vec!["node 0 GpuUnload rows=1 width=0 ndv=1 null_ppm=0".to_string()],
        marks: vec![marks],
        posts: vec![0],
        join_bytes: 9,
        problems: Vec::new(),
        micros: 0,
        clusters: clusters.to_string(),
        guard: Some(guard.to_string()),
        plan: plan.map(str::to_string),
    };
    compared(
        SECTION,
        &[("q1".to_string(), EstimatedPlan::Estimated(tree))],
    )
    .1
}

const GUARD: &str = "guard ordered written=9 ordered=7";
const PLAN: &str = "GpuUnload\n  GpuHashJoin: on=[(b@0, a@0)]\n";

#[test]
fn a_planted_difference_in_a_verdict_an_asked_line_a_guard_a_mark_or_a_plan_line_is_found() {
    assert_eq!(
        planted(CLUSTERS, GUARD, 1, Some(PLAN)),
        Vec::<String>::new()
    );
    let verdict = CLUSTERS.replace("MJ1 reordered", "MJ1 kept");
    let asked = CLUSTERS.replace("asked -", "asked u(a,b)");
    let plan = PLAN.replace("(b@0, a@0)", "(a@0, b@0)");
    for found in [
        planted(&verdict, GUARD, 1, Some(PLAN)),
        planted(&asked, GUARD, 1, Some(PLAN)),
        planted(CLUSTERS, "guard written written=9 ordered=7", 1, Some(PLAN)),
        planted(CLUSTERS, GUARD, 0, Some(PLAN)),
        planted(CLUSTERS, GUARD, 1, Some(&plan)),
    ] {
        assert_eq!(found.len(), 1, "{found:?}");
    }
}

#[test]
fn a_missing_plan_block_is_found() {
    let found = planted(CLUSTERS, GUARD, 1, None);
    assert_eq!(
        found,
        vec!["q1: a plan block, and the written tree ran".to_string()]
    );
}

/// The `order` lines of `MJ1` in tpcds q17, q25 and q29 over the HyperLogLog sidecar.
const HLL_ORDERS: [(&str, &str); 3] = [
    ("q17", "  order ((1 (4 ((2 ((3 6) 5)) 7))) 0)"),
    ("q25", "  order ((1 (2 ((3 ((4 7) 6)) 5))) 0)"),
    ("q29", "  order ((1 (2 ((4 ((3 6) 7)) 5))) 0)"),
];

/// Over the HyperLogLog sidecar, every section's cluster blocks are stage O's exact ones, but the
/// first `order` line of each of `moved`, which is the one given. A section is compared as
/// `compared` takes it: a query missing, unestimated, or refused where stage O plans it is a
/// difference. `planned` is the sections stage O plans, the exact run's, and all are compared.
async fn hll_clusters(bench: &str, reference: &str, moved: &[(&str, &str)], planned: usize) {
    let ordered = ordered_plans(bench, "1", "tp1-single", Counts::Estimated).await;
    let mut differences = Vec::new();
    let (mut found_moved, mut compared, mut stage_o_plans) = (0, 0, 0);
    for (query, body) in ordered_sections(reference) {
        let refused = body.starts_with("skipped: refused");
        stage_o_plans += !refused as usize;
        let plan = ordered.iter().find(|(q, _)| *q == query).map(|(_, p)| p);
        let tree = match (plan, refused) {
            (Some(EstimatedPlan::Estimated(tree)), false) => tree,
            (Some(EstimatedPlan::Refused(_)), true) => continue,
            (None, _) => {
                differences.push(format!("{query}: no such query"));
                continue;
            }
            (Some(EstimatedPlan::Unestimated(why)), _) => {
                differences.push(format!("{query}: no estimate: {why}"));
                continue;
            }
            (Some(EstimatedPlan::Refused(why)), false) => {
                differences.push(format!("{query}: refused: {why}"));
                continue;
            }
            (Some(EstimatedPlan::Estimated(_)), true) => {
                differences.push(format!("{query}: planned, stage O skips it"));
                continue;
            }
        };
        compared += 1;
        let mut wanted = reference_clusters(&body);
        if let Some((_, order)) = moved.iter().find(|(q, _)| *q == query) {
            let first = wanted
                .lines()
                .find(|l| l.starts_with("  order "))
                .expect("an order");
            assert_ne!(
                first, *order,
                "{query}: the exact order is the HyperLogLog one"
            );
            wanted = wanted.replacen(first, order, 1);
            found_moved += 1;
        }
        differences.extend(first_difference(
            &query,
            "clusters",
            &wanted,
            &tree.clusters,
        ));
    }
    assert!(
        differences.is_empty(),
        "{bench}:\n{}",
        differences.join("\n")
    );
    assert_eq!(
        stage_o_plans, planned,
        "{bench}: the sections stage O plans"
    );
    assert_eq!(compared, planned, "{bench}: the sections compared");
    assert_eq!(
        found_moved,
        moved.len(),
        "{bench}: the moved queries compared"
    );
}

#[tokio::test]
async fn tpch_over_hyperloglog_orders_as_over_exact_counts() {
    hll_clusters("tpch", stage_o!("tpch"), &[], 48).await;
}

#[tokio::test]
async fn tpcds_over_hyperloglog_moves_three_orders() {
    hll_clusters("tpcds", stage_o!("tpcds"), &HLL_ORDERS, 82).await;
}
