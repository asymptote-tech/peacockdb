//! The cardinality estimate and the join clusters against the exec-model prototype's: every node
//! line of stage F's `<mode>.ordered.txt` at the five modes, tpch and tpcds, byte for byte, each
//! node's number of default marks against its `  default` lines, each section's `cluster`,
//! `relation`, `condition` and `order` lines against the cluster text, the queries it skips as
//! refused against the planner's refusals, and every OF section's `guard … written=` against the
//! written plan's C_out. The reference is compiled in; the engine plans over the sf1 data, the
//! committed exact sidecar and the committed samples. `order` holds the plan with the order on to
//! stage O's text.

#[path = "test_estimate_parity/order.rs"]
mod order;

use std::collections::BTreeSet;

use peacockdb_core::test_support::{
    Counts, EstimatedPlan, EstimatedTree, estimated_plans, ordered_sections,
};

macro_rules! reference {
    ($bench:literal, $stage:literal, $mode:literal) => {
        include_str!(concat!(
            "../../scripts/exec_model/testdata/reference/",
            $bench,
            "/",
            $stage,
            "/",
            $mode,
            ".ordered.txt"
        ))
    };
}

macro_rules! differences {
    ($bench:literal) => {
        include_str!(concat!(
            "../../scripts/exec_model/testdata/reference/",
            $bench,
            "/F/differences.txt"
        ))
    };
}

/// What one bench at one mode compared: node lines, `default` lines, clusters, relation lines,
/// refused sections and guards, and every difference found.
#[derive(Debug, Default)]
struct Tally {
    nodes: usize,
    defaults: usize,
    clusters: usize,
    relations: usize,
    refused: usize,
    guards: usize,
    differences: Vec<String>,
}

/// The section's cluster text: its `cluster`, `relation`, `condition` and `order` lines, without
/// the `asked` line, which is join-order's.
fn reference_clusters(body: &str) -> String {
    let kept = ["cluster ", "  relation ", "  condition ", "  order "];
    (body.lines())
        .filter(|line| kept.iter().any(|start| line.starts_with(start)))
        .map(|line| format!("{line}\n"))
        .collect()
}

/// The cluster text of `query` held to the reference's: a missing or an extra cluster, else the
/// first line that differs.
fn compared_clusters(query: &str, reference: &str, found: &str, tally: &mut Tally) {
    let count = |text: &str, start: &str| text.lines().filter(|l| l.starts_with(start)).count();
    tally.clusters += count(reference, "cluster ");
    tally.relations += count(reference, "  relation ");
    let (wanted, made) = (count(reference, "cluster "), count(found, "cluster "));
    if wanted != made {
        let said = format!("{query}: {wanted} clusters in the reference, {made} found");
        tally.differences.push(said);
        return;
    }
    let pairs = reference.lines().zip(found.lines());
    if let Some((line, other)) = pairs.clone().find(|(line, other)| line != other) {
        let said = format!("{query}:\n  reference {line}\n  clusters  {other}");
        tally.differences.push(said);
    } else if reference.lines().count() != found.lines().count() {
        tally
            .differences
            .push(format!("{query}: the cluster text differs in length"));
    }
}

/// A node of the reference: its line and its number of `default` lines.
fn reference_nodes(body: &str) -> Vec<(&str, usize)> {
    let mut nodes: Vec<(&str, usize)> = Vec::new();
    for line in body.lines() {
        if line.starts_with("node ") {
            nodes.push((line, 0));
        } else if line.starts_with("  default ") {
            nodes.last_mut().expect("a default under a node").1 += 1;
        }
    }
    nodes
}

/// The `written=` of the section's one `guard` line, `None` where it has none.
fn guard_written(body: &str) -> Option<u64> {
    let guards: Vec<&str> = body.lines().filter(|l| l.starts_with("guard ")).collect();
    assert!(guards.len() <= 1, "more than one guard line:\n{body}");
    let written = guards
        .first()?
        .split(' ')
        .find_map(|field| field.strip_prefix("written="))?;
    Some(written.parse().expect("a whole number of bytes"))
}

