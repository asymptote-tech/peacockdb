//! The observer made before the run, and its answer at each `BuildDone`. The answer applies the
//! join's candidates to the held groups of each load they reach, and writes the build's facts.

use std::collections::BTreeMap;

use super::candidates::{self, subtree};
use datafusion::arrow::datatypes::DataType;

use super::{BuildSide, Candidate, survival};
use crate::executor::{
    AbiCalls, Backend, BuildDone, KeyReader, KeySummary, ObserverAnswer, ObserverDecision,
    PlanIndex, RunObserver, merge_key_summaries,
};
use crate::optimizer::{Fact, InFlight, LoaderOrdinals};
use crate::plan::{GpuNode, NodeRef, as_node_ref};
use crate::stats::FooterCache;

pub(crate) fn observer(
    tree: &dyn GpuNode,
    footers: &FooterCache,
    ordinals: LoaderOrdinals,
) -> Result<InFlight, String> {
    let index = PlanIndex::build(tree).map_err(|e| e.to_string())?;
    let candidates = candidates::candidates(&index, footers)?;
    observing(&index, ordinals, candidates)
}

pub(crate) fn builds_only(
    tree: &dyn GpuNode,
    ordinals: LoaderOrdinals,
) -> Result<InFlight, String> {
    let index = PlanIndex::build(tree).map_err(|e| e.to_string())?;
    observing(&index, ordinals, Vec::new())
}

fn observing(
    index: &PlanIndex<'_>,
    ordinals: LoaderOrdinals,
    candidates: Vec<Candidate>,
) -> Result<InFlight, String> {
    for load in loads(index, 0) {
        if ordinals.of(load).is_none() {
            return Err(format!("load {load} has no loader ordinal"));
        }
    }
    let held = candidates
        .iter()
        .map(|candidate| (candidate.load, candidate.planned.clone()))
        .collect();
    let builds = (0..index.len())
        .filter_map(|join| build_side(index, &ordinals, join).map(|side| (join, side)))
        .collect();
    Ok(InFlight {
        candidates,
        estimated: None,
        builds,
        ordinals,
        held,
        answered: 0,
        applied: 0,
        pruned: 0,
        facts: Vec::new(),
    })
}

pub(crate) fn written_ordinals(index: &PlanIndex<'_>) -> LoaderOrdinals {
    let ranked = loads(index, 0).into_iter().enumerate();
    LoaderOrdinals(ranked.map(|(rank, load)| (load, rank)).collect())
}

/// The loads at or below `node`, in the plan's order.
fn loads(index: &PlanIndex<'_>, node: usize) -> Vec<usize> {
    let all = subtree(index, node).into_iter();
    all.filter(|at| matches!(as_node_ref(index.nodes[*at].node), NodeRef::LoadParquet(_)))
        .collect()
}

/// `join`'s build side, where `join` is a join of any kind.
fn build_side(index: &PlanIndex<'_>, ordinals: &LoaderOrdinals, join: usize) -> Option<BuildSide> {
    let build = *index.nodes[join].children.first()?;
    let keys = match as_node_ref(index.nodes[join].node) {
        NodeRef::Join(hash) => {
            let schema = index.nodes[build].node.kind().schema();
            let fields = &schema.expect("a build side declares its schema").fields;
            let named = hash
                .keys
                .iter()
                .map(|(key, _)| fields.field(*key as usize).name());
            named.cloned().collect()
        }
        NodeRef::NestedLoopJoin(_) | NodeRef::CrossJoin(_) => Vec::new(),
        _ => return None,
    };
    let mut loaders: Vec<usize> = loads(index, build)
        .into_iter()
        .map(|load| ordinals.of(load).expect("every load has an ordinal"))
        .collect();
    loaders.sort_unstable();
    Some(BuildSide { loaders, keys })
}

