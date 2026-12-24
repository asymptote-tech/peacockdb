use super::*;

/// Row groups with the file indices they would have after pruning dropped groups 0
/// and 3 — the mapping carries file indices, never positions in the survivor list.
fn pruned(sizes: &[(u64, u64)]) -> Vec<RowGroupMeta> {
    let skipped = [0, 3];
    (0..)
        .filter(|i| !skipped.contains(i))
        .zip(sizes)
        .map(|(index, &(rows, bytes))| RowGroupMeta { index, rows, bytes, compressed_bytes: 0 })
        .collect()
}

fn uniform(count: usize, rows: u64) -> Vec<RowGroupMeta> {
    (0..count as u32)
        .map(|index| RowGroupMeta {
            index,
            rows,
            bytes: rows * 4,
            compressed_bytes: 0,
        })
        .collect()
}

fn lane_rows(survivors: &[RowGroupMeta], mapping: &[Vec<Vec<u32>>]) -> Vec<u64> {
    mapping
        .iter()
        .map(|batches| {
            batches
                .iter()
                .flatten()
                .map(|g| survivors.iter().find(|m| m.index == *g).unwrap().rows)
                .sum()
        })
        .collect()
}

#[test]
fn fewer_survivors_than_lanes_leaves_lanes_empty() {
    let survivors = uniform(2, 100);
    let mapping = partition(&survivors, 4, Batching::Off).unwrap();
    assert_eq!(mapping, vec![vec![vec![0]], vec![vec![1]], vec![], vec![]]);
}

#[test]
fn three_lanes_take_contiguous_chunks_of_the_survivors() {
    let survivors = uniform(6, 100);
    let mapping = partition(&survivors, 3, Batching::Off).unwrap();
    assert_eq!(
        mapping,
        vec![vec![vec![0, 1]], vec![vec![2, 3]], vec![vec![4, 5]]]
    );
}

#[test]
fn batching_per_row_group_is_one_batch_per_group() {
    let survivors = pruned(&[(10, 40), (10, 500), (10, 30)]);
    let mapping = partition(&survivors, 1, Batching::PerRowGroup).unwrap();
    // The finest the mapping can express, and it needs no target to express it.
    assert_eq!(mapping, vec![vec![vec![1], vec![2], vec![4]]]);
}

#[test]
fn a_row_group_over_target_is_its_own_batch() {
    let survivors = pruned(&[(10, 40), (10, 500), (10, 30), (10, 30)]);
    let mapping = partition(
        &survivors,
        1,
        Batching::Sized {
            target_batch_bytes: 100,
        },
    )
    .unwrap();
    assert_eq!(mapping, vec![vec![vec![1], vec![2], vec![4, 5]]]);
}

#[test]
fn batching_off_is_one_batch_per_chunk() {
    let survivors = pruned(&[(10, 4_000), (10, 4_000), (10, 4_000), (10, 4_000)]);
    let mapping = partition(&survivors, 2, Batching::Off).unwrap();
    assert_eq!(mapping, vec![vec![vec![1, 2]], vec![vec![4, 5]]]);
    assert!(mapping.iter().all(|batches| batches.len() == 1));
}

#[test]
fn an_empty_survivor_set_is_an_error_rather_than_an_empty_map() {
    let err = partition(&[], 4, Batching::Off).unwrap_err();
    assert!(matches!(err, PlanError::Invalid(_)), "{err}");
    assert!(partition(&uniform(2, 10), 0, Batching::Off).is_err());
}

/// The bound holds for what a parquet writer emits: one row-group size per file and a
/// short last group. It is not universal — contiguity is the stronger rule, so row
/// groups differing by orders of magnitude inside one file can beat it.
#[test]
fn lane_rows_differ_by_at_most_one_row_group() {
    for groups in 1..=12usize {
        for tail in [1, 7_431, 122_880] {
            for lanes in 1..=groups {
                let mut survivors = uniform(groups, 122_880);
                survivors.last_mut().unwrap().rows = tail;
                let mapping = partition(&survivors, lanes, Batching::Off).unwrap();

                let rows = lane_rows(&survivors, &mapping);
                let spread = rows.iter().max().unwrap() - rows.iter().min().unwrap();
                let largest = survivors.iter().map(|g| g.rows).max().unwrap();
                assert!(
                    spread <= largest,
                    "{groups} groups (tail {tail}) over {lanes} lanes: \
                     spread {spread} exceeds one row group"
                );
            }
        }
    }
}