/// One estimate difference stage F lists by cause: the node of `query`, by kind and post-order
/// place, whose line and mark count are not compared and must still differ.
#[derive(Debug, PartialEq)]
struct Named {
    query: String,
    kind: String,
    post: usize,
}

/// What `listed` names at `mode`, `*` standing for every mode. Its lines are reference.py's
/// `<query> <mode|*> <Kind@post-order|scan|cluster|answer> <cause>`; `scan` and `answer` are
/// another stage's and the answer's, not the estimate's. A `cluster` line is refused at any mode,
/// since the cluster text is compared whole.
fn named_differences(listed: &str, mode: &str) -> Vec<Named> {
    let lines = listed
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty());
    let mut found = Vec::new();
    for line in lines {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [query, at, node, _, ..] = fields[..] else {
            panic!("not `<query> <mode|*> <node> <cause>`: {line}");
        };
        if node == "cluster" {
            panic!("a `cluster` line, and the cluster text is compared whole: {line}");
        }
        if at != "*" && at != mode {
            continue;
        }
        if matches!(node, "scan" | "answer") {
            continue;
        }
        let parsed =
            (node.split_once('@')).and_then(|(kind, post)| Some((kind, post.parse().ok()?)));
        let Some((kind, post)) = parsed else {
            panic!("not `Kind@<post-order>`, `scan`, `cluster` or `answer`: {line}");
        };
        let kind = kind.to_string();
        found.push(Named {
            query: query.to_string(),
            kind,
            post,
        });
    }
    found
}

/// The kind a node line names: `node <i> <Kind> …`.
fn kind_of(line: &str) -> &str {
    line.split(' ').nth(2).expect("a node line's kind")
}

fn compared_tree(
    query: &str,
    body: &str,
    tree: &EstimatedTree,
    named: &[&Named],
    tally: &mut Tally,
) {
    let expected = reference_nodes(body);
    tally.nodes += expected.len();
    tally.defaults += expected.iter().map(|(_, marks)| marks).sum::<usize>();
    if expected.len() != tree.lines.len() {
        let counts = (expected.len(), tree.lines.len());
        let said = format!(
            "{query}: {} reference nodes, {} estimated",
            counts.0, counts.1
        );
        tally.differences.push(said);
    }
    for listed in named {
        let name = format!("{}@{}", listed.kind, listed.post);
        let Some(at) = tree.posts.iter().position(|&p| p == listed.post) else {
            let said = format!("{query}: {name} listed in differences.txt, and no such node");
            tally.differences.push(said);
            continue;
        };
        let kind = kind_of(&tree.lines[at]);
        if kind != listed.kind {
            let said = format!("{query}: {name} listed in differences.txt, the node is {kind}");
            tally.differences.push(said);
            continue;
        }
        let differs = expected
            .get(at)
            .is_none_or(|(line, defaults)| *line != tree.lines[at] || *defaults != tree.marks[at]);
        if !differs {
            let said = format!("{query}: {name} listed in differences.txt, and equal");
            tally.differences.push(said);
        }
    }
    let exempt = |at: usize| {
        named
            .iter()
            .any(|n| n.post == tree.posts[at] && n.kind == kind_of(&tree.lines[at]))
    };
    let pairs = expected.iter().zip(tree.lines.iter().zip(&tree.marks));
    for (at, ((line, defaults), (found, marks))) in pairs.enumerate() {
        if exempt(at) {
            continue;
        }
        if line != found {
            let said = format!("{query}:\n  reference {line}\n  estimated {found}");
            tally.differences.push(said);
        }
        if defaults != marks {
            let said = format!("{query}: {line}: {defaults} default lines, {marks} marks");
            tally.differences.push(said);
        }
    }
}

