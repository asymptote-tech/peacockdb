//! The dark run's own checks: no fallback in the log, and a line on standard error per cell
//! with its `cluster`, `guard` and `budget` facts and its pinned clusters, which the run's record
//! counts.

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

/// `dark <dataset> <mode> <query> clusters=<n> pinned=<ids|-> <cluster facts> <guard> <budget>`,
/// one line. A pinned cluster is one whose `lacks` field is not `-`.
pub(crate) fn line(dataset: &str, mode: &str, query: &str, log: &str) -> String {
    let facts: Vec<&str> = (log.lines())
        .filter(|line| line.starts_with("cluster "))
        .collect();
    let pinned: Vec<&str> = (facts.iter())
        .filter(|fact| field(fact, "lacks").is_some_and(|lacks| lacks != "-"))
        .filter_map(|fact| field(fact, "id"))
        .collect();
    let pinned = match pinned.is_empty() {
        true => "-".to_string(),
        false => pinned.join(","),
    };
    let clusters = facts.len();
    let per_query =
        (log.lines()).filter(|line| line.starts_with("guard ") || line.starts_with("budget "));
    let facts: Vec<String> = (facts.into_iter().chain(per_query))
        .map(|fact| format!("[{fact}]"))
        .collect();
    format!(
        "dark {dataset} {mode} {query} clusters={clusters} pinned={pinned} {}",
        facts.join(" ")
    )
}

/// The value of `fact`'s field `name`, read by its key.
fn field<'f>(fact: &'f str, name: &str) -> Option<&'f str> {
    (fact.split(' ')).find_map(|word| word.strip_prefix(name)?.strip_prefix('='))
}
