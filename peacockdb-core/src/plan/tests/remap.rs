//! The remap of the loaders on its own, over a tree built here rather than translated: each
//! loader takes the target at its post-order position, and nothing else in the tree moves.

use std::sync::Arc;

use datafusion::arrow::datatypes::{DataType, Field, Schema as ArrowSchema};

use crate::plan::remap_loaders;
use crate::plan::{GpuEmpty, GpuLoadParquet, GpuNode, GpuUnion, PlanError};
use crate::plan::{RowGroupMeta, ScanMetadata, Schema};

fn one_column() -> Schema {
    Schema::new(Arc::new(ArrowSchema::new(vec![Field::new(
        "k",
        DataType::Int64,
        true,
    )])))
}

/// A loader over `survivors`, 100 bytes each, mapped as `mapping` says — the seed's mapping,
/// which the remap replaces.
fn load(table: &str, survivors: &[u32], mapping: Vec<Vec<Vec<u32>>>) -> Box<dyn GpuNode> {
    let scan = ScanMetadata {
        file: format!("/{table}.parquet"),
        groups: survivors
            .iter()
            .map(|index| RowGroupMeta {
                index: *index,
                rows: 10,
                bytes: 100,
                compressed_bytes: 0,
            })
            .collect(),
        can_be_null: vec![true],
    };
    Box::new(GpuLoadParquet::new(
        table.to_string(),
        vec![0],
        mapping,
        &scan,
        one_column(),
    ))
}

/// Three loaders and an empty relation between the first two: `a` on one lane over four row
/// groups pruning left at file indices 1, 3, 4 and 6; `b` on two lanes over six; `c` reading
/// none, as the translator maps it (#282).
fn tree(a: Vec<Vec<Vec<u32>>>, b: Vec<Vec<Vec<u32>>>) -> Box<dyn GpuNode> {
    Box::new(GpuUnion::new(
        vec![
            load("a", &[1, 3, 4, 6], a),
            Box::new(GpuEmpty::new(one_column())),
            load("b", &[0, 1, 2, 3, 4, 5], b),
            load("c", &[], vec![Vec::new()]),
        ],
        one_column(),
    ))
}

fn seed() -> Box<dyn GpuNode> {
    tree(
        vec![vec![vec![1], vec![3], vec![4], vec![6]]],
        vec![
            vec![vec![0], vec![1], vec![2]],
            vec![vec![3], vec![4], vec![5]],
        ],
    )
}

/// At 100 bytes a group, `a` at 200 packs two a batch and `b` at 300 a lane's three in one.
/// Any other order shows: `a` at 300 is `[1, 3, 4] [6]`, at 100 one group a batch; `b` at 200
/// is `[0, 1] [2]` a lane, at 100 one group a batch. `c` keeps its one lane of nothing.
#[test]
fn each_loader_is_mapped_again_at_its_own_target() {
    let remapped = remap_loaders(seed().as_ref(), &[200, 300, 100]).expect("remapped");
    let expected = tree(
        vec![vec![vec![1, 3], vec![4, 6]]],
        vec![vec![vec![0, 1, 2]], vec![vec![3, 4, 5]]],
    );
    assert_eq!(format!("{remapped:#?}"), format!("{expected:#?}"));
}

#[test]
fn a_count_of_targets_other_than_of_loaders_is_refused() {
    for targets in [&[200, 300][..], &[200, 300, 100, 400][..]] {
        match remap_loaders(seed().as_ref(), targets) {
            Err(PlanError::Invalid(what)) => assert!(
                what.contains(&format!("{} targets for 3 loaders", targets.len())),
                "{what}"
            ),
            Err(other) => panic!("{targets:?}: refused as {other:?}"),
            Ok(tree) => panic!("{targets:?}: remapped {tree:#?}"),
        }
    }
}