/// `estimated` held to stage F's `f` and OF's `of` at one mode, `named` the nodes F lists as
/// differing by cause: each of those must be in a section compared and still differ there, and
/// nothing else of its query is exempt.
fn compared(f: &str, of: &str, named: &[Named], estimated: &[(String, EstimatedPlan)]) -> Tally {
    let mut tally = Tally::default();
    let find = |query: &str| estimated.iter().find(|(q, _)| q == query).map(|(_, p)| p);
    let (mut skipped, mut compared_sections) = (BTreeSet::new(), BTreeSet::new());
    for (query, body) in ordered_sections(f) {
        let refused = body.starts_with("skipped: refused");
        if refused {
            skipped.insert(query.clone());
            tally.refused += 1;
        }
        let here: Vec<&Named> = named.iter().filter(|n| n.query == query).collect();
        match (find(&query), refused) {
            (None, _) => tally.differences.push(format!("{query}: no such query")),
            (Some(EstimatedPlan::Refused(_)), true) => {}
            (Some(EstimatedPlan::Estimated(tree)), false) => {
                compared_tree(&query, &body, tree, &here, &mut tally);
                let reference = reference_clusters(&body);
                compared_clusters(&query, &reference, &tree.clusters, &mut tally);
                compared_sections.insert(query.clone());
            }
            (Some(EstimatedPlan::Unestimated(why)), _) => tally
                .differences
                .push(format!("{query}: no estimate: {why}")),
            (Some(EstimatedPlan::Refused(why)), false) => {
                tally.differences.push(format!("{query}: refused: {why}"))
            }
            (Some(EstimatedPlan::Estimated(_)), true) => tally
                .differences
                .push(format!("{query}: planned, the reference skips it")),
        }
    }
    for listed in named
        .iter()
        .filter(|n| !compared_sections.contains(&n.query))
    {
        let (query, kind, post) = (&listed.query, &listed.kind, listed.post);
        let said =
            format!("{query}: {kind}@{post} listed in differences.txt, no estimated section");
        tally.differences.push(said);
    }
    for (query, plan) in estimated {
        let refused_here = matches!(plan, EstimatedPlan::Refused(_));
        if refused_here && !skipped.contains(query) {
            tally
                .differences
                .push(format!("{query}: refused here only"));
        }
    }
    for (query, body) in ordered_sections(of) {
        let (Some(written), Some(EstimatedPlan::Estimated(tree))) =
            (guard_written(&body), find(&query))
        else {
            continue;
        };
        tally.guards += 1;
        if written != tree.join_bytes {
            let said = format!(
                "{query}: guard written={written}, C_out {}",
                tree.join_bytes
            );
            tally.differences.push(said);
        }
    }
    tally
}

struct Expected {
    nodes: usize,
    clusters: usize,
    relations: usize,
    refused: usize,
    guards: usize,
}

