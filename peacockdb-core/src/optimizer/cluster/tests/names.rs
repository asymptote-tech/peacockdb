//! A relation's name: its table, ` (f)` where a filter of the query's lies on the way down, an
//! aggregate on what it reads, and a join written out with its build bracketed (`test_names.py`).

use datafusion::common::JoinType;

use super::{Join, coalesce, distinct, emit, found, int64, kept, not_null, scan};
use crate::optimizer::cluster::indexed::Indexed;
use crate::optimizer::cluster::names::relation_name;
use crate::optimizer::tests::toy::{binary, col, grouped, int};
use crate::plan::{BinaryOp, GpuNode, GpuUnion};

/// The name of the node at `at`, each join of a cluster named by its id.
fn name_at(tree: &dyn GpuNode, at: usize) -> String {
    let ix = Indexed::of(tree);
    let mut ids = vec![None; ix.nodes.len()];
    for cluster in found(tree) {
        for join in cluster.joins {
            ids[join] = Some(cluster.id);
        }
    }
    relation_name(&ix, at, &ids)
}

/// The name of `tree`, no join of it in a cluster: a join is written out.
fn described(tree: &dyn GpuNode) -> String {
    let ix = Indexed::of(tree);
    relation_name(&ix, 0, &vec![None; ix.nodes.len()])
}

/// `columns` of `table` where the last is 1.
fn filtered(table: &str, columns: &[&str]) -> Box<dyn GpuNode> {
    let last = columns.len() as u32 - 1;
    let predicate = binary(col(last, columns[last as usize]), BinaryOp::Eq, int(1));
    kept(scan(table, columns), predicate)
}

fn joined(
    join_type: JoinType,
    build: Box<dyn GpuNode>,
    probe: Box<dyn GpuNode>,
) -> Box<dyn GpuNode> {
    Join::on(join_type, &[(0, 0)]).over(build, probe)
}

#[test]
fn a_relation_is_its_table_marked_where_filtered_and_an_aggregate_names_the_cluster_under_it() {
    assert_eq!(described(scan("nation", &["n"]).as_ref()), "nation");
    assert_eq!(
        described(filtered("region", &["r", "x"]).as_ref()),
        "region (f)"
    );
    // A two-phase aggregate over a cluster of two scans, and a filter on its output: a HAVING.
    let partial = grouped(
        joined(JoinType::Inner, scan("a", &["k"]), scan("b", &["k"])),
        &[0],
    );
    let having = kept(
        distinct(emit(partial, &[0]), &[0]),
        binary(col(0, "k"), BinaryOp::Gt, int(3)),
    );
    // Both phases are one aggregate; the filter above it is on its output.
    assert_eq!(name_at(having.as_ref(), 0), "agg(MJ1) (f)");
    assert_eq!(name_at(having.as_ref(), 1), "agg(MJ1)");
    // Over no cluster, an aggregate names what it reads.
    let over_scan = distinct(filtered("lines", &["k", "d"]), &[0]);
    assert_eq!(described(over_scan.as_ref()), "agg(lines (f))");
    let union: Box<dyn GpuNode> = Box::new(GpuUnion::new(
        vec![scan("s", &["k"]), scan("w", &["k"])],
        int64(&["k"]),
    ));
    assert_eq!(described(union.as_ref()), "union(s, w)");
}

#[test]
fn a_join_is_written_with_its_build_bracketed_and_the_kind_sql_gives_its_preserved_side() {
    // customer left join orders, the orders building, under nation's filter joined to customer.
    let customers = joined(
        JoinType::Inner,
        filtered("nation", &["k", "x"]),
        scan("customer", &["k"]),
    );
    let left = joined(JoinType::Right, scan("orders", &["k"]), customers);
    assert_eq!(
        described(left.as_ref()),
        "([nation (f)] join customer) left join [orders]"
    );
    let kinds = [
        (JoinType::Inner, "[a] join b"),
        (JoinType::Left, "[a] left join b"),
        (JoinType::Right, "b left join [a]"),
        (JoinType::Full, "[a] full join b"),
        (JoinType::LeftSemi, "[a] semi join b"),
        (JoinType::RightSemi, "b semi join [a]"),
        (JoinType::LeftAnti, "[a] anti join b"),
        (JoinType::RightAnti, "b anti join [a]"),
        (JoinType::LeftMark, "[a] mark join b"),
    ];
    for (join_type, words) in kinds {
        let tree = joined(join_type, scan("a", &["k"]), scan("b", &["k"]));
        assert_eq!(described(tree.as_ref()), words, "{join_type:?}");
    }
    let crossed = super::cross(scan("a", &["k"]), scan("b", &["k"]), None);
    assert_eq!(described(crossed.as_ref()), "[a] cross join b");
    // A join on the build side is bracketed whole; a probe one is parenthesised.
    let nested = joined(
        JoinType::Inner,
        joined(JoinType::Inner, scan("a", &["k"]), scan("b", &["k"])),
        joined(JoinType::LeftSemi, scan("c", &["k"]), scan("d", &["k"])),
    );
    assert_eq!(
        described(nested.as_ref()),
        "[[a] join b] join ([c] semi join d)"
    );
}

/// `table(k, x)` shuffled on `k`, through the planner's `k IS NOT NULL` or a query's `x = 1`.
fn shuffled(table: &str, null_key: bool) -> Box<dyn GpuNode> {
    let filtered = match null_key {
        true => not_null(scan(table, &["k", "x"]), 0),
        false => filtered(table, &["k", "x"]),
    };
    coalesce(emit(filtered, &[0]))
}

#[test]
fn the_planner_s_null_key_filter_is_no_filter_in_a_name() {
    // As the cluster reads it: a NULL key the join drops matches nothing, so no row is filtered
    // out.
    let inner = joined(JoinType::Inner, shuffled("a", true), shuffled("b", false));
    assert_eq!(described(inner.as_ref()), "[a] join b (f)");
    // A Left join emits its build's unmatched rows: there the filter is the query's.
    let left = joined(JoinType::Left, shuffled("a", true), shuffled("b", true));
    assert_eq!(described(left.as_ref()), "[a (f)] left join b");
    // A side named on its own drops no key.
    assert_eq!(described(shuffled("a", true).as_ref()), "a (f)");
}
