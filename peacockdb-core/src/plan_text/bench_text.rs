//! The benchmark record's text: the plan tree, and what each node's calls cost.
//!
//! A sibling of [`run_text`](super::run_text), not a mode of it: the two answer different
//! questions of one tree, written by different runs into different files, and share the node
//! line and the batch lists by calling one function each. The chosen run's `batch_rows` and
//! `batch_bytes` go beside the times because query-fuser sizes a batch of queries from the
//! bytes they hold, and only the timed run says what those were at sf40.
//!
//! Its tests are the driver's: rendering takes a run, and the mock backend is there.

use std::fmt::Write as _;

use super::LOAD_NODE;
use super::dag_walk;
use super::node_text::{join_parts, lanes_of, nested, node_line_parts};
use crate::executor::PlanIndex;
use crate::executor::{Measured, Measurements, RunReport};
use crate::plan::{GpuNode, PlanDag};

/// One call's device microseconds, as this file reports them.
///
/// `0` where no region answered for it: an entry nothing measured, or one the backend
/// served without crossing the ABI. (A journalled call with no region is not among them —
/// `join_regions` refuses that.) `1` where a region exists but its microseconds truncated
/// to zero: something ran on the device, and writing 0 would claim more than the clock can
/// say.
///
/// The one place the rule lives, so a node's total is the sum of the entries beside it by
/// construction rather than by two functions agreeing.
fn call_us(call: &Option<Measured>) -> u64 {
    match call {
        Some(time) if time.regions > 0 => time.device_us.max(1),
        _ => 0,
    }
}

/// The roots as they were timed: one node per line with the microseconds its calls spent on
/// the device beneath it, and the batches `report`, the same run, says it emitted.
pub(crate) fn render_timings_of_roots(
    roots: &[&dyn GpuNode],
    times: &Measurements,
    report: &RunReport,
) -> String {
    let dag = PlanDag::of(roots);
    dag_walk::render(&dag, &mut |at, indent, prefix, text| {
        let _ = writeln!(
            text,
            "{indent}{prefix}{}",
            join_parts(node_line_parts(dag.nodes[at].node))
        );
        // Lanes outermost and calls within, the nesting `batch_rows` and `partition_groups`
        // use. `time_us` is by driving lane and call, the batches by output lane and batch:
        // an accumulator makes many calls and emits one batch.
        let batches = &report.emitted[at];
        let _ = write!(
            text,
            "{indent}  time_us={} total_us={} batch_rows={} batch_bytes={}",
            time_lanes(times, at),
            total_of(times, at),
            lanes_of(batches, |batch| batch.rows),
            lanes_of(batches, |batch| batch.bytes as u64),
        );
        if let Some(executed) = &report.executed_groups[at] {
            let _ = write!(text, " executed_groups={}", nested(executed));
        }
        text.push('\n');
    })
}

/// `[[22,37,40],[55,1,30]]` — one list per driving lane, one entry per call that lane made.
///
/// A lane the node was never driven on renders `[]` rather than being left out: a routing
/// node the driver answers itself has as many empty lanes as it has, and dropping them
/// would make its four lanes read as none.
fn time_lanes(times: &Measurements, node: usize) -> String {
    let rendered: Vec<String> = times
        .lanes(node)
        .iter()
        .map(|lane| {
            let calls: Vec<String> = lane.iter().map(|call| call_us(call).to_string()).collect();
            format!("[{}]", calls.join(","))
        })
        .collect();
    format!("[{}]", rendered.join(","))
}

/// Every node's `total_us` added — the trailer's `device_us`, under the one rule above, so
/// the file's own arithmetic (Σ `total_us` == `device_us`) holds by construction.
pub(crate) fn timed_device_us(times: &Measurements) -> u64 {
    (0..times.nodes()).map(|node| total_of(times, node)).sum()
}

/// Every load node's `total_us` added, under the same rule as `device_us`: the trailer's
/// `load_us`. A plan with no loader (`GpuEmpty` answers from no file) loads for 0.
pub(crate) fn timed_load_us(root: &dyn GpuNode, times: &Measurements) -> u64 {
    timed_load_us_of_roots(&[root], times)
}

/// [`timed_load_us`] over several roots, a load they share once.
pub(crate) fn timed_load_us_of_roots(roots: &[&dyn GpuNode], times: &Measurements) -> u64 {
    let index = PlanIndex::build_roots(roots).expect("the roots the run was made over index");
    (0..index.nodes.len())
        .filter(|node| index.nodes[*node].node.name() == LOAD_NODE)
        .map(|node| total_of(times, node))
        .sum()
}

/// The node's whole device time: the entries above, added. A node that made no call at all
/// sums nothing and reports 0.
fn total_of(times: &Measurements, node: usize) -> u64 {
    times
        .lanes(node)
        .iter()
        .flat_map(|lane| lane.iter())
        .map(call_us)
        .sum()
}
