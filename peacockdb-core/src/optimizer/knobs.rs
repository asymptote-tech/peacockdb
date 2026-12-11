//! The switches by name: the one table a log's header, `PCK_OPT_KNOBS` and the refusal read.

use crate::plan::PlanError;
use crate::planner::OptimizerKnobs;

/// Every switch, in the order a header names them.
const NAMES: [&str; 4] = ["filters", "order", "probe_first", "replan"];

/// The field `name` sets, or `None` for a name that is no switch.
fn switch<'a>(knobs: &'a mut OptimizerKnobs, name: &str) -> Option<&'a mut bool> {
    match name {
        "filters" => Some(&mut knobs.filters),
        "order" => Some(&mut knobs.order),
        "probe_first" => Some(&mut knobs.probe_first),
        "replan" => Some(&mut knobs.replan),
        _ => None,
    }
}

/// The switches `knobs` turn on, in [`NAMES`] order.
pub(crate) fn on(mut knobs: OptimizerKnobs) -> Vec<&'static str> {
    NAMES
        .into_iter()
        .filter(|name| switch(&mut knobs, name).is_some_and(|on| *on))
        .collect()
}

pub(crate) fn named(list: &str) -> Result<OptimizerKnobs, String> {
    let mut knobs = OptimizerKnobs::default();
    for name in list.split(',') {
        let on = switch(&mut knobs, name)
            .ok_or_else(|| format!("`{name}` in `{list}` names no switch: {}", NAMES.join(", ")))?;
        if *on {
            return Err(format!("`{list}` names `{name}` twice"));
        }
        *on = true;
    }
    Ok(knobs)
}

pub(crate) fn check(knobs: OptimizerKnobs) -> Result<(), PlanError> {
    let missing: Vec<&str> = [("order", knobs.order), ("filters", knobs.filters)]
        .into_iter()
        .filter(|(_, on)| !on)
        .map(|(name, _)| name)
        .collect();
    match knobs.probe_first && !missing.is_empty() {
        false => Ok(()),
        true => Err(PlanError::Invalid(format!(
            "probe_first needs {}: it prunes by the builds `filters` reads, in the order \
             `order` chose",
            missing.join(", ")
        ))),
    }
}
