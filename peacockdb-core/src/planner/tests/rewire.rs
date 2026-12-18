//! The re-wire check: each hash join of each corpus plan, unwired and wired again by the wiring
//! functions, is the join the planner made, as debug and as text. Each (bench, mode) also counts
//! each layer `unwire` took off, and holds the finder's relation ordinals to the loads of
//! `<mode>.plans.txt`.

use std::collections::BTreeSet;

use crate::optimizer::clusters;
use crate::plan::{GpuHashJoin, GpuNode, NodeRef, as_node_ref, rebuild};
use crate::plan::{shuffled, unwire, wired_join};
use crate::plan_text::render_plan;
use crate::planner;
use crate::test_support::ordered_sections;
use crate::test_support::{CORPUS_DATASETS, data_dir_for, golden_dir_for, mode_named};

use super::plan_goldens::queries;

/// The layers taken off, summed over the joins: joins, build coalesces, join merges, shuffles,
/// null-key filters, shuffle coalesces, shuffle merges.
type Layers = [usize; 7];

fn preorder<'a>(node: &'a dyn GpuNode, into: &mut Vec<&'a dyn GpuNode>) {
    into.push(node);
    for child in node.children() {
        preorder(child, into);
    }
}

fn copied(node: &dyn GpuNode) -> Box<dyn GpuNode> {
    rebuild(node, node.children().into_iter().map(copied).collect())
}

fn is_load(node: &dyn GpuNode) -> bool {
    matches!(as_node_ref(node), NodeRef::LoadParquet(_))
}

/// `join` unwired and wired again is `join`; the layers it took off are added to `layers`.
fn rewired(join: &GpuHashJoin, what: &str, layers: &mut Layers) {
    let found = unwire(join);
    let sides = [0, 1].map(|at| {
        let side = copied(found.sides[at]);
        match &found.shuffles[at] {
            Some(shuffle) => shuffled(side, shuffle.keys.clone(), shuffle.lanes),
            None => side,
        }
    });
    let [build, probe] = sides;
    let again = wired_join(build, probe, found.fields.clone()).expect("wired again");
    let written: &dyn GpuNode = join;
    assert_eq!(
        format!("{again:#?}"),
        format!("{written:#?}"),
        "{what}: as debug"
    );
    assert_eq!(
        render_plan(again.as_ref()),
        render_plan(written),
        "{what}: as text"
    );
    let count = |flags: [bool; 2]| flags.iter().filter(|flag| **flag).count();
    let shuffles = found.shuffles.each_ref().map(Option::as_ref);
    let added = [
        1,
        usize::from(found.coalesced),
        count(found.merged),
        count(shuffles.map(|shuffle| shuffle.is_some())),
        count(found.null_keys.each_ref().map(|keys| !keys.is_empty())),
        count(shuffles.map(|shuffle| shuffle.is_some_and(|s| s.coalesced))),
        count(shuffles.map(|shuffle| shuffle.is_some_and(|s| s.merged))),
    ];
    for (layer, more) in layers.iter_mut().zip(added) {
        *layer += more;
    }
}

/// Each relation ordinal is the place of the relation's first load among the query's loads, and
/// that load's line is the golden's line at that place. A cluster's ordinals are distinct. The
/// number of clusters is returned.
fn numbered(tree: &dyn GpuNode, golden: &str, what: &str) -> usize {
    let mut nodes = Vec::new();
    preorder(tree, &mut nodes);
    let loads: Vec<usize> = (0..nodes.len()).filter(|at| is_load(nodes[*at])).collect();
    let tree_text = golden.split("--- recipes ---").next().unwrap_or_default();
    let lines: Vec<&str> = (tree_text.lines())
        .map(str::trim_start)
        .filter(|line| line.starts_with("GpuLoadParquet: table="))
        .collect();
    assert_eq!(lines.len(), loads.len(), "{what}: the golden's loads");
    let found = clusters(tree).expect("the clusters").clusters;
    let count = found.len();
    for cluster in found {
        let mut seen = BTreeSet::new();
        for relation in &cluster.relations {
            let mut below = Vec::new();
            preorder(nodes[relation.root], &mut below);
            let first = below.into_iter().find(|node| is_load(*node));
            let place = first.map(|load| {
                (loads.iter())
                    .position(|at| std::ptr::addr_eq(nodes[*at], load))
                    .expect("a load of the tree")
            });
            let name = format!("{what}: MJ{} {}", cluster.id, relation.name);
            assert_eq!(relation.ordinal, place, "{name}: the ordinal");
            if let (Some(place), Some(load)) = (place, first) {
                assert_eq!(render_plan(load).trim(), lines[place], "{name}: the line");
                assert!(
                    seen.insert(place),
                    "{name}: a second relation of ordinal {place}"
                );
            }
        }
    }
    count
}

