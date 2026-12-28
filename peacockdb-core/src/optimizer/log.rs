//! The decision log's text and its reader (design section 3.4): what the corpus commits per mode
//! as `<mode>-mini.<variant>.decisions.txt`, and what parity and `analyze --asked` read back.

use super::{Cluster, DecisionLog, Fact, Lack, Tree, knobs};
use crate::plan::PlanError;
use crate::planner::OptimizerKnobs;

const RULES: &str = "rules=";

/// What the header says when no switch is on.
const NONE: &str = "none";

const ASKED: &str = "asked";

pub(crate) fn opened(optimizer: OptimizerKnobs) -> DecisionLog {
    DecisionLog {
        rules: knobs::on(optimizer)
            .into_iter()
            .map(str::to_string)
            .collect(),
        facts: Vec::new(),
    }
}

pub(crate) fn fact(kind: &str) -> Fact {
    assert!(is_word(kind), "a fact's kind is a word: {kind:?}");
    Fact {
        kind: kind.to_string(),
        fields: Vec::new(),
    }
}

pub(crate) fn with(mut fact: Fact, key: &str, value: &str) -> Fact {
    assert!(
        is_word(key) && is_value(value),
        "a field is word=value with no space: {key:?}={value:?}"
    );
    fact.fields.push((key.to_string(), value.to_string()));
    fact
}

pub(crate) fn asked(cluster: usize, table: &str, columns: &[&str]) -> Fact {
    let fact = with(fact(ASKED), "cluster", &format!("MJ{cluster}"));
    let columns: Vec<String> = columns.iter().map(|c| word(c)).collect();
    with(
        with(fact, "table", &word(table)),
        "columns",
        &columns.join(","),
    )
}

pub(crate) fn cluster(cluster: &Cluster) -> Fact {
    let ordinals: Vec<String> = (cluster.relations.iter())
        .map(|relation| relation.ordinal.map_or("-".to_string(), |o| o.to_string()))
        .collect();
    let lacks = match &cluster.lack {
        None => "-".to_string(),
        Some(Lack::Column { table, column }) => format!("{}.{}", word(table), word(column)),
        Some(Lack::Set { table, columns }) => {
            let columns: Vec<String> = columns.iter().map(|c| word(c)).collect();
            format!("{}({})", word(table), columns.join(","))
        }
    };
    let fact = with(fact("cluster"), "id", &format!("MJ{}", cluster.id));
    let fact = with(
        with(fact, "relations", &ordinals.join(",")),
        "lacks",
        &lacks,
    );
    let (Some(chosen), Some(verdict)) = (&cluster.chosen, cluster.verdict()) else {
        return fact;
    };
    let verdict = match verdict {
        super::Verdict::Reordered => "reordered",
        super::Verdict::Kept => "kept",
        super::Verdict::Walled => "walled",
    };
    let pairs = chosen.pairs.map_or("over".to_string(), |p| p.to_string());
    let fact = with(fact, "verdict", verdict);
    let fact = with(fact, "order", &order(&chosen.tree, cluster));
    with(fact, "pairs", &pairs)
}

/// A tree over relation ordinals: an ordinal, `-` for none, or `(<build>,<probe>)`.
fn order(tree: &Tree, cluster: &Cluster) -> String {
    match tree {
        Tree::Relation(at) => {
            (cluster.relations[*at].ordinal).map_or("-".to_string(), |o| o.to_string())
        }
        Tree::Join(build, probe) => {
            format!("({},{})", order(build, cluster), order(probe, cluster))
        }
    }
}

pub(crate) fn build(
    loaders: &[usize],
    keys: &[String],
    estimated: Option<u64>,
    rows: u64,
    outside_started: bool,
) -> Fact {
    let named: Vec<String> = keys.iter().map(|key| word(key)).collect();
    let fact = with(fact("build"), "loaders", &listed(loaders));
    let mut fact = with(fact, "keys", &listed(&named));
    if let Some(estimated) = estimated {
        fact = with(fact, "estimated", &estimated.to_string());
    }
    let fact = with(fact, "rows", &rows.to_string());
    with(fact, "outside_started", yes_no(outside_started))
}

pub(crate) fn guard(dearer: bool, written: u64, ordered: u64) -> Fact {
    let verdict = match dearer {
        true => "written",
        false => "ordered",
    };
    let fact = with(fact("guard"), "verdict", verdict);
    with(
        with(fact, "written", &written.to_string()),
        "ordered",
        &ordered.to_string(),
    )
}

pub(crate) fn budget(footers: u64, estimates: u64) -> Fact {
    let fact = with(fact("budget"), "footers", &footers.to_string());
    with(fact, "estimates", &estimates.to_string())
}

pub(crate) fn refused() -> Fact {
    with(fact("refused"), "plan", "written")
}

