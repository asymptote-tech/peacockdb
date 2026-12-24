//! A join's build as one moment: the gate that holds every lane's `SetBuild` until each lane
//! has a batch or a done slot, and the [`BuildDone`] an observer sees at that step.
//!
//! A child of `partitioned` so it reads the driver's own fields.

use std::collections::BTreeSet;

use super::Driver;
use crate::executor::driver::StepError;
use crate::executor::driver::single_partition::BUILD_SLOT;
use crate::executor::{
    AbiCalls, Backend, Batch, BuildDone, BuildLane, CallKind, ObserverCalls, ObserverCounts,
    RunError, RunObserver, StopPoint,
};
use crate::plan::{ExecutorCategory, NodeRef, as_node_ref};

/// The observer of a run, and what it has done so far.
pub(crate) struct Observing<'a, B: Backend> {
    observer: &'a mut dyn RunObserver<B>,
    /// Per node, whether it is a join whose `BuildDone` has fired.
    fired: Vec<bool>,
    /// Per node, the row groups a load keeps once every prune of it so far is applied.
    pub(crate) kept: Vec<Option<Vec<u32>>>,
    pub(crate) calls: Vec<ObserverCalls>,
    pub(crate) counts: ObserverCounts,
}

impl<'a, B: Backend> Observing<'a, B> {
    pub(crate) fn new(observer: &'a mut dyn RunObserver<B>, nodes: usize) -> Self {
        Self {
            observer,
            fired: vec![false; nodes],
            kept: vec![None; nodes],
            calls: Vec::new(),
            counts: ObserverCounts::default(),
        }
    }
}

