//! The two one-row walls (`test_multijoin.py`): a cross join whose one-row relation a key or a
//! residual reads is a relation, and the order leaves the plan as written.

use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use super::{UNBOUNDED, logged};
use crate::optimizer::clusters;
use crate::optimizer::tests::toy::{Table, Toy, binary, coalesced, col, cross_join, fields_of};
use crate::optimizer::tests::toy::{fields_schema, hash_join, ints, project};
use crate::plan::RowInterval;
use crate::plan::{BinaryOp, GpuHashJoin, GpuLimit, GpuNode, JoinFilterColumn, JoinSide};

fn table(name: &'static str, column: &'static str, values: Vec<i64>) -> Table {
    let rows = values.len();
    (name, vec![(column, ints(values))], rows)
}

/// `table`'s first row, its column named `name`.
fn one_row(toy: &Toy, table: &str, name: &str) -> Box<dyn GpuNode> {
    let interval = RowInterval {
        skip: 0,
        fetch: Some(1),
    };
    let limited = Box::new(GpuLimit::new(coalesced(toy.scan(table, &["a"])), interval));
    project(limited, vec![(col(0, "a"), name, DataType::Int64)])
}

/// `tree` ordered at one lane: no cluster moves, so nothing replaces it.
fn kept(toy: &Toy, tree: &dyn GpuNode) {
    let (found, log) = logged(toy, tree, 1, UNBOUNDED);
    assert!(found.expect("the order").is_none(), "{log}");
}

/// cust ⋈ (m × ss) on c = sc, with `c > m` read from the one-row relation.
#[test]
fn a_residual_reading_a_one_row_relation_keeps_the_written_order() {
    let toy = Toy::new(
        "one_row_residual",
        vec![
            table("ms", "a", vec![1, 2, 3]),
            table("cust", "c", vec![1, 2, 3]),
            (
                "ss",
                vec![("sc", ints([1, 2, 2, 5])), ("q", ints([10, 20, 30, 40]))],
                4,
            ),
        ],
        &[],
    );
    let crossed = cross_join(one_row(&toy, "ms", "m"), toy.scan("ss", &["sc", "q"]), None);
    let build = coalesced(toy.scan("cust", &["c"]));
    let fields = [fields_of(build.as_ref()), fields_of(crossed.as_ref())].concat();
    let tree = Box::new(GpuHashJoin::new(
        build,
        crossed,
        JoinType::Inner,
        vec![(0, 1)],
        Some(binary(col(0, "c"), BinaryOp::Gt, col(1, "m"))),
        vec![
            JoinFilterColumn {
                side: JoinSide::Build,
                index: 0,
            },
            JoinFilterColumn {
                side: JoinSide::Probe,
                index: 0,
            },
        ],
        false,
        None,
        fields_schema(fields),
    ));
    let found = clusters(tree.as_ref()).expect("the clusters");
    assert_eq!(
        (found.clusters.len(), found.clusters[0].one_row_relations),
        (1, 0)
    );
    kept(&toy, tree.as_ref());
}

/// Admitted, t2 would join t1 only through the one-row count, and every order of the three
/// would cross the two.
#[test]
fn a_key_reading_a_one_row_relation_keeps_the_written_order() {
    let toy = Toy::new(
        "one_row_key",
        vec![
            table("t1", "a", vec![1, 2, 3]),
            table("t", "a", vec![1, 2]),
            table("t2", "b", (0..20).collect()),
        ],
        &[],
    );
    let crossed = coalesced(cross_join(
        toy.scan("t1", &["a"]),
        one_row(&toy, "t", "n"),
        None,
    ));
    let tree = hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        crossed,
        toy.scan("t2", &["b"]),
        None,
    );
    let found = clusters(tree.as_ref()).expect("the clusters");
    assert_eq!(
        (found.clusters.len(), found.clusters[0].one_row_relations),
        (1, 0)
    );
    kept(&toy, tree.as_ref());
}
