//! The dark run's own checks: no fallback in the log, and a line on standard error per cell
//! with its `cluster` facts and its pinned clusters, which the run's record counts.

/// `Err` naming the fact where the log holds a `fallback`: the optimizer refused the plan, and
/// the written tree ran in its place (design section 3.2).
pub(crate) fn no_fallback(log: &str) -> Result<(), String> {
    match log.lines().find(|line| line.starts_with("fallback ")) {
        None => Ok(()),
        Some(line) => Err(format!(
            "the optimizer fell back to the written tree: `{line}`"
        )),
    }
}

/// `dark <dataset> <mode> <query> clusters=<n> pinned=<ids|-> <cluster facts>`, one line.
pub(crate) fn line(dataset: &str, mode: &str, query: &str, log: &str) -> String {
    let facts: Vec<&str> = (log.lines())
        .filter(|line| line.starts_with("cluster "))
        .collect();
    let pinned: Vec<&str> = (facts.iter())
        .filter(|fact| !fact.ends_with(" lacks=-"))
        .filter_map(|fact| fact.split(' ').nth(1)?.strip_prefix("id="))
        .collect();
    let pinned = match pinned.is_empty() {
        true => "-".to_string(),
        false => pinned.join(","),
    };
    let facts: Vec<String> = facts.iter().map(|fact| format!("[{fact}]")).collect();
    format!(
        "dark {dataset} {mode} {query} clusters={} pinned={pinned} {}",
        facts.len(),
        facts.join(" ")
    )
}
