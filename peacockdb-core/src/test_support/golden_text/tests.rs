//! The run text's reader, over literal sections.

use super::{nested_groups, parse_run_section, planned_node_lines};

/// A pruned load: its node line keeps the planned mapping, its figure line the executed one.
const PRUNED: &str = "\
early_exit=none
GpuUnload: output_rows=3, output_bytes=24
  in_rows=[[3]] batch_rows=[[3]] batch_bytes=[[24]]
  GpuLoadParquet: table=a, projections=[a@0], partition_groups=[[[0,1]],[[2]]], lanes=2, \
batches=multiple, output_rows=3, output_bytes=24
    in_rows=[] batch_rows=[[3],[]] batch_bytes=[[24],[]] executed_groups=[[[1]],[]]
";

#[test]
fn a_loads_executed_mapping_is_read_from_its_figure_line() {
    let (_, nodes) = parse_run_section(PRUNED);
    assert_eq!(nodes[0].executed_groups, None);
    assert_eq!(nodes[1].executed_groups, Some(vec![vec![vec![1]], vec![]]));
    assert_eq!(nodes[1].batch_rows, vec![vec![3], vec![]]);
}

#[test]
fn three_levels_read_lanes_then_batches_then_groups() {
    assert_eq!(
        nested_groups("[[[0,1],[2]],[],[[3]]]"),
        vec![vec![vec![0, 1], vec![2]], vec![], vec![vec![3]]]
    );
    assert_eq!(nested_groups("[[],[]]"), vec![Vec::<Vec<u32>>::new(); 2]);
    assert_eq!(nested_groups("[[[]]]"), vec![vec![Vec::<u32>::new()]]);
}

#[test]
fn a_node_line_keeps_what_the_plan_fixes() {
    assert_eq!(
        planned_node_lines(PRUNED),
        vec![
            "GpuUnload: ",
            "  GpuLoadParquet: table=a, projections=[a@0], partition_groups=[[[0,1]],[[2]]], \
             lanes=2, batches=multiple",
        ]
    );
}

#[test]
fn a_marker_has_no_node_line() {
    assert!(planned_node_lines("skipped: not enabled at this mode\n").is_empty());
}
