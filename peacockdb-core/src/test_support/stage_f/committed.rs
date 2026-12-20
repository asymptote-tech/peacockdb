//! The checks that read committed files only: each opt cost against stage F's, and the filters
//! that fired against stage F's sums.

use std::collections::{BTreeMap, BTreeSet};

use super::differences::{self, What};
use super::{StageF, fired_of};
use crate::test_support::dark::peacockdb_cost;
use crate::test_support::{SKIPPED, ordered_sections};

/// What is wrong, one line each. Per query, the opt `peacockdb_cost` equals stage F's `optimized`
/// one, or a `cost` difference names the query and the two differ. The two files hold the same
/// queries, and stage F planned each at the `written` cost. Stage F prices the query of every
/// named difference.
pub(crate) fn costs_off_stage_f(
    mode: &str,
    opt: &str,
    written: &str,
    stage_f: &StageF<'_>,
) -> Result<Vec<String>, String> {
    let named = differences::read(stage_f.differences)?;
    let named: Vec<_> = named.into_iter().filter(|line| line.is_at(mode)).collect();
    let (opt, written) = (content(opt)?, content(written)?);
    let priced = content(stage_f.costs)?;
    let mut found: Vec<String> = named
        .iter()
        .filter(|line| !priced.contains_key(&line.query))
        .map(|line| format!("`{}` names a query that stage F does not price", line.line))
        .collect();
    let queries: BTreeSet<&String> = opt.keys().chain(priced.keys()).collect();
    for query in queries {
        let (opt, reference) = match (opt.get(query), priced.get(query)) {
            (Some(opt), Some(reference)) => (peacockdb_cost(opt)?, reference),
            (None, _) => {
                found.push(format!(
                    "{query}: stage F prices it, and there is no opt section"
                ));
                continue;
            }
            (_, None) => {
                found.push(format!(
                    "{query}: an opt section that stage F does not price"
                ));
                continue;
            }
        };
        let of_run = |run: &str| {
            let line = reference.lines().find_map(|line| line.strip_prefix(run));
            let cost = line.and_then(|line| line.split(' ').next());
            peacockdb_cost(cost.unwrap_or_default()).map_err(|_| format!("{query}: no {run}cost"))
        };
        let (planned, optimized) = (of_run("planned ")?, of_run("optimized ")?);
        match written.get(query).map(|body| peacockdb_cost(body)) {
            Some(Ok(cost)) if cost == planned => {}
            Some(cost) => found.push(format!(
                "{query}: stage F planned at {planned}, and the written cost is {}",
                cost?
            )),
            None => found.push(format!(
                "{query}: stage F planned at {planned}, and there is no written section"
            )),
        }
        let listed = named
            .iter()
            .any(|line| line.query == *query && line.what == What::Cost);
        match (opt == optimized, listed) {
            (true, false) | (false, true) => {}
            (false, false) => found.push(format!(
                "{query}: the opt cost is {opt}, and stage F's is {optimized}"
            )),
            (true, true) => found.push(format!(
                "{query}: a cost difference is listed, and both costs are {opt}"
            )),
        }
    }
    Ok(found)
}

pub(crate) fn fired_below_stage_f(decisions: &str, costs: &str) -> Result<(), String> {
    let (engine, stage_f) = (fired_sums(decisions)?, fired_sums(costs)?);
    match engine.0 >= stage_f.0 && engine.1 >= stage_f.1 {
        true => Ok(()),
        false => Err(format!(
            "{} filters fired and {} pruned, below stage F's {} and {}",
            engine.0, engine.1, stage_f.0, stage_f.1
        )),
    }
}

/// The `filters` and `pruned` counts of the `fired` lines, summed over the content sections.
fn fired_sums(text: &str) -> Result<(u64, u64), String> {
    let mut sums = (0, 0);
    for (query, body) in content(text)? {
        let fired = fired_of(&body).map_err(|said| format!("{query}: {said}"))?;
        let count = |name: &str| {
            let word = fired.split(' ').find_map(|word| word.strip_prefix(name));
            word.and_then(|count| count.parse::<u64>().ok())
                .ok_or_else(|| format!("{query}: `{fired}` has no {name}<count>"))
        };
        sums = (sums.0 + count("filters=")?, sums.1 + count("pruned=")?);
    }
    Ok(sums)
}

/// Each section that is no marker, by its query. A query with two sections is an `Err`.
fn content(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut sections = BTreeMap::new();
    for (query, body) in ordered_sections(text) {
        if body.starts_with(SKIPPED) {
            continue;
        }
        if sections.insert(query.clone(), body).is_some() {
            return Err(format!("{query}: two sections"));
        }
    }
    Ok(sections)
}
