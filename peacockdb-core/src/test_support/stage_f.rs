//! Stage F, the prototype's written plan run with filters in flight alone
//! (`optimizer-port-design.md`, section 3.3), and what the engine is held to it by. Its
//! `.survivors.txt` and `.costs.txt` per dataset and mode and its `differences.txt` per dataset
//! are compiled in. Parity compares one run's decision log with a query's section.

use super::StageF;
use crate::optimizer::DecisionLog;

use differences::Field;

mod committed;
mod differences;
#[cfg(test)]
mod tests;

/// A stage's texts for `dataset` at `mode`, from the stage's directory `stage`: stage F's here,
/// stage O's in `stage_o.rs`.
macro_rules! stage_f {
    ($stage:literal, $dataset:literal, $mode:literal) => {
        StageF {
            survivors: stage_f!(@file $stage, $dataset, $mode, ".survivors.txt"),
            costs: stage_f!(@file $stage, $dataset, $mode, ".costs.txt"),
            differences: stage_f!(@file $stage, $dataset, "differences", ".txt"),
        }
    };
    (@file $stage:literal, $dataset:literal, $name:literal, $suffix:literal) => {
        include_str!(concat!(
            "../../../scripts/exec_model/testdata/reference/",
            $dataset,
            "/",
            $stage,
            "/",
            $name,
            $suffix
        ))
    };
}

/// Stage F's texts for `dataset` at `mode`; `None` for pbench, which it did not run. Any other
/// dataset or mode is no corpus cell's, and panics.
pub(crate) fn reference(dataset: &str, mode: &str) -> Option<StageF<'static>> {
    Some(match (dataset, mode) {
        ("pbench", _) => return None,
        ("tpch", "tp1-single") => stage_f!("F", "tpch", "tp1-single"),
        ("tpch", "tp1-rowgroup") => stage_f!("F", "tpch", "tp1-rowgroup"),
        ("tpch", "tp4-single") => stage_f!("F", "tpch", "tp4-single"),
        ("tpch", "tp4-rowgroup") => stage_f!("F", "tpch", "tp4-rowgroup"),
        ("tpch", "tp4-sized") => stage_f!("F", "tpch", "tp4-sized"),
        ("tpcds", "tp1-single") => stage_f!("F", "tpcds", "tp1-single"),
        ("tpcds", "tp1-rowgroup") => stage_f!("F", "tpcds", "tp1-rowgroup"),
        ("tpcds", "tp4-single") => stage_f!("F", "tpcds", "tp4-single"),
        ("tpcds", "tp4-rowgroup") => stage_f!("F", "tpcds", "tp4-rowgroup"),
        ("tpcds", "tp4-sized") => stage_f!("F", "tpcds", "tp4-sized"),
        _ => panic!(
            "stage F has no reference for {dataset} at {mode}: it ran tpch and tpcds at the five \
             modes, and pbench has none"
        ),
    })
}

/// What the `.opt.cost.txt` text `opt` has apart from stage F at `mode`, one line each
/// (`committed.rs`).
pub(crate) fn costs_off_stage_f(
    mode: &str,
    opt: &str,
    written: &str,
    stage_f: &StageF<'_>,
) -> Vec<String> {
    committed::costs_off_stage_f(mode, opt, written, stage_f).unwrap_or_else(|said| vec![said])
}

/// `Err` where the `fired` sums of the `.opt.decisions.txt` text `decisions` are below those of
/// stage F's `.costs.txt` text `costs`.
pub(crate) fn fired_below_stage_f(decisions: &str, costs: &str) -> Result<(), String> {
    committed::fired_below_stage_f(decisions, costs)
}

/// `Err` naming what differs between the decision log `engine_log` of `query` at `mode` and
/// stage F's. The `build`, `scan` and `fired` facts are compared, less the fields that stage F's
/// `fact:` differences name. A pbench query fires nothing: no join probes its one file of
/// several row groups on its ordered column.
pub(crate) fn parity(
    dataset: &str,
    mode: &str,
    query: &str,
    engine_log: &str,
) -> Result<(), String> {
    let Some(stage_f) = reference(dataset, mode) else {
        let fired = fired_of(engine_log)?;
        return match fired == "fired filters=0 pruned=0" {
            true => Ok(()),
            false => Err(format!(
                "a {dataset} query fires nothing, and this says `{fired}`"
            )),
        };
    };
    let skipped = differences::fact_fields(stage_f.differences, query, mode)?;
    compare(
        stage_f.survivors,
        stage_f.costs,
        query,
        engine_log,
        &skipped,
    )
}

