//! The composite lists: one `table(col, col, …)` per line, sorted by table and then by the
//! columns as a set, and a set inserted where it sorts unless the list has it in another order.

use std::sync::Arc;

use datafusion::arrow::array::Int64Array;

use crate::stats::Method;
use crate::stats::analyze::{analyze, count_dataset};
use crate::stats::composites::CompositeList;
use crate::tests::parquet::{scratch, write_table};

const LIST: &str = "lineitem(l_partkey, l_suppkey)\nsupplier(s_suppkey, s_nationkey)\n";

#[test]
fn a_list_reads_back_as_written() {
    let list = CompositeList::parse(LIST).expect("a list");
    assert_eq!(list.text(), LIST);
    assert_eq!(
        list.sets_of("supplier"),
        [vec!["s_suppkey".to_string(), "s_nationkey".to_string()]]
    );
    assert!(list.sets_of("orders").is_empty());
    assert_eq!(CompositeList::parse("").expect("empty").text(), "");
}

#[test]
fn an_unsorted_repeated_or_malformed_list_is_refused() {
    for refused in [
        "supplier(s_suppkey, s_nationkey)\nlineitem(l_partkey, l_suppkey)\n",
        "t(b, c)\nt(a, d)\n",
        "t(a, b)\nt(b, a)\n",
        "t(a)\n",
        "t(a, a)\n",
        "t a, b\n",
        "t(a, b\n",
        "t(a, b)",
    ] {
        assert!(
            CompositeList::parse(refused).is_err(),
            "{refused:?} was read"
        );
    }
}

#[test]
fn a_set_is_inserted_where_it_sorts_unless_listed_in_any_order() {
    let mut list = CompositeList::parse(LIST).expect("a list");
    assert!(!list.insert("supplier", &["s_nationkey", "s_suppkey"]));
    assert!(list.insert("orders", &["o_orderkey", "o_custkey"]));
    assert!(list.insert("lineitem", &["l_orderkey", "l_linenumber"]));
    assert_eq!(
        list.text(),
        "lineitem(l_orderkey, l_linenumber)\nlineitem(l_partkey, l_suppkey)\n\
         orders(o_orderkey, o_custkey)\nsupplier(s_suppkey, s_nationkey)\n"
    );
}

#[test]
fn a_table_or_column_the_data_lacks_is_an_error() {
    let dir = scratch("composites_lacking").join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    let column = Arc::new(Int64Array::from(vec![1, 2]));
    write_table(&dir, "t", vec![("a", column.clone()), ("b", column)], 8);
    for (list, named) in [("t(a, z)\n", "z"), ("u(a, b)\n", "u")] {
        let list = CompositeList::parse(list).expect("a list");
        let refused = count_dataset(&dir, Method::Exact, &list)
            .err()
            .expect("refused");
        assert!(refused.contains(named), "{refused}");
    }
}

/// `--asked` counts with the inserted list in memory and writes it only beside a written sidecar:
/// a logged set the data lacks leaves both files as they were.
#[test]
fn an_asked_set_the_data_lacks_leaves_the_list_as_it_was() {
    let root = scratch("composites_asked_lacking");
    let dir = root.join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    let column = Arc::new(Int64Array::from(vec![1, 2]));
    write_table(&dir, "t", vec![("a", column.clone()), ("b", column)], 8);
    let (list, log, out) = (
        root.join("toy.composites"),
        root.join("decisions.txt"),
        root.join("toy.sf1.json"),
    );
    std::fs::write(&list, "").expect("the list");
    std::fs::write(&log, "rules=order\nasked cluster=MJ1 table=t columns=a,z\n").expect("the log");
    let refused = analyze(&dir, Method::Exact, Some(&out), Some(&list), Some(&log))
        .err()
        .expect("refused");
    assert!(refused.contains("names no flat column z"), "{refused}");
    assert_eq!(std::fs::read_to_string(&list).expect("the list"), "");
    assert!(!out.exists());
}
