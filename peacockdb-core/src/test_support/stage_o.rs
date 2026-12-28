//! Stage O, the prototype's written plan ordered by rule R with no filter in flight
//! (`join-order.md`, "The dark run"), and what a dark cell with the order alone is held to by.
//! Its `.survivors.txt` and `.costs.txt` per dataset at `tp1-single`, the one mode it ran, are
//! compiled in.

use super::StageF;
use super::dark::peacockdb_cost;
use super::stage_f::{BuildEstimates, facts_of_section, fired_of, in_log_order, section_of};

#[cfg(test)]
mod tests;

/// Stage O's texts for `dataset`. Any dataset but tpch and tpcds is no cell's it holds, and
/// panics.
fn reference(dataset: &str) -> StageF<'static> {
    match dataset {
        "tpch" => stage_f!("O", "tpch", "tp1-single"),
        "tpcds" => stage_f!("O", "tpcds", "tp1-single"),
        _ => panic!("stage O has no reference for {dataset}: it ran tpch and tpcds at tp1-single"),
    }
}

/// `Err` naming what differs between the run of `query` at `tp1-single` and stage O's: the
/// decision log `engine_log`'s `build`, `scan` and `fired` facts, its verdicts against the counts
/// of O's `fired` line, and the run's cost text `cost` against O's `optimized` cost.
pub(crate) fn parity(
    dataset: &str,
    query: &str,
    engine_log: &str,
    cost: &str,
) -> Result<(), String> {
    let stage_o = reference(dataset);
    compare(stage_o.survivors, stage_o.costs, query, engine_log, cost)
}

fn compare(
    survivors: &str,
    costs: &str,
    query: &str,
    engine_log: &str,
    cost: &str,
) -> Result<(), String> {
    let section = section_of(survivors, query)?;
    if let Some(reason) = section.strip_prefix("skipped: ") {
        return Err(format!("stage O skipped {query}, {}", reason.trim_end()));
    }
    let priced = section_of(costs, query)?;
    let fired = fired_of(priced)?;
    let mut expected = facts_of_section(section, BuildEstimates::Kept)?;
    expected.push(fired.split(' ').take(3).collect::<Vec<_>>().join(" "));
    let mut found: Vec<String> = (engine_log.lines())
        .filter(|line| line.starts_with("build ") || line.starts_with("scan "))
        .map(str::to_string)
        .collect();
    found.push(fired_of(engine_log)?);
    let (engine, stage_o) = (in_log_order(&found, &[])?, in_log_order(&expected, &[])?);
    if engine != stage_o {
        return Err(format!(
            "{query}: the engine's facts differ from stage O's\nstage O:\n{stage_o}engine:\n{engine}"
        ));
    }
    counts_agree(query, &fired, engine_log)?;
    let optimized = (priced.lines())
        .find_map(|line| line.strip_prefix("optimized "))
        .and_then(|line| line.split(' ').next())
        .ok_or_else(|| format!("{query}: stage O has no optimized cost"))?;
    let (engine, stage_o) = (peacockdb_cost(cost)?, peacockdb_cost(optimized)?);
    match engine == stage_o {
        true => Ok(()),
        false => Err(format!(
            "{query}: the cost is {engine}, and stage O's is {stage_o}"
        )),
    }
}

/// `Err` where the `reordered=`, `walled=` and `reverts=` counts of stage O's `fired` line differ
/// from the log's `cluster` and `guard` facts: a dearer ordered plan reverts, and reorders none.
fn counts_agree(query: &str, fired: &str, engine_log: &str) -> Result<(), String> {
    let count = |name: &str| {
        (fired.split(' '))
            .find_map(|word| word.strip_prefix(name)?.strip_prefix('='))
            .and_then(|count| count.parse::<u64>().ok())
            .ok_or_else(|| format!("{query}: `{fired}` has no {name}=<count>"))
    };
    let verdicts = |verdict: &str| {
        let word = format!("verdict={verdict}");
        (engine_log.lines())
            .filter(|line| line.starts_with("cluster ") && line.split(' ').any(|w| w == word))
            .count() as u64
    };
    let reverts =
        (engine_log.lines()).any(|line| line.starts_with("guard verdict=written ")) as u64;
    let engine = (
        verdicts("reordered") * (1 - reverts),
        verdicts("walled"),
        reverts,
    );
    let stage_o = (count("reordered")?, count("walled")?, count("reverts")?);
    match engine == stage_o {
        true => Ok(()),
        false => Err(format!(
            "{query}: the log gives reordered, walled and reverts {engine:?}, and stage O {stage_o:?}"
        )),
    }
}