/// The engine's facts against stage F's, less the `skipped` fields. A skipped field must differ
/// somewhere: one that is equal with the others left out is an `Err`.
fn compare(
    survivors: &str,
    costs: &str,
    query: &str,
    engine_log: &str,
    skipped: &[Field],
) -> Result<(), String> {
    let section = section_of(survivors, query)?;
    if let Some(reason) = section.strip_prefix("skipped: ") {
        return Err(format!("stage F skipped {query}, {}", reason.trim_end()));
    }
    let fired = fired_of(section_of(costs, query)?)?;
    let first_two: Vec<&str> = fired.split(' ').take(3).collect();
    let mut expected = facts_of_section(section, BuildEstimates::Dropped)?;
    expected.push(first_two.join(" "));
    let mut found: Vec<String> = engine_log
        .lines()
        .filter(|line| line.starts_with("build ") || line.starts_with("scan "))
        .map(str::to_string)
        .collect();
    found.push(fired_of(engine_log)?);

    let texts = |skipped: &[Field]| -> Result<(String, String), String> {
        Ok((
            in_log_order(&found, skipped)?,
            in_log_order(&expected, skipped)?,
        ))
    };
    let (engine, stage_f) = texts(skipped)?;
    if engine != stage_f {
        return Err(format!(
            "{query}: the engine's facts differ from stage F's\nstage F:\n{stage_f}engine:\n{engine}"
        ));
    }
    for named in skipped {
        let others: Vec<Field> = skipped.iter().filter(|f| *f != named).cloned().collect();
        let (engine, stage_f) = texts(&others)?;
        if engine == stage_f {
            return Err(format!(
                "{query}: differences.txt lists fact:{}.{} and every fact is equal in it",
                named.kind, named.name
            ));
        }
    }
    Ok(())
}

/// The body of `query`'s section, `== <query>` to the next header. Every header is read, so a
/// query written twice is an `Err` rather than its first section.
pub(crate) fn section_of<'t>(text: &'t str, query: &str) -> Result<&'t str, String> {
    let header = format!("== {query}\n");
    let starts: Vec<usize> = text
        .match_indices(&header)
        .map(|(at, _)| at)
        .filter(|at| *at == 0 || text.as_bytes()[at - 1] == b'\n')
        .collect();
    let [start] = starts[..] else {
        return Err(format!(
            "stage F has {} sections for {query}, not one",
            starts.len()
        ));
    };
    let body = &text[start + header.len()..];
    Ok(body.find("\n== ").map_or(body, |end| &body[..=end]))
}

/// What a section's `build` lines keep of the prototype's `estimated=`.
#[derive(Clone, Copy)]
pub(crate) enum BuildEstimates {
    /// Stage O's: the engine's `build` facts carry their estimates.
    Kept,
    /// Stage F's: the engine's `build` facts carry none.
    Dropped,
}

/// A section's lines as the engine's facts. A build line is a `build` fact, its `estimated=` as
/// `estimates` says. A scan line is a `scan` fact naming the build above it, and `no build` is no
/// fact.
pub(crate) fn facts_of_section(
    section: &str,
    estimates: BuildEstimates,
) -> Result<Vec<String>, String> {
    let mut facts = Vec::new();
    let mut build: Option<&str> = None;
    for line in section.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["no", "build"] => {}
            ["build", loaders, ref keys @ .., estimate, rows, outside]
                if keys.first().is_some_and(|first| first.starts_with("keys=")) =>
            {
                // A key the prototype names by its expression holds spaces; the log's
                // `word` writes each as `_`.
                let keys = keys.join(" ");
                let keys = format!("keys={}", keys["keys=".len()..].replace([' ', '='], "_"));
                build = Some(loaders);
                let estimate = match estimates {
                    BuildEstimates::Kept => format!(" {estimate}"),
                    BuildEstimates::Dropped => String::new(),
                };
                facts.push(format!(
                    "build loaders={loaders} {keys}{estimate} {rows} {outside}"
                ));
            }
            ["scan", ordinal, started, fate] => {
                let loaders = build.ok_or_else(|| format!("`{line}` comes before any build"))?;
                let started = match started {
                    "started" => "yes",
                    "unstarted" => "no",
                    _ => return Err(format!("`{line}` says neither started nor unstarted")),
                };
                let reached = match fate {
                    "untouched" => "reached=no".to_string(),
                    survivors if survivors.starts_with("survivors=") => {
                        format!("reached=yes {survivors}")
                    }
                    _ => return Err(format!("`{line}` has a fate the engine never writes")),
                };
                facts.push(format!(
                    "scan scan={ordinal} build={loaders} started={started} {reached}"
                ));
            }
            _ => return Err(format!("`{line}` is no line of a survivors section")),
        }
    }
    Ok(facts)
}

/// `facts` without the `skipped` fields, as the decision log orders them.
pub(crate) fn in_log_order(facts: &[String], skipped: &[Field]) -> Result<String, String> {
    let kept = facts.iter().map(|fact| without(fact, skipped) + "\n");
    let text: String = std::iter::once("rules=filters\n".to_string())
        .chain(kept)
        .collect();
    Ok(DecisionLog::parse(&text)?.text())
}

/// `fact` without the `skipped` fields of its kind.
fn without(fact: &str, skipped: &[Field]) -> String {
    let kind = fact.split(' ').next().unwrap_or_default();
    let words = fact.split(' ').filter(|word| {
        !skipped
            .iter()
            .filter(|field| field.kind == kind)
            .any(|field| {
                word.split_once('=')
                    .is_some_and(|(name, _)| name == field.name)
            })
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The one `fired` line of a decision log or a costs section.
pub(crate) fn fired_of(text: &str) -> Result<String, String> {
    let fired: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("fired "))
        .collect();
    match fired[..] {
        [line] => Ok(line.to_string()),
        _ => Err(format!("{} fired lines, not one", fired.len())),
    }
}