async fn parity(bench: &str, mode: &str, f: &str, of: &str, listed: &str, expected: Expected) {
    let estimated = estimated_plans(bench, "1", mode, Counts::Exact, true).await;
    let named = named_differences(listed, mode);
    let tally = compared(f, of, &named, &estimated);
    let shown: Vec<&String> = tally.differences.iter().take(40).collect();
    assert!(
        tally.differences.is_empty(),
        "{bench} at {mode}: {} differences\n{}",
        tally.differences.len(),
        shown
            .iter()
            .map(|d| d.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    );
    let counted = (tally.nodes, tally.clusters, tally.relations);
    let wanted = (expected.nodes, expected.clusters, expected.relations);
    assert_eq!(
        counted, wanted,
        "{bench} at {mode}: (nodes, clusters, relations) compared"
    );
    let counted = (tally.refused, tally.guards);
    let wanted = (expected.refused, expected.guards);
    assert_eq!(
        counted, wanted,
        "{bench} at {mode}: (refused, guards) compared"
    );
    println!(
        "{bench} {mode}: {} node lines, {} default lines, {} clusters, {} relation lines, {} \
         refused, {} guards",
        tally.nodes, tally.defaults, tally.clusters, tally.relations, tally.refused, tally.guards
    );
}

macro_rules! parity_case {
    (
        $name:ident, $bench:literal, $mode:literal,
        $nodes:literal, $clusters:literal, $relations:literal, $refused:literal, $guards:literal
    ) => {
        #[tokio::test]
        async fn $name() {
            let f = reference!($bench, "F", $mode);
            let of = reference!($bench, "OF", $mode);
            let expected = Expected {
                nodes: $nodes,
                clusters: $clusters,
                relations: $relations,
                refused: $refused,
                guards: $guards,
            };
            parity($bench, $mode, f, of, differences!($bench), expected).await;
        }
    };
}

parity_case!(tpch_tp1_single, "tpch", "tp1-single", 587, 33, 111, 0, 48);
parity_case!(
    tpch_tp1_rowgroup,
    "tpch",
    "tp1-rowgroup",
    587,
    33,
    111,
    0,
    48
);
parity_case!(tpch_tp4_single, "tpch", "tp4-single", 1045, 33, 111, 0, 48);
parity_case!(
    tpch_tp4_rowgroup,
    "tpch",
    "tp4-rowgroup",
    964,
    33,
    111,
    0,
    48
);
parity_case!(tpch_tp4_sized, "tpch", "tp4-sized", 964, 33, 111, 0, 48);
parity_case!(
    tpcds_tp1_single,
    "tpcds",
    "tp1-single",
    3664,
    221,
    841,
    17,
    82
);
parity_case!(
    tpcds_tp1_rowgroup,
    "tpcds",
    "tp1-rowgroup",
    3664,
    221,
    841,
    17,
    82
);
parity_case!(
    tpcds_tp4_single,
    "tpcds",
    "tp4-single",
    7109,
    221,
    841,
    17,
    82
);
parity_case!(
    tpcds_tp4_rowgroup,
    "tpcds",
    "tp4-rowgroup",
    6499,
    221,
    841,
    17,
    82
);
parity_case!(
    tpcds_tp4_sized,
    "tpcds",
    "tp4-sized",
    6499,
    221,
    841,
    17,
    82
);

/// The default lines over the five modes: 729 tpch, 4,799 tpcds.
#[test]
fn the_reference_holds_the_default_lines_it_was_counted_with() {
    let count = |texts: [&str; 5]| -> usize {
        let bodies = texts.into_iter().flat_map(ordered_sections);
        let nodes =
            bodies.map(|(_, body)| reference_nodes(&body).iter().map(|n| n.1).sum::<usize>());
        nodes.sum()
    };
    let tpch = [
        reference!("tpch", "F", "tp1-single"),
        reference!("tpch", "F", "tp1-rowgroup"),
        reference!("tpch", "F", "tp4-single"),
        reference!("tpch", "F", "tp4-rowgroup"),
        reference!("tpch", "F", "tp4-sized"),
    ];
    let tpcds = [
        reference!("tpcds", "F", "tp1-single"),
        reference!("tpcds", "F", "tp1-rowgroup"),
        reference!("tpcds", "F", "tp4-single"),
        reference!("tpcds", "F", "tp4-rowgroup"),
        reference!("tpcds", "F", "tp4-sized"),
    ];
    assert_eq!((count(tpch), count(tpcds)), (729, 4799));
}

fn planted(lines: &[&str], marks: &[usize], join_bytes: u64) -> Vec<(String, EstimatedPlan)> {
    planted_with(lines, marks, join_bytes, "")
}

fn planted_with(
    lines: &[&str],
    marks: &[usize],
    join_bytes: u64,
    clusters: &str,
) -> Vec<(String, EstimatedPlan)> {
    let tree = EstimatedTree {
        lines: lines.iter().map(|l| l.to_string()).collect(),
        marks: marks.to_vec(),
        posts: (0..lines.len()).rev().collect(),
        join_bytes,
        problems: Vec::new(),
        micros: 0,
        clusters: clusters.to_string(),
        guard: None,
        plan: None,
    };
    vec![
        ("q1".to_string(), EstimatedPlan::Estimated(tree)),
        (
            "q2".to_string(),
            EstimatedPlan::Refused("unsupported".to_string()),
        ),
    ]
}

const F: &str = "== q1\nnode 0 GpuUnload rows=1 width=0 ndv=1 null_ppm=0\n  default x\nnode 1 \
                 GpuFilter rows=1 width=8 ndv=1 null_ppm=0\n  default x\n== q2\nskipped: \
                 refused: unsupported\n";
const OF: &str = "== q1\nguard ordered written=7 ordered=7\n== q2\nskipped: refused: unsupported\n";
const LINES: [&str; 2] = [
    "node 0 GpuUnload rows=1 width=0 ndv=1 null_ppm=0",
    "node 1 GpuFilter rows=1 width=8 ndv=1 null_ppm=0",
];

#[test]
fn an_estimate_equal_to_the_reference_differs_nowhere() {
    let tally = compared(F, OF, &[], &planted(&LINES, &[1, 1], 7));
    assert!(tally.differences.is_empty(), "{:?}", tally.differences);
    assert_eq!(
        (tally.nodes, tally.defaults, tally.refused, tally.guards),
        (2, 2, 1, 1)
    );
}

/// `F` with a cluster block in `q1`, its `asked` line join-order's.
const CLUSTERED: &str = "== q1\ncluster MJ1 written\n  relation 0 t\n  relation 1 u (f)\n  asked -\n  \
                         condition sampled held\n  order (0 1)\nnode 0 GpuUnload rows=1 width=0 \
                         ndv=1 null_ppm=0\n  default x\nnode 1 GpuFilter rows=1 width=8 ndv=1 \
                         null_ppm=0\n  default x\n== q2\nskipped: refused: unsupported\n";
const TEXT: &str = "cluster MJ1 written\n  relation 0 t\n  relation 1 u (f)\n  condition sampled \
                    held\n  order (0 1)\n";

fn cluster_differences(text: &str) -> Vec<String> {
    compared(CLUSTERED, OF, &[], &planted_with(&LINES, &[1, 1], 7, text)).differences
}

#[test]
fn a_planted_difference_in_a_relation_a_condition_an_order_or_a_verdict_is_found() {
    assert!(cluster_differences(TEXT).is_empty());
    let tally = compared(CLUSTERED, OF, &[], &planted_with(&LINES, &[1, 1], 7, TEXT));
    assert_eq!((tally.clusters, tally.relations), (1, 2));
    for (from, to) in [
        ("relation 1 u (f)", "relation 1 u"),
        ("sampled held", "sampled fired"),
        ("order (0 1)", "order (1 0)"),
        ("MJ1 written", "MJ1 walled u.a"),
    ] {
        let planted = TEXT.replace(from, to);
        assert_eq!(cluster_differences(&planted).len(), 1, "{to}");
    }
}

#[test]
fn a_missing_or_an_extra_cluster_is_found() {
    let missing = cluster_differences("");
    assert_eq!(missing.len(), 1, "{missing:?}");
    assert!(missing[0].contains("1 clusters in the reference, 0 found"));
    let extra = format!("{TEXT}{}", TEXT.replace("MJ1", "MJ2"));
    let found = cluster_differences(&extra);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("1 clusters in the reference, 2 found"));
}

