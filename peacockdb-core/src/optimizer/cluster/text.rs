//! The cluster text: one block per cluster in stage F's grammar
//! (`scripts/exec_model/optimizer/stages.py`, `render_ordered`), less the `asked` line, and in
//! stage O's, with the verdict, the `asked` line and the chosen order.

use std::fmt::Write as _;

use crate::optimizer::{Cluster, Clusters, Lack, Tree, Verdict};

pub(crate) fn text(clusters: &Clusters) -> String {
    let mut out = String::new();
    for cluster in &clusters.clusters {
        let verdict = match &cluster.lack {
            None => "written".to_string(),
            Some(lack) => format!("walled {}", lacked(lack)),
        };
        block(&mut out, cluster, &verdict, None, &cluster.written);
    }
    out
}

pub(crate) fn ordered_text(clusters: &Clusters) -> String {
    let mut out = String::new();
    for cluster in &clusters.clusters {
        let verdict = match (cluster.verdict(), &cluster.lack) {
            (Some(Verdict::Walled), Some(lack)) => format!("walled {}", lacked(lack)),
            (Some(Verdict::Reordered), _) => "reordered".to_string(),
            (Some(Verdict::Kept), _) => "kept".to_string(),
            _ => "written".to_string(),
        };
        let asked: Vec<String> = cluster.asked.iter().map(lacked).collect();
        let asked = match asked.is_empty() {
            true => "-".to_string(),
            false => asked.join(" "),
        };
        let tree = cluster
            .chosen
            .as_ref()
            .map_or(&cluster.written, |c| &c.tree);
        block(&mut out, cluster, &verdict, Some(&asked), tree);
    }
    out
}

fn block(out: &mut String, cluster: &Cluster, verdict: &str, asked: Option<&str>, tree: &Tree) {
    let _ = writeln!(out, "cluster MJ{} {verdict}", cluster.id);
    for relation in &cluster.relations {
        let _ = writeln!(
            out,
            "  relation {} {}",
            ordinal(relation.ordinal),
            relation.name
        );
    }
    if let Some(asked) = asked {
        let _ = writeln!(out, "  asked {asked}");
    }
    let condition = match cluster.condition {
        None => "- -",
        Some(true) => "sampled fired",
        Some(false) => "sampled held",
    };
    let _ = writeln!(out, "  condition {condition}");
    let _ = writeln!(out, "  order {}", order(tree, cluster));
}

/// A lack as stage O names it: `<table>.<column>`, or a set `<table>(<a>, <b>)`.
fn lacked(lack: &Lack) -> String {
    match lack {
        Lack::Column { table, column } => format!("{table}.{column}"),
        Lack::Set { table, columns } => format!("{table}({})", columns.join(", ")),
    }
}

fn ordinal(ordinal: Option<usize>) -> String {
    ordinal.map_or("-".to_string(), |o| o.to_string())
}

/// Over relation ordinals: an ordinal, or `(<build> <probe>)`.
fn order(tree: &Tree, cluster: &Cluster) -> String {
    match tree {
        Tree::Relation(at) => ordinal(cluster.relations[*at].ordinal),
        Tree::Join(build, probe) => {
            format!("({} {})", order(build, cluster), order(probe, cluster))
        }
    }
}
