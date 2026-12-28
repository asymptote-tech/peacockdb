//! Rule R (design section 3.5; `scripts/exec_model/optimizer/rule_r.py`, `_lack`): steps 1 and 2
//! over the written estimate, step 3 over the sets the order asked, and condition 1 (design
//! section 4.3).

use crate::optimizer::{Ask, Cluster, Clusters, Column, Estimator, Lack, Resolution};

/// Step 3: the asks not counted are the asked sets, in ask order, and where steps 1 and 2 found
/// no lack, the first unknown one is the cluster's lack. A key or a bounded set walls nothing.
pub(crate) fn asked_by(cluster: &mut Cluster, asks: &[Ask]) {
    let set = |ask: &Ask| Lack::Set {
        table: ask.table.clone(),
        columns: ask.columns.clone(),
    };
    cluster.asked = (asks.iter())
        .filter(|ask| !matches!(ask.resolution, Resolution::Counted(_)))
        .map(set)
        .collect();
    if cluster.lack.is_none() {
        cluster.lack = (asks.iter())
            .find(|ask| ask.resolution == Resolution::Unknown)
            .map(set);
    }
}

/// The first lack, the search stopping there: each key column of each edge in edge order, the
/// left of each pair first, on its relation root's estimate; then each column a filter under the
/// relations names, on the filter's input. A residual's columns are not read.
pub(crate) fn pin(clusters: &mut Clusters, planned: &Estimator<'_>) {
    for cluster in &mut clusters.clusters {
        let keys = (cluster.edges.iter())
            .flat_map(|edge| &edge.keys)
            .flat_map(|(left, right)| [left, right])
            .map(|column| {
                let root = cluster.relations[column.relation].root;
                (root, column.ordinal)
            });
        let filters = (cluster.filters.iter())
            .flat_map(|(input, columns)| columns.iter().map(move |&column| (*input, column)));
        cluster.lack = keys
            .chain(filters)
            .find_map(|(at, ordinal)| lack_of(&planned.at(at).columns[ordinal as usize]));
    }
}

fn lack_of(column: &Column) -> Option<Lack> {
    let lineage = column.lacking.as_ref()?;
    Some(Lack::Column {
        table: lineage.table.clone(),
        column: lineage.column.clone(),
    })
}

/// Fired where any relation root's default marks differ between the two estimates.
pub(crate) fn condition(clusters: &mut Clusters, planned: &Estimator<'_>, bare: &Estimator<'_>) {
    for cluster in &mut clusters.clusters {
        let fired = (cluster.relations.iter())
            .any(|relation| planned.at(relation.root).marks != bare.at(relation.root).marks);
        cluster.condition = Some(fired);
    }
}