#[test]
#[should_panic(expected = "a `cluster` line")]
fn a_cluster_line_in_differences_txt_is_refused() {
    named_differences("q1 tp4-sized cluster a cause\n", "tp1-single");
}

#[test]
fn a_planted_difference_in_a_figure_a_mark_count_or_c_out_is_found() {
    let figure = ["node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0", LINES[1]];
    let found = |plan: Vec<(String, EstimatedPlan)>| compared(F, OF, &[], &plan).differences.len();
    assert_eq!(found(planted(&figure, &[1, 1], 7)), 1);
    assert_eq!(found(planted(&LINES, &[1, 0], 7)), 1);
    assert_eq!(found(planted(&LINES, &[1, 1], 8)), 1);
    assert_eq!(found(planted(&LINES[..1], &[1], 7)), 1);
}

#[test]
fn a_listed_node_is_not_reported_and_a_listed_equal_node_is() {
    let named = named_differences("q1 * GpuUnload@1 a cause\n", "tp1-single");
    let figure = ["node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0", LINES[1]];
    let tally = compared(F, OF, &named, &planted(&figure, &[1, 1], 7));
    assert!(tally.differences.is_empty(), "{:?}", tally.differences);
    let tally = compared(F, OF, &named, &planted(&LINES, &[1, 1], 7));
    assert_eq!(tally.differences.len(), 1, "{:?}", tally.differences);
    assert!(tally.differences[0].contains("and equal"));
}