pub(crate) fn scan(scan: usize, build: &[usize], started: bool, survivors: Option<&[u32]>) -> Fact {
    let fact = with(fact("scan"), "scan", &scan.to_string());
    let fact = with(fact, "build", &listed(build));
    let fact = with(fact, "started", yes_no(started));
    let fact = with(fact, "reached", yes_no(survivors.is_some()));
    match survivors {
        Some(groups) => with(fact, "survivors", &listed(groups)),
        None => fact,
    }
}

pub(crate) fn fired(filters: usize, pruned: usize) -> Fact {
    let fact = with(fact("fired"), "filters", &filters.to_string());
    with(fact, "pruned", &pruned.to_string())
}

/// A name as a value can hold it: a space, `=` or newline as `_`.
fn word(name: &str) -> String {
    name.replace([' ', '=', '\n'], "_")
}

/// A list as a log value: its items joined by `,`, or `-` for none.
fn listed<T: ToString>(items: &[T]) -> String {
    match items.is_empty() {
        true => "-".to_string(),
        false => items.iter().map(T::to_string).collect::<Vec<_>>().join(","),
    }
}

fn yes_no(flag: bool) -> &'static str {
    match flag {
        true => "yes",
        false => "no",
    }
}

pub(crate) fn asked_sets(log: &DecisionLog) -> Result<Vec<(String, Vec<String>)>, String> {
    let field = |fact: &Fact, key: &str| {
        let found = fact.fields.iter().find(|(k, _)| k == key);
        found.map(|(_, value)| value.clone())
    };
    let asked = log.facts.iter().filter(|fact| fact.kind == ASKED);
    asked
        .map(|fact| {
            let table = field(fact, "table");
            let columns =
                field(fact, "columns").map(|c| c.split(',').map(str::to_string).collect());
            match (table, columns) {
                (Some(table), Some(columns)) if Vec::len(&columns) >= 2 => Ok((table, columns)),
                _ => Err(format!(
                    "`{}` names no table and set of columns",
                    line(fact)
                )),
            }
        })
        .collect()
}

pub(crate) fn record(log: &mut DecisionLog, fact: Fact) {
    let at = log
        .facts
        .partition_point(|held| order_key(held) <= order_key(&fact));
    log.facts.insert(at, fact);
}

pub(crate) fn record_fallback(log: &mut DecisionLog, error: &PlanError) {
    record(log, fact("fallback").with("error", variant(error)));
}

/// The error's variant, which is what a log can name the same on every backend: its message
/// carries node indices and text that a later task may reword.
fn variant(error: &PlanError) -> &'static str {
    match error {
        PlanError::Unsupported(_) => "Unsupported",
        PlanError::Invalid(_) => "Invalid",
        PlanError::UnbufferedHold { .. } => "UnbufferedHold",
        PlanError::HoldCycle { .. } => "HoldCycle",
        PlanError::UncappedAccumulator { .. } => "UncappedAccumulator",
    }
}

/// Kind, then the `scan=` ordinal (none first), then the line.
fn order_key(fact: &Fact) -> (&str, Option<u64>, String) {
    let ordinal = fact
        .fields
        .iter()
        .find(|(key, _)| key == "scan")
        .and_then(|(_, value)| value.parse().ok());
    (&fact.kind, ordinal, line(fact))
}

fn line(fact: &Fact) -> String {
    let mut out = fact.kind.clone();
    for (key, value) in &fact.fields {
        out.push_str(&format!(" {key}={value}"));
    }
    out
}

pub(crate) fn text(log: &DecisionLog) -> String {
    let rules = match log.rules.is_empty() {
        true => NONE.to_string(),
        false => log.rules.join(","),
    };
    let mut out = format!("{RULES}{rules}\n");
    for fact in &log.facts {
        out.push_str(&line(fact));
        out.push('\n');
    }
    out
}

pub(crate) fn parse(text: &str) -> Result<DecisionLog, String> {
    let mut lines = text.lines();
    let header = lines.next().unwrap_or_default();
    let rules = header
        .strip_prefix(RULES)
        .ok_or_else(|| format!("a decision log opens with `{RULES}`, not `{header}`"))?;
    let mut log = match rules {
        NONE => opened(OptimizerKnobs::default()),
        named => opened(knobs::named(named)?),
    };
    for line in lines {
        let mut words = line.split(' ');
        let kind = words.next().filter(|kind| is_word(kind));
        let kind = kind.ok_or_else(|| format!("`{line}` opens with no kind"))?;
        let mut read = fact(kind);
        for word in words {
            let (key, value) = word
                .split_once('=')
                .filter(|(key, value)| is_word(key) && is_value(value))
                .ok_or_else(|| format!("`{word}` in `{line}` is not key=value"))?;
            read = with(read, key, value);
        }
        record(&mut log, read);
    }
    Ok(log)
}

fn is_word(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn is_value(text: &str) -> bool {
    !text.is_empty() && !text.contains([' ', '=', '\n'])
}
