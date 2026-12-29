//! Rule R's steps 1 and 2 over toy datasets whose sidecar lacks a column: which cluster is
//! pinned, and on which lack.

use datafusion::common::JoinType;

use super::Join;
use crate::optimizer::tests::toy::{Table, Toy, binary, col, filter, grouped, hash_join, int};
use crate::optimizer::tests::toy::{ints, like, strings, unload};
use crate::optimizer::{Fact, Lack, Tree, clusters};
use crate::plan::{BinaryOp, GpuNode, JoinSide};
use crate::stats::{FooterCache, StatisticsCatalog};

/// The tables written and counted, then `dropped` taken out of the sidecar.
fn lacking(name: &str, tables: Vec<Table>, dropped: &[(&str, &str)]) -> Toy {
    let toy = Toy::new(name, tables, &[]);
    let sidecar = toy
        .dir
        .parent()
        .expect("a parent")
        .join("stats/toy.sf1.json");
    let text = std::fs::read_to_string(&sidecar).expect("the sidecar");
    let mut json: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    for (table, column) in dropped {
        let columns = json["tables"][*table]["columns"]
            .as_object_mut()
            .expect("the table's columns");
        assert!(columns.remove(*column).is_some(), "{table}.{column}");
    }
    std::fs::write(&sidecar, json.to_string()).expect("the sidecar");
    Toy {
        catalog: StatisticsCatalog::open_beside(&toy.dir).expect("the catalog"),
        footers: FooterCache::new(),
        dir: toy.dir,
    }
}

fn table(name: &'static str, columns: &[&'static str]) -> Table {
    let columns = (columns.iter())
        .map(|column| (*column, ints((0..10).map(|v| v % 5))))
        .collect();
    (name, columns, 10)
}

/// Each cluster's lack once rule R has read `tree`'s estimate.
fn pinned(toy: &Toy, tree: &dyn GpuNode) -> Vec<Option<Lack>> {
    let mut found = clusters(tree).expect("the clusters");
    found.pin(&toy.estimate(tree));
    found
        .clusters
        .into_iter()
        .map(|cluster| cluster.lack)
        .collect()
}

fn column(table: &str, column: &str) -> Option<Lack> {
    Some(Lack::Column {
        table: table.to_string(),
        column: column.to_string(),
    })
}

fn greater(at: u32, name: &str) -> crate::plan::Expr {
    binary(col(at, name), BinaryOp::Gt, int(1))
}

#[test]
fn a_key_that_lacks_pins_the_cluster_to_its_written_order() {
    let toy = lacking(
        "key",
        vec![table("t", &["a", "b"]), table("u", &["c"])],
        &[("t", "b")],
    );
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        toy.scan("t", &["a", "b"]),
        toy.scan("u", &["c"]),
        None,
    ));
    let mut found = clusters(tree.as_ref()).expect("the clusters");
    found.pin(&toy.estimate(tree.as_ref()));
    let cluster = &found.clusters[0];
    assert_eq!(cluster.lack, column("t", "b"));
    let written = Tree::Join(Box::new(Tree::Relation(0)), Box::new(Tree::Relation(1)));
    assert_eq!(cluster.written, written);
    assert_eq!(
        found.text(),
        "cluster MJ1 walled t.b\n  relation 0 t\n  relation 1 u\n  condition - -\n  order (0 1)\n"
    );
    let fact = Fact::cluster(cluster);
    assert_eq!(
        fact,
        Fact::new("cluster")
            .with("id", "MJ1")
            .with("relations", "0,1")
            .with("lacks", "t.b")
    );
}

#[test]
fn of_two_lacking_keys_the_first_edge_s_is_named() {
    let tables = vec![
        table("t", &["a", "b"]),
        table("u", &["c"]),
        table("v", &["e"]),
    ];
    let toy = lacking("first", tables, &[("u", "c"), ("t", "a")]);
    let lower = hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        toy.scan("t", &["a", "b"]),
        toy.scan("u", &["c"]),
        None,
    );
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        lower,
        toy.scan("v", &["e"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [column("u", "c")]);
}

