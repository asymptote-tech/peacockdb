//! A dark run: the cpu opt cells under the switches `PCK_OPT_KNOBS` names, with no golden read or
//! written. Each cell's cost is held to the written one by the bytes rule, and its log to name
//! the switches.

use crate::optimizer::{DecisionLog, knobs_named};
use crate::planner::OptimizerKnobs;

use super::Regeneration;

/// The variable a dark run names its switches in.
pub(crate) const OPT_KNOBS_ENV: &str = "PCK_OPT_KNOBS";

/// The switches stage F ran: filters in flight and no other rule.
pub(crate) const FILTERS_ALONE: OptimizerKnobs = OptimizerKnobs {
    filters: true,
    order: false,
    probe_first: false,
    replan: false,
};

/// A dark cell's record: one line on standard error, `dark cost`, the dataset, mode and query,
/// and the opt and written `peacockdb_cost`.
pub(crate) fn dark_record(
    dataset: &str,
    mode: &str,
    query: &str,
    cost: &str,
    written: &str,
) -> Result<(), String> {
    let (opt, written) = (peacockdb_cost(cost)?, peacockdb_cost(written)?);
    eprintln!("dark cost\t{dataset}\t{mode}\t{query}\t{opt}\t{written}");
    Ok(())
}

/// The switches `PCK_OPT_KNOBS` names, `None` where it is unset. A dark run writes no golden, so
/// the variable beside a regeneration is refused, as is a name that is no switch.
pub(crate) fn dark_switches(
    value: Option<&str>,
    regeneration: Regeneration,
) -> Result<Option<OptimizerKnobs>, String> {
    let Some(value) = value else {
        return Ok(None);
    };
    if regeneration != Regeneration::No {
        return Err(format!(
            "{OPT_KNOBS_ENV} runs the opt cells dark and writes no golden, so it is refused \
             beside UPDATE_CANONICAL or PCK_UPDATE_SECTIONS: drop one"
        ));
    }
    knobs_named(value)
        .map(Some)
        .map_err(|said| format!("{OPT_KNOBS_ENV}={value}: {said}"))
}

/// Whether the log's `rules=` header names exactly `switches`: knobs that never reached the
/// planner would otherwise pass as a run with the rules on.
pub(crate) fn rules_name_the_switches(log: &str, switches: OptimizerKnobs) -> Result<(), String> {
    let read = DecisionLog::parse(log)?;
    let given = DecisionLog::new(switches);
    match read.rules() == given.rules() {
        true => Ok(()),
        false => Err(format!(
            "the log says `{}` and the run was given `{}`",
            log.lines().next().unwrap_or_default(),
            given.text().trim_end()
        )),
    }
}

/// Bytes, opt over written (design section 1): a cost section's `peacockdb_cost` at most 1.10 of
/// the written section's.
pub(crate) fn bytes_within(opt: &str, written: &str) -> Result<(), String> {
    let (opt, written) = (peacockdb_cost(opt)?, peacockdb_cost(written)?);
    match u128::from(opt) * 100 <= u128::from(written) * 110 {
        true => Ok(()),
        false => Err(format!(
            "the optimized plan costs {opt} bytes, above 1.10 of the written plan's {written}"
        )),
    }
}

/// A cost section's `peacockdb_cost`.
fn peacockdb_cost(text: &str) -> Result<u64, String> {
    text.lines()
        .find_map(|line| line.strip_prefix("peacockdb_cost="))
        .and_then(|value| value.trim().parse::<u64>().ok())
        .ok_or_else(|| format!("a cost section with no peacockdb_cost: {text}"))
}