/// The prunes at `event`, from the keys read per build key column, and the build's facts
/// recorded.
pub(crate) fn answer<B: Backend>(
    observer: &mut InFlight,
    event: &BuildDone<'_, B>,
    keys: &[(u32, KeySummary)],
) -> Vec<ObserverDecision> {
    let mut kept: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
    for candidate in observer.candidates.iter().filter(|c| c.join == event.join) {
        let read = keys
            .iter()
            .find(|(column, _)| *column == candidate.build_key);
        let (_, read) = read.expect("the keys of every candidate's build column are read");
        let survivors: Vec<u32> = observer.held[&candidate.load]
            .iter()
            .copied()
            .filter(|group| survival::survives(candidate.bounds.get(group).copied(), read))
            .collect();
        kept.entry(candidate.load)
            .and_modify(|both| both.retain(|group| survivors.contains(group)))
            .or_insert(survivors);
        observer.applied += 1;
    }
    let mut decisions = Vec::new();
    for (load, survivors) in &kept {
        if survivors.len() < observer.held[load].len() {
            decisions.push(ObserverDecision::Prune {
                load: *load,
                row_groups: survivors.clone(),
            });
            observer.held.insert(*load, survivors.clone());
            observer.pruned += 1;
        }
    }
    let side = &observer.builds[&event.join];
    let rows = event.lanes.iter().map(|lane| lane.rows).sum();
    let elsewhere = event.stop_point.elsewhere;
    let estimated = (observer.estimated.as_ref()).and_then(|rows| rows.0.get(&event.join).copied());
    let mut facts = vec![Fact::build(
        &side.loaders,
        &side.keys,
        estimated,
        rows,
        elsewhere,
    )];
    for (load, _) in &event.loads {
        let ordinal = observer
            .ordinals
            .of(*load)
            .expect("every load has an ordinal");
        let survivors = kept.get(load).map(Vec::as_slice);
        facts.push(Fact::scan(ordinal, &side.loaders, false, survivors));
    }
    observer.facts.extend(facts);
    observer.answered += 1;
    decisions
}

impl<B: KeyReader> RunObserver<B> for InFlight {
    fn build_done(
        &mut self,
        event: &BuildDone<'_, B>,
        _ctx: &B::Context,
    ) -> Result<ObserverAnswer, String> {
        let (keys, calls) = read_keys(&self.candidates, event)?;
        let decisions = answer(self, event, &keys);
        Ok(ObserverAnswer { decisions, calls })
    }
}

/// The summary of each build key column a candidate of the event's join reads, merged over the
/// lanes. Also the ABI calls of each lane's reads, as one entry per lane. A join with no
/// candidate reads nothing and has no entry.
fn read_keys<B: KeyReader>(
    candidates: &[Candidate],
    event: &BuildDone<'_, B>,
) -> Result<(Vec<(u32, KeySummary)>, Vec<AbiCalls>), String> {
    let columns: BTreeMap<u32, &DataType> = candidates
        .iter()
        .filter(|candidate| candidate.join == event.join)
        .map(|candidate| (candidate.build_key, &candidate.declared))
        .collect();
    if columns.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let mut calls = vec![AbiCalls::default(); event.lanes.len()];
    let mut keys = Vec::new();
    for (column, declared) in columns {
        let what = format!("join {}, build key {column}", event.join);
        let mut parts = Vec::new();
        for (lane, slot) in event.lanes.iter().enumerate() {
            let Some(batch) = slot.batch else {
                continue;
            };
            let (part, made) = B::read_key(batch, column as usize, declared)
                .map_err(|e| format!("{what} on lane {lane}: {e}"))?;
            if let Some(made) = made.recorded() {
                if calls[lane].recorded().is_none() {
                    calls[lane] = AbiCalls::armed(true);
                }
                made.iter().for_each(|call| calls[lane].record(*call));
            }
            parts.push(part.ok_or_else(|| format!("{what}: a {declared} key has no summary"))?);
        }
        keys.push((column, merge_key_summaries(declared, &parts)));
    }
    Ok((keys, calls))
}
