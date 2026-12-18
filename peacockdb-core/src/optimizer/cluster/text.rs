//! The cluster text: one block per cluster in stage F's grammar
//! (`scripts/exec_model/optimizer/stages.py`, `render_ordered`), less the `asked` line, which is
//! join-order's.

use std::fmt::Write as _;

use crate::optimizer::{Cluster, Clusters, Lack, Tree};

pub(crate) fn text(clusters: &Clusters) -> String {
    let mut out = String::new();
    for cluster in &clusters.clusters {
        let verdict = match &cluster.lack {
            None => "written".to_string(),
            Some(lack) => format!("walled {}", lacked(lack)),
        };
        let _ = writeln!(out, "cluster MJ{} {verdict}", cluster.id);
        for relation in &cluster.relations {
            let _ = writeln!(
                out,
                "  relation {} {}",
                ordinal(relation.ordinal),
                relation.name
            );
        }
        let condition = match cluster.condition {
            None => "- -",
            Some(true) => "sampled fired",
            Some(false) => "sampled held",
        };
        let _ = writeln!(out, "  condition {condition}");
        let _ = writeln!(out, "  order {}", order(&cluster.written, cluster));
    }
    out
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