#[test]
fn differences_txt_is_read_as_reference_py_reads_it() {
    let listed = "# a comment\nq1 * GpuUnload@3 a  cause\nq2 tp1-single  scan why\n\
                  q3 tp4-sized GpuFilter@0 why\nq4 tp1-single answer why\n";
    let named = named_differences(listed, "tp1-single");
    let wanted = Named {
        query: "q1".to_string(),
        kind: "GpuUnload".to_string(),
        post: 3,
    };
    assert_eq!(named, [wanted]);
}

#[test]
#[should_panic(expected = "not `Kind@<post-order>`")]
fn a_node_field_of_no_known_shape_is_refused() {
    named_differences("q1 * GpuUnload a cause\n", "tp1-single");
}

#[test]
#[should_panic(expected = "not `<query> <mode|*> <node> <cause>`")]
fn a_line_without_its_cause_is_refused() {
    named_differences("q1 * GpuUnload@1\n", "tp1-single");
}

#[test]
fn a_scan_line_exempts_nothing_of_the_estimate() {
    let named = named_differences("q1 * scan a pushed filter\n", "tp1-single");
    let figure = ["node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0", LINES[1]];
    let tally = compared(F, OF, &named, &planted(&figure, &[1, 1], 7));
    assert_eq!(tally.differences.len(), 1, "{:?}", tally.differences);
    let tally = compared(F, OF, &named, &planted(&LINES, &[1, 1], 7));
    assert!(tally.differences.is_empty(), "{:?}", tally.differences);
}

#[test]
fn a_listed_node_exempts_no_other_node_of_its_query_nor_its_guard() {
    let named = named_differences("q1 * GpuUnload@1 a cause\n", "tp1-single");
    let both = [
        "node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0",
        "node 1 GpuFilter rows=2 width=8 ndv=1 null_ppm=0",
    ];
    let tally = compared(F, OF, &named, &planted(&both, &[1, 1], 7));
    assert_eq!(tally.differences.len(), 1, "{:?}", tally.differences);
    assert!(tally.differences[0].contains("GpuFilter"));
    let tally = compared(F, OF, &named, &planted(&[both[0], LINES[1]], &[1, 1], 8));
    assert_eq!(tally.differences.len(), 1, "{:?}", tally.differences);
    assert!(tally.differences[0].contains("guard"));
    let tally = compared(F, OF, &named, &planted(&LINES, &[0, 1], 7));
    assert!(tally.differences.is_empty(), "{:?}", tally.differences);
}

#[test]
fn a_listed_node_of_another_kind_or_place_is_found() {
    let figure = ["node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0", LINES[1]];
    for listed in ["q1 * GpuFilter@1 a cause\n", "q1 * GpuUnload@2 a cause\n"] {
        let named = named_differences(listed, "tp1-single");
        let tally = compared(F, OF, &named, &planted(&figure, &[1, 1], 7));
        assert_eq!(
            tally.differences.len(),
            2,
            "{listed}: {:?}",
            tally.differences
        );
    }
}

#[test]
fn a_listed_node_of_another_mode_exempts_nothing() {
    let named = named_differences("q1 tp4-sized GpuUnload@1 a cause\n", "tp1-single");
    let figure = ["node 0 GpuUnload rows=2 width=0 ndv=1 null_ppm=0", LINES[1]];
    let tally = compared(F, OF, &named, &planted(&figure, &[1, 1], 7));
    assert_eq!(tally.differences.len(), 1, "{:?}", tally.differences);
}

#[test]
fn a_listed_node_of_a_section_no_estimate_compared_is_found() {
    for listed in ["q2 * GpuUnload@0 a cause\n", "q9 * GpuUnload@0 a cause\n"] {
        let named = named_differences(listed, "tp1-single");
        let tally = compared(F, OF, &named, &planted(&LINES, &[1, 1], 7));
        assert_eq!(
            tally.differences.len(),
            1,
            "{listed}: {:?}",
            tally.differences
        );
        assert!(tally.differences[0].contains("no estimated section"));
    }
}