#[test]
fn a_mirrored_join_names_its_probe_s_key_first() {
    let toy = lacking(
        "mirrored",
        vec![table("t", &["b"]), table("u", &["c"])],
        &[("t", "b"), ("u", "c")],
    );
    let tree = unload(hash_join(
        JoinType::RightSemi,
        vec![(0, 0)],
        toy.scan("t", &["b"]),
        toy.scan("u", &["c"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [column("u", "c")]);
}

#[test]
fn a_lacking_key_is_named_before_a_lacking_filter_column() {
    let toy = lacking(
        "keys_first",
        vec![table("t", &["a", "b"]), table("u", &["c"])],
        &[("t", "a"), ("t", "b")],
    );
    let filtered = filter(toy.scan("t", &["a", "b"]), greater(0, "a"), None);
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(1, 0)],
        filtered,
        toy.scan("u", &["c"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [column("t", "b")]);
}

#[test]
fn a_lacking_filter_column_is_read_on_the_filter_s_input() {
    let toy = lacking(
        "filter",
        vec![table("t", &["a", "b"]), table("u", &["c"])],
        &[("t", "a")],
    );
    let filtered = filter(toy.scan("t", &["a", "b"]), greater(0, "a"), Some(vec![1]));
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        filtered,
        toy.scan("u", &["c"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [column("t", "a")]);
}

#[test]
fn a_like_over_a_lacking_column_pins_its_cluster() {
    let t: Table = (
        "t",
        vec![
            ("a", ints(0..10)),
            ("s", strings((0..10).map(|v| format!("s{v}")))),
        ],
        10,
    );
    let toy = lacking("like", vec![t, table("u", &["c"])], &[("t", "s")]);
    let filtered = filter(
        toy.scan("t", &["a", "s"]),
        like(col(1, "s"), "%1", false),
        Some(vec![0]),
    );
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        filtered,
        toy.scan("u", &["c"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [column("t", "s")]);
}

#[test]
fn a_lacking_filter_column_under_an_aggregate_pins_the_outer_and_the_nested_cluster() {
    let tables = vec![
        table("t", &["a"]),
        table("u", &["k", "f"]),
        table("v", &["k2"]),
    ];
    let toy = lacking("nested", tables, &[("u", "f")]);
    let filtered = filter(toy.scan("u", &["k", "f"]), greater(1, "f"), Some(vec![0]));
    let nested = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        filtered,
        toy.scan("v", &["k2"]),
        None,
    );
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("t", &["a"]),
        grouped(nested, &[0]),
        None,
    ));
    assert_eq!(
        pinned(&toy, tree.as_ref()),
        [column("u", "f"), column("u", "f")]
    );
}

#[test]
fn a_column_only_a_residual_reads_pins_nothing() {
    let toy = lacking(
        "residual",
        vec![table("t", &["a", "b"]), table("u", &["c", "d"])],
        &[("t", "b")],
    );
    let residual = binary(col(0, "b"), BinaryOp::Gt, col(1, "d"));
    let joined = Join::on(JoinType::Inner, &[(0, 0)])
        .residual(residual, &[(JoinSide::Build, 1), (JoinSide::Probe, 1)])
        .over(toy.scan("t", &["a", "b"]), toy.scan("u", &["c", "d"]));
    let tree = unload(joined);
    assert_eq!(pinned(&toy, tree.as_ref()), [None]);
}

#[test]
fn a_group_key_over_a_lacking_column_is_no_lack() {
    let toy = lacking(
        "group_key",
        vec![table("t", &["a", "b"]), table("u", &["c"])],
        &[("t", "b")],
    );
    let keys = grouped(toy.scan("t", &["a", "b"]), &[1]);
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        keys,
        toy.scan("u", &["c"]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [None]);
}

#[test]
fn of_two_clusters_only_the_lacking_one_is_pinned() {
    let tables = vec![table("t", &["a"]), table("u", &["k"]), table("v", &["k2"])];
    let toy = lacking("one_of_two", tables, &[("u", "k")]);
    let nested = hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("u", &["k"]),
        toy.scan("v", &["k2"]),
        None,
    );
    let tree = unload(hash_join(
        JoinType::Inner,
        vec![(0, 0)],
        toy.scan("t", &["a"]),
        grouped(nested, &[0]),
        None,
    ));
    assert_eq!(pinned(&toy, tree.as_ref()), [None, column("u", "k")]);
}