/// The mapping for a known input, pinned. A pure function called twice cannot show
/// determinism, so what this asserts is the mapping itself: a policy change moves it.
#[test]
fn the_mapping_for_a_known_input_is_pinned() {
    let survivors = pruned(&[(90, 900), (10, 100), (50, 500), (50, 500), (30, 300)]);
    let batching = Batching::Sized {
        target_batch_bytes: 600,
    };
    let expected = vec![vec![vec![1], vec![2]], vec![vec![4], vec![5], vec![6]]];
    assert_eq!(partition(&survivors, 2, batching).unwrap(), expected);
}

// -- the batch shape of a pruned load ----------------------------------------------

/// Four lanes of two row groups each, as the single mode maps eight uniform groups.
fn single_over_four() -> Vec<Vec<Vec<u32>>> {
    partition(&uniform(8, 100), 4, Batching::Off).unwrap()
}

#[test]
fn a_pruned_single_load_is_partitioned_again_over_its_lanes() {
    let shape = batch_shape(
        &single_over_four(),
        &uniform(8, 100),
        Batching::Off,
        &[2, 3, 6],
    );
    assert_eq!(
        shape.unwrap(),
        vec![vec![vec![2]], vec![vec![3]], vec![vec![6]], vec![]]
    );
}

#[test]
fn a_pruned_row_group_load_is_partitioned_again_one_batch_per_group() {
    let survivors = uniform(8, 100);
    let planned = partition(&survivors, 2, Batching::PerRowGroup).unwrap();
    let shape = batch_shape(&planned, &survivors, Batching::PerRowGroup, &[0, 5, 6, 7]);
    assert_eq!(
        shape.unwrap(),
        vec![vec![vec![0], vec![5]], vec![vec![6], vec![7]]]
    );
}

#[test]
fn a_pruned_sized_load_keeps_each_batch_less_its_dropped_groups() {
    let planned = vec![vec![vec![0, 1], vec![2]], vec![vec![3], vec![4, 5]]];
    let sized = Batching::Sized {
        target_batch_bytes: 800,
    };
    let shape = batch_shape(&planned, &uniform(6, 100), sized, &[1, 2, 5]);
    assert_eq!(shape.unwrap(), vec![vec![vec![1], vec![2]], vec![vec![5]]]);
}

#[test]
fn a_sized_batch_emptied_by_pruning_is_dropped_and_its_lane_may_empty() {
    let planned = vec![vec![vec![0, 1], vec![2]], vec![vec![3], vec![4, 5]]];
    let sized = Batching::Sized {
        target_batch_bytes: 800,
    };
    let shape = batch_shape(&planned, &uniform(6, 100), sized, &[3]);
    assert_eq!(shape.unwrap(), vec![vec![], vec![vec![3]]]);
}

#[test]
fn no_survivors_keeps_the_lane_count_with_every_lane_empty() {
    let sized = Batching::Sized {
        target_batch_bytes: 800,
    };
    for batching in [Batching::Off, Batching::PerRowGroup, sized] {
        let shape = batch_shape(&single_over_four(), &uniform(8, 100), batching, &[]);
        assert_eq!(
            shape.unwrap(),
            vec![Vec::<Vec<u32>>::new(); 4],
            "{batching:?}"
        );
    }
}

/// A limited scan's mapping is a prefix of what it could read: a kept group past it stays
/// unread, since the shape is made from the planned mapping.
#[test]
fn a_kept_group_outside_the_planned_mapping_is_not_read() {
    let survivors = uniform(8, 100);
    let planned = partition(&survivors[..4], 2, Batching::Off).unwrap();
    let shape = batch_shape(&planned, &survivors, Batching::Off, &[1, 2, 6]);
    assert_eq!(shape.unwrap(), vec![vec![vec![1]], vec![vec![2]]]);
}

#[test]
fn a_kept_group_the_survivors_lack_is_refused_naming_the_group() {
    let shape = batch_shape(
        &single_over_four(),
        &uniform(6, 100),
        Batching::Off,
        &[2, 7],
    );
    match shape {
        Err(PlanError::Invalid(said)) => assert!(said.contains("row group 7"), "{said}"),
        other => panic!("expected the group to be refused, got {other:?}"),
    }
}