async fn rewire_case(dataset: &str, mode: &str, expected: Layers, cluster_count: usize) {
    let sf = (CORPUS_DATASETS.iter())
        .find(|(name, _)| *name == dataset)
        .expect("a corpus dataset")
        .1;
    let mode = mode_named(mode);
    let knobs = mode.knobs_for(dataset);
    let ctx = crate::register_tables_for(
        crate::build_session_state(knobs.target_partitions),
        &data_dir_for(dataset, sf),
    )
    .await
    .expect("register the tables");
    let golden_path = golden_dir_for(dataset, sf).join(format!("{}.plans.txt", mode.name));
    let golden = std::fs::read_to_string(&golden_path).expect("the plan golden");
    let sections = ordered_sections(&golden);
    let (mut layers, mut numbered_clusters) = ([0; 7], 0);
    for (name, path) in queries(dataset) {
        let sql = std::fs::read_to_string(&path).expect("the query text");
        let root = match ctx.sql(&sql).await {
            Ok(frame) => frame.create_physical_plan().await,
            Err(e) => Err(e),
        };
        let Ok(Ok((tree, _))) = root.map(|root| planner::plan(&root, knobs)) else {
            continue;
        };
        let what = format!("{dataset}/{}/{name}", mode.name);
        let mut nodes = Vec::new();
        preorder(tree.as_ref(), &mut nodes);
        for (at, node) in nodes.into_iter().enumerate() {
            if let Some(join) = node.as_any().downcast_ref::<GpuHashJoin>() {
                rewired(join, &format!("{what} join at {at}"), &mut layers);
            }
        }
        let section = (sections.iter())
            .find(|(section, _)| *section == name)
            .expect("the query's section");
        numbered_clusters += numbered(tree.as_ref(), &section.1, &what);
    }
    assert_eq!(
        layers, expected,
        "joins, build coalesces, join merges, shuffles, null-key filters, shuffle coalesces, \
         shuffle merges"
    );
    assert_eq!(numbered_clusters, cluster_count, "the clusters numbered");
}

macro_rules! rewire_cases {
    ($($test:ident: $dataset:literal, $mode:literal, $layers:expr, $clusters:literal;)*) => {
        $(
            #[tokio::test]
            async fn $test() {
                rewire_case($dataset, $mode, $layers, $clusters).await;
            }
        )*
    };
}

rewire_cases! {
    tpch_tp1_single: "tpch", "tp1_single", [78, 77, 0, 0, 0, 0, 0], 33;
    tpch_tp1_rowgroup: "tpch", "tp1_rowgroup", [78, 77, 0, 0, 0, 0, 0], 33;
    tpch_tp4_single: "tpch", "tp4_single", [78, 77, 0, 149, 4, 1, 148], 33;
    tpch_tp4_rowgroup: "tpch", "tp4_rowgroup", [78, 77, 1, 149, 4, 1, 90], 33;
    tpch_tp4_sized: "tpch", "tp4_sized", [78, 77, 1, 149, 4, 1, 90], 33;
    tpcds_tp1_single: "tpcds", "tp1_single", [623, 599, 7, 0, 0, 0, 0], 221;
    tpcds_tp1_rowgroup: "tpcds", "tp1_rowgroup", [623, 599, 7, 0, 0, 0, 0], 221;
    tpcds_tp4_single: "tpcds", "tp4_single", [623, 609, 7, 1170, 416, 41, 1170], 221;
    tpcds_tp4_rowgroup: "tpcds", "tp4_rowgroup", [623, 609, 11, 1170, 416, 41, 601], 221;
    tpcds_tp4_sized: "tpcds", "tp4_sized", [623, 609, 11, 1170, 416, 41, 601], 221;
    pbench_tp1_single: "pbench", "tp1_single", [42, 41, 0, 0, 0, 0, 0], 34;
    pbench_tp1_rowgroup: "pbench", "tp1_rowgroup", [42, 41, 0, 0, 0, 0, 0], 34;
    pbench_tp4_single: "pbench", "tp4_single", [41, 40, 9, 70, 37, 0, 70], 33;
    pbench_tp4_rowgroup: "pbench", "tp4_rowgroup", [41, 40, 9, 70, 37, 0, 70], 33;
    pbench_tp4_sized: "pbench", "tp4_sized", [41, 40, 9, 70, 37, 0, 70], 33;
}