impl<B: Backend> Driver<'_, B> {
    /// Whether `node` is a join with a lane that has not set its build.
    pub(crate) fn is_in_build(&self, node: usize) -> bool {
        self.index.nodes[node].category == ExecutorCategory::Join
            && self.states[node]
                .lanes
                .iter()
                .any(|lane| lane.awaits_build())
    }

    /// Whether `node` is a join no lane of which has set its build.
    pub(crate) fn has_build_unset(&self, node: usize) -> bool {
        self.index.nodes[node].category == ExecutorCategory::Join
            && self.states[node]
                .lanes
                .iter()
                .all(|lane| lane.awaits_build())
    }

    /// Whether every lane of the join `node` that has not set its build has a batch in its
    /// build slot or a done slot. One entry per lane, as the scatter drops an empty output.
    pub(crate) fn build_gate_is_open(&self, node: usize) -> bool {
        (0..self.index.nodes[node].lanes)
            .filter(|lane| self.states[node].lanes[*lane].awaits_build())
            .all(|lane| {
                let avail = self.avail(node, lane);
                avail.has[BUILD_SLOT] || avail.done[BUILD_SLOT]
            })
    }

    /// The gate of `join` has opened and no lane has set its build: its observer sees the
    /// build, its calls are numbered before the join's first `SetBuild`, and its prunes are
    /// applied while the probe region is still held. Nothing happens with no observer, or
    /// where the join's event has fired: one event per join, as a step may leave every lane
    /// unset.
    pub(crate) fn deliver_build_done(&mut self, join: usize) -> Result<(), StepError> {
        let Some(mut observing) = self.observing.take() else {
            return Ok(());
        };
        if observing.fired[join] {
            self.observing = Some(observing);
            return Ok(());
        }
        observing.fired[join] = true;
        let stop_point = self.stop_point(&observing.fired);
        let event = self.build_done(join, stop_point);
        let answer = observing.observer.build_done(&event, self.ctx);
        drop(event);
        let answer = match answer {
            Ok(answer) => answer,
            Err(why) => {
                self.observing = Some(observing);
                return Err(RunError::CallFailed(format!(
                    "{} {join}: the run observer failed at its build: {why}",
                    self.index.nodes[join].node.name()
                ))
                .into());
            }
        };
        let lanes = self.index.nodes[join].lanes;
        let mut calls = match answer.calls.len() {
            0 => vec![AbiCalls::default(); lanes],
            given if given == lanes => answer.calls,
            given => {
                self.observing = Some(observing);
                return Err(RunError::Protocol(format!(
                    "{} {join}: the run observer answered calls for {given} lanes of {lanes}",
                    self.index.nodes[join].node.name()
                ))
                .into());
            }
        };
        calls.iter_mut().for_each(|lane| self.number_calls(lane));
        observing.calls.push(ObserverCalls { join, lanes: calls });
        observing.counts.build_dones += 1;
        let applied = answer
            .decisions
            .iter()
            .try_for_each(|decision| self.apply(join, decision, &mut observing));
        self.observing = Some(observing);
        applied.map_err(StepError::Run)
    }

    fn build_done(&self, join: usize, stop_point: StopPoint) -> BuildDone<'_, B> {
        let (child, reader) = self.edge(join, BUILD_SLOT);
        let lanes = (0..self.index.nodes[join].lanes)
            .map(|lane| {
                let batch = self.states[child].out_queues[lane].peek(reader);
                BuildLane {
                    batch,
                    rows: batch.map_or(0, |batch| batch.num_rows() as u64),
                }
            })
            .collect();
        let loads: Vec<_> = self
            .probe_region(join)
            .iter()
            .filter_map(|node| match as_node_ref(self.index.nodes[*node].node) {
                NodeRef::LoadParquet(load) => Some((*node, load)),
                _ => None,
            })
            .collect();
        debug_assert!(
            loads.iter().all(|(node, _)| self.states[*node]
                .lanes
                .iter()
                .all(|lane| !lane.has_started())),
            "a load in a held probe region ran before its join's build was done"
        );
        BuildDone {
            join,
            lanes,
            loads,
            stop_point,
        }
    }

    /// The prototype's stop test, read off the trace: which fired joins have called nothing
    /// but `SetBuild`, what they and their build subtrees cover, and whether any other node has
    /// made a call.
    fn stop_point(&self, fired: &[bool]) -> StopPoint {
        let mut called = vec![false; self.index.len()];
        let mut set_more = vec![false; self.index.len()];
        for event in &self.trace {
            called[event.node as usize] = true;
            set_more[event.node as usize] |= event.call != CallKind::SetBuild;
        }
        let builds: Vec<usize> = (0..self.index.len())
            .filter(|node| fired[*node] && !set_more[*node])
            .collect();
        let mut covered = BTreeSet::new();
        for build in &builds {
            covered.insert(*build);
            let mut pending = vec![self.index.nodes[*build].children[BUILD_SLOT]];
            while let Some(node) = pending.pop() {
                if covered.insert(node) {
                    pending.extend(&self.index.nodes[node].children);
                }
            }
        }
        let elsewhere = (0..self.index.len()).any(|node| called[node] && !covered.contains(&node));
        StopPoint {
            builds,
            covered: covered.into_iter().collect(),
            elsewhere,
        }
    }

    /// The nodes the join `join` holds until its build is set, ascending.
    pub(crate) fn probe_region(&self, join: usize) -> &[usize] {
        let shape = self
            .index
            .shape
            .joins
            .iter()
            .find(|shape| shape.node == join);
        &shape.expect("a join has a shape").probe
    }

    /// The number C++ counts to, counted here for the same seqs in the same order: the driver
    /// is the one place that sees every call, and an executor sees only its own. Nothing is
    /// touched on an unmeasured run: `recorded_mut` is `None` there.
    pub(crate) fn number_calls(&mut self, calls: &mut AbiCalls) {
        if let Some(made) = calls.recorded_mut() {
            for call in made {
                let next = self.calls_made.entry(call.seq).or_insert(0);
                call.call_index = *next;
                *next += 1;
            }
        }
    }
}
