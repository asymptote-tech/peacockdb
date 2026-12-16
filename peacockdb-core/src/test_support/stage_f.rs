//! Parity with stage F, the prototype's written plan run with filters in flight alone
//! (`optimizer-port-design.md`, section 3.3). Its `.survivors.txt` and `.costs.txt` per dataset
//! and mode are compiled in. A query's section is compared with the engine's decision log.

use crate::optimizer::DecisionLog;

#[cfg(test)]
mod tests;

/// Where the engine differs from stage F with a known cause: dataset, mode, query and the
/// field the comparison leaves out. Each entry's cause is a comment beside it.
const DIFFERENCES: &[(&str, &str, &str, &str)] = &[];

macro_rules! stage_f {
    ($dataset:literal, $mode:literal) => {
        (
            include_str!(concat!(
                "../../../scripts/exec_model/testdata/reference/",
                $dataset,
                "/F/",
                $mode,
                ".survivors.txt"
            )),
            include_str!(concat!(
                "../../../scripts/exec_model/testdata/reference/",
                $dataset,
                "/F/",
                $mode,
                ".costs.txt"
            )),
        )
    };
}

/// Stage F's `.survivors.txt` and `.costs.txt` at `mode`; `None` for pbench, which it did not
/// run. Any other dataset or mode is no corpus cell's, and panics.
fn reference(dataset: &str, mode: &str) -> Option<(&'static str, &'static str)> {
    Some(match (dataset, mode) {
        ("pbench", _) => return None,
        ("tpch", "tp1-single") => stage_f!("tpch", "tp1-single"),
        ("tpch", "tp1-rowgroup") => stage_f!("tpch", "tp1-rowgroup"),
        ("tpch", "tp4-single") => stage_f!("tpch", "tp4-single"),
        ("tpch", "tp4-rowgroup") => stage_f!("tpch", "tp4-rowgroup"),
        ("tpch", "tp4-sized") => stage_f!("tpch", "tp4-sized"),
        ("tpcds", "tp1-single") => stage_f!("tpcds", "tp1-single"),
        ("tpcds", "tp1-rowgroup") => stage_f!("tpcds", "tp1-rowgroup"),
        ("tpcds", "tp4-single") => stage_f!("tpcds", "tp4-single"),
        ("tpcds", "tp4-rowgroup") => stage_f!("tpcds", "tp4-rowgroup"),
        ("tpcds", "tp4-sized") => stage_f!("tpcds", "tp4-sized"),
        _ => panic!(
            "stage F has no reference for {dataset} at {mode}: it ran tpch and tpcds at the five \
             modes, and pbench has none"
        ),
    })
}

/// `Err` naming what differs between the decision log `engine_log` of `query` at `mode` and
/// stage F's. The `build`, `scan` and `fired` facts are compared. A pbench query fires nothing:
/// no join probes its one file of several row groups on its ordered column.
pub(crate) fn parity(
    dataset: &str,
    mode: &str,
    query: &str,
    engine_log: &str,
) -> Result<(), String> {
    let Some((survivors, costs)) = reference(dataset, mode) else {
        return fired_equals(&fired_of(engine_log)?, "fired filters=0 pruned=0", &[]);
    };
    let skipped: Vec<&str> = DIFFERENCES
        .iter()
        .filter(|(d, m, q, _)| (*d, *m, *q) == (dataset, mode, query))
        .map(|(_, _, _, field)| *field)
        .collect();
    compare(survivors, costs, query, engine_log, &skipped)
}

fn compare(
    survivors: &str,
    costs: &str,
    query: &str,
    engine_log: &str,
    skipped: &[&str],
) -> Result<(), String> {
    let section = section_of(survivors, query)?;
    if let Some(reason) = section.strip_prefix("skipped: ") {
        return Err(format!("stage F skipped {query}, {}", reason.trim_end()));
    }
    let expected = in_log_order(facts_of_section(section)?, skipped)?;
    let engine = engine_log
        .lines()
        .filter(|line| line.starts_with("build ") || line.starts_with("scan "));
    let found = in_log_order(engine.map(str::to_string).collect(), skipped)?;
    if found != expected {
        return Err(format!(
            "{query}: the engine's facts differ from stage F's\nstage F:\n{expected}engine:\n{found}"
        ));
    }
    let stage_f = fired_of(section_of(costs, query)?)?;
    let first_two: Vec<&str> = stage_f.split(' ').take(3).collect();
    fired_equals(&fired_of(engine_log)?, &first_two.join(" "), skipped)
}

/// The body of `query`'s section, `== <query>` to the next header. Every header is read, so a
/// query written twice is an `Err` rather than its first section.
fn section_of<'t>(text: &'t str, query: &str) -> Result<&'t str, String> {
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

/// A section's lines as the engine's facts. A build line is a `build` fact less `estimated=`. A
/// scan line is a `scan` fact naming the build above it, and `no build` is no fact.
fn facts_of_section(section: &str) -> Result<Vec<String>, String> {
    let mut facts = Vec::new();
    let mut build: Option<&str> = None;
    for line in section.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        match words[..] {
            ["no", "build"] => {}
            ["build", loaders, keys, _estimated, rows, outside] => {
                build = Some(loaders);
                facts.push(format!("build loaders={loaders} {keys} {rows} {outside}"));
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
fn in_log_order(facts: Vec<String>, skipped: &[&str]) -> Result<String, String> {
    let kept = facts.iter().map(|fact| without(fact, skipped) + "\n");
    let text: String = std::iter::once("rules=filters\n".to_string())
        .chain(kept)
        .collect();
    Ok(DecisionLog::parse(&text)?.text())
}

/// `fact` without its `skipped` fields.
fn without(fact: &str, skipped: &[&str]) -> String {
    let words = fact.split(' ').filter(|word| {
        !skipped
            .iter()
            .any(|field| word.strip_prefix(field).is_some_and(|v| v.starts_with('=')))
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The one `fired` line of a decision log or a costs section.
fn fired_of(text: &str) -> Result<String, String> {
    let fired: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("fired "))
        .collect();
    match fired[..] {
        [line] => Ok(line.to_string()),
        _ => Err(format!("{} fired lines, not one", fired.len())),
    }
}

fn fired_equals(engine: &str, stage_f: &str, skipped: &[&str]) -> Result<(), String> {
    let (engine, stage_f) = (without(engine, skipped), without(stage_f, skipped));
    match engine == stage_f {
        true => Ok(()),
        false => Err(format!(
            "the engine says `{engine}` and stage F `{stage_f}`"
        )),
    }
}