#[test]
fn a_refusal_on_one_side_only_is_found() {
    let mut plan = planted(&LINES, &[1, 1], 7);
    plan[1].1 = planted(&LINES, &[1, 1], 7).remove(0).1;
    assert_eq!(compared(F, OF, &[], &plan).differences.len(), 1);
    let mut plan = planted(&LINES, &[1, 1], 7);
    plan.push((
        "q3".to_string(),
        EstimatedPlan::Refused("unsupported".to_string()),
    ));
    assert_eq!(compared(F, OF, &[], &plan).differences.len(), 1);
}

const MODES: [&str; 5] = [
    "tp1-single",
    "tp1-rowgroup",
    "tp4-single",
    "tp4-rowgroup",
    "tp4-sized",
];

/// Every plan of `bench` at five modes, with and without the samples, estimates without error and
/// holds no figure that is not finite, no NDV over its rows, no NULL share outside [0, 1], and
/// places its nodes in a post-order. With `--nocapture` it prints each estimate's time with the
/// samples as a row of `llm-wiki/artifacts/estimator/estimate-time.tsv`: bench, mode, query,
/// microseconds.
async fn sweep(bench: &str) {
    let mut found = Vec::new();
    for mode in MODES {
        for samples in [true, false] {
            for (query, plan) in estimated_plans(bench, "1", mode, Counts::Exact, samples).await {
                match plan {
                    EstimatedPlan::Refused(_) => {}
                    EstimatedPlan::Unestimated(why) => found.push(format!("{query} {mode}: {why}")),
                    EstimatedPlan::Estimated(tree) => {
                        if samples {
                            println!("{bench}\t{mode}\t{query}\t{}", tree.micros);
                        }
                        let unsound = tree.problems.iter().map(|p| format!("{query} {mode}: {p}"));
                        found.extend(unsound);
                        if !is_post_order(&tree.posts) {
                            found.push(format!("{query} {mode}: places {:?}", tree.posts));
                        }
                    }
                }
            }
        }
    }
    let shown: Vec<&str> = found.iter().take(40).map(String::as_str).collect();
    assert!(
        found.is_empty(),
        "{bench}: {} unsound\n{}",
        found.len(),
        shown.join("\n")
    );
}

/// Whether `posts` places every node once, the root last.
fn is_post_order(posts: &[usize]) -> bool {
    let mut sorted = posts.to_vec();
    sorted.sort();
    let root_last = posts.first().is_some_and(|&p| p + 1 == posts.len());
    root_last && sorted.iter().copied().eq(0..posts.len())
}

#[tokio::test]
async fn every_tpch_plan_estimates_soundly() {
    sweep("tpch").await;
}

#[tokio::test]
async fn every_tpcds_plan_estimates_soundly() {
    sweep("tpcds").await;
}

#[tokio::test]
async fn every_pbench_plan_estimates_soundly() {
    sweep("pbench").await;
}

/// A node line's figures by name, in its order: `rows`, `width`, then `ndv[i]` and `null_ppm[i]`
/// per column.
fn figures_of(line: &str) -> Vec<(String, &str)> {
    let mut found = Vec::new();
    for field in line.split(' ').skip(3) {
        let (name, value) = field.split_once('=').expect("a `name=value` field");
        let per_column = matches!(name, "ndv" | "null_ppm");
        if !per_column {
            found.push((name.to_string(), value));
        } else if value != "-" {
            let columns = value.split(',').enumerate();
            found.extend(columns.map(|(i, v)| (format!("{name}[{i}]"), v)));
        }
    }
    found
}

/// Each figure of `exact` that `hll` holds otherwise, as `name exact>hll`, joined by `; `.
fn differing(exact: &str, hll: &str) -> String {
    let pairs = figures_of(exact).into_iter().zip(figures_of(hll));
    let differ = pairs.filter(|((_, e), (_, h))| e != h);
    let said: Vec<String> = differ
        .map(|((name, e), (_, h))| format!("{name} {e}>{h}"))
        .collect();
    said.join("; ")
}

