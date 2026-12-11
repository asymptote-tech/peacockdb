//! What `Estimator::new` refuses: a node only a fused plan holds, a footer that cannot be read.
//! And what it estimates without: a column the sidecar has no NDV for, or a table it refuses,
//! is lacking, its NDV its rows.

use datafusion::parquet::file::properties::WriterProperties;

use super::{Table, Toy, ints, unload, write_parquet_with};
use crate::optimizer::Column;
use crate::plan::{GpuLoadParquet, GpuNode, PlanError, SharedSource, new_hold_buffer};
use crate::stats::{FooterCache, StatisticsCatalog};

fn toy(name: &str) -> Toy {
    let tables: Vec<Table> = vec![(
        "t",
        vec![("a", ints(0..10)), ("b", ints([0, 1].repeat(5)))],
        1 << 20,
    )];
    Toy::new(name, tables, &[])
}

/// `toy` with its catalog opened again over what its directory holds now.
fn reopened(toy: Toy) -> Toy {
    Toy {
        catalog: StatisticsCatalog::open_beside(&toy.dir).expect("the catalog"),
        footers: FooterCache::new(),
        dir: toy.dir,
    }
}

fn lacking_of(column: &Column) -> Option<(&str, &str)> {
    (column.lacking.as_ref()).map(|l| (l.table.as_str(), l.column.as_str()))
}

#[test]
fn a_shared_source_is_unsupported() {
    let toy = toy("shared_source");
    let load = (toy.scan("t", &["a"]).into_any_box())
        .downcast::<GpuLoadParquet>()
        .expect("a loader");
    let shared: Box<dyn GpuNode> = Box::new(SharedSource::new(*load));
    let found = toy.try_estimate(unload(shared).as_ref(), None);
    assert!(
        matches!(found, Err(PlanError::Unsupported(_))),
        "{:?}",
        found.err()
    );
}

#[test]
fn a_hold_buffer_is_unsupported() {
    let toy = toy("hold_buffer");
    let held: Box<dyn GpuNode> = Box::new(new_hold_buffer(toy.scan("t", &["a"])));
    let found = toy.try_estimate(unload(held).as_ref(), None);
    assert!(
        matches!(found, Err(PlanError::Unsupported(_))),
        "{:?}",
        found.err()
    );
}

#[test]
fn a_footer_that_cannot_be_read_is_invalid() {
    let toy = toy("truncated");
    let tree = unload(toy.scan("t", &["a"]));
    let path = toy.dir.join("t.parquet");
    let bytes = std::fs::read(&path).unwrap();
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    let found = toy.try_estimate(tree.as_ref(), None);
    assert!(
        matches!(found, Err(PlanError::Invalid(_))),
        "{:?}",
        found.err()
    );
}

#[test]
fn a_column_the_sidecar_has_no_ndv_for_is_lacking() {
    let toy = toy("no_ndv");
    let sidecar = toy.dir.parent().unwrap().join("stats/toy.sf1.json");
    let text = std::fs::read_to_string(&sidecar).unwrap();
    let mut json: serde_json::Value = serde_json::from_str(&text).unwrap();
    let columns = json["tables"]["t"]["columns"]
        .as_object_mut()
        .expect("t's columns");
    assert!(columns.remove("b").is_some());
    std::fs::write(&sidecar, json.to_string()).unwrap();
    let toy = reopened(toy);
    let found = toy.estimate(toy.scan("t", &["a", "b"]).as_ref());
    let (counted, lacking) = (&found.at(0).columns[0], &found.at(0).columns[1]);
    assert_eq!((lacking_of(counted), counted.ndv), (None, 10.0));
    assert_eq!(lacking_of(lacking), Some(("t", "b")));
    assert_eq!((lacking.lineage.is_none(), lacking.ndv), (true, 10.0));
}

#[test]
fn every_column_of_a_table_the_catalog_refuses_is_lacking() {
    let toy = toy("refused");
    let rewritten = vec![("a", ints(0..12)), ("b", ints([0, 1].repeat(6)))];
    write_parquet_with(&toy.dir, "t", rewritten, WriterProperties::new());
    let toy = reopened(toy);
    let found = toy.estimate(toy.scan("t", &["a", "b"]).as_ref());
    assert_eq!(found.at(0).rows, 12.0);
    for (column, name) in found.at(0).columns.iter().zip(["a", "b"]) {
        assert_eq!(lacking_of(column), Some(("t", name)));
        assert_eq!((column.lineage.is_none(), column.ndv), (true, 12.0));
    }
}