/// The estimate over the HyperLogLog sidecar beside the exact one's. Its figures are not judged.
/// Every plan estimates, and its cluster text is stage F's, `references` at the five modes. It
/// compares `clusters` clusters at each mode. With `--nocapture` each node whose figures differ
/// is printed as a row of `llm-wiki/artifacts/estimator/hll-against-exact.tsv`: bench, mode,
/// query, node, kind, and its differing figures.
async fn hll_against_exact(bench: &str, references: [&str; 5], clusters: usize) {
    let mut differences = Vec::new();
    for (mode, reference) in MODES.into_iter().zip(references) {
        let mut compared = 0;
        let exact = estimated_plans(bench, "1", mode, Counts::Exact, true).await;
        let hll = estimated_plans(bench, "1", mode, Counts::Estimated, true).await;
        let sections = ordered_sections(reference);
        for (query, plan) in &hll {
            let (Some((_, body)), EstimatedPlan::Estimated(tree)) =
                (sections.iter().find(|(q, _)| q == query), plan)
            else {
                continue;
            };
            let mut tally = Tally::default();
            let what = format!("{query} at {mode}");
            compared_clusters(&what, &reference_clusters(body), &tree.clusters, &mut tally);
            differences.extend(tally.differences);
            compared += tally.clusters;
        }
        assert_eq!(
            compared, clusters,
            "{bench} at {mode}: the clusters compared"
        );
        for ((query, exact), (_, hll)) in exact.iter().zip(&hll) {
            let (EstimatedPlan::Estimated(exact), EstimatedPlan::Estimated(hll)) = (exact, hll)
            else {
                let refused = |p: &EstimatedPlan| matches!(p, EstimatedPlan::Refused(_));
                assert!(
                    refused(exact) && refused(hll),
                    "{bench} {mode} {query}: not estimated"
                );
                continue;
            };
            assert_eq!(exact.lines.len(), hll.lines.len(), "{bench} {mode} {query}");
            for (at, (exact, hll)) in exact.lines.iter().zip(&hll.lines).enumerate() {
                if exact != hll {
                    let kind = exact.split(' ').nth(2).expect("a kind");
                    let figures = differing(exact, hll);
                    println!("{bench}\t{mode}\t{query}\t{at}\t{kind}\t{figures}");
                }
            }
        }
    }
    let shown: Vec<&str> = differences.iter().take(40).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{bench}: {} cluster differences over HyperLogLog counts\n{}",
        differences.len(),
        shown.join("\n")
    );
}

#[test]
fn a_differing_figure_is_named_with_its_column() {
    let exact = "node 3 GpuHashJoin rows=10 width=16 ndv=10,4 null_ppm=0,5";
    let hll = "node 3 GpuHashJoin rows=11 width=16 ndv=10,3 null_ppm=0,6";
    assert_eq!(
        differing(exact, hll),
        "rows 10>11; ndv[1] 4>3; null_ppm[1] 5>6"
    );
    let bare = "node 0 GpuEmpty rows=0 width=0 ndv=- null_ppm=-";
    assert_eq!(figures_of(bare).len(), 2);
}

#[tokio::test]
async fn the_tpch_hll_counts_estimate_every_plan() {
    let references = [
        reference!("tpch", "F", "tp1-single"),
        reference!("tpch", "F", "tp1-rowgroup"),
        reference!("tpch", "F", "tp4-single"),
        reference!("tpch", "F", "tp4-rowgroup"),
        reference!("tpch", "F", "tp4-sized"),
    ];
    hll_against_exact("tpch", references, 33).await;
}

#[tokio::test]
async fn the_tpcds_hll_counts_estimate_every_plan() {
    let references = [
        reference!("tpcds", "F", "tp1-single"),
        reference!("tpcds", "F", "tp1-rowgroup"),
        reference!("tpcds", "F", "tp4-single"),
        reference!("tpcds", "F", "tp4-rowgroup"),
        reference!("tpcds", "F", "tp4-sized"),
    ];
    hll_against_exact("tpcds", references, 221).await;
}
