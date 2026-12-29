//! The reader of stage F's `differences.txt`. The docstring of `scripts/exec_model/reference.py`
//! states its grammar. Stage F's list takes two values of `<node>`: `cost` and
//! `fact:<kind>.<field>`.

use crate::optimizer::{DecisionLog, Fact};
use crate::planner::OptimizerKnobs;
use crate::test_support::MODES;

/// One line of the file.
#[derive(Debug)]
pub(crate) struct Difference {
    pub(crate) query: String,
    /// A mode, or `*` for each of the five.
    mode: String,
    pub(crate) what: What,
    /// The whole line, for a check to name.
    pub(crate) line: String,
}

/// What differs between the engine and stage F.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum What {
    /// The opt cost and stage F's `optimized` cost.
    Cost,
    Fact(Field),
}

/// A field of one kind of fact: `build.outside_started` is kind `build`, name `outside_started`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Field {
    pub(crate) kind: String,
    pub(crate) name: String,
}

impl Difference {
    pub(crate) fn is_at(&self, mode: &str) -> bool {
        self.mode == "*" || self.mode == mode
    }
}

/// Every line of `text` that names a difference, or an `Err` naming the first line that the
/// grammar does not allow.
pub(crate) fn read(text: &str) -> Result<Vec<Difference>, String> {
    let known = log_fields();
    text.lines()
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|line| {
            difference(line, &known).map_err(|said| format!("`{line}` in differences.txt: {said}"))
        })
        .collect()
}

fn difference(line: &str, known: &[Field]) -> Result<Difference, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [query, mode, node, _cause, ..] = words[..] else {
        return Err("a difference is `<query> <mode|*> <node> <cause>`".to_string());
    };
    if mode != "*" && !MODES.iter().any(|known| known.name == mode) {
        return Err(format!("`{mode}` is no mode"));
    }
    let what = match (node, node.strip_prefix("fact:")) {
        ("cost", _) => What::Cost,
        (_, Some(named)) => known
            .iter()
            .find(|field| format!("{}.{}", field.kind, field.name) == named)
            .map(|field| What::Fact(field.clone()))
            .ok_or_else(|| format!("no fact that `filters` writes has `{named}`"))?,
        _ => return Err(format!("stage F's list does not take `{node}`")),
    };
    Ok(Difference {
        query: query.to_string(),
        mode: mode.to_string(),
        what,
        line: line.to_string(),
    })
}

/// The fields that the `fact:` lines of `text` name for `query` at `mode`, each once.
pub(crate) fn fact_fields(text: &str, query: &str, mode: &str) -> Result<Vec<Field>, String> {
    let mut fields: Vec<Field> = read(text)?
        .into_iter()
        .filter(|named| named.query == query && named.is_at(mode))
        .filter_map(|named| match named.what {
            What::Fact(field) => Some(field),
            What::Cost => None,
        })
        .collect();
    fields.sort();
    fields.dedup();
    Ok(fields)
}

/// Every field of the three fact kinds that `filters` writes, read off one fact of each kind.
fn log_fields() -> Vec<Field> {
    let mut log = DecisionLog::new(OptimizerKnobs::default());
    log.record(Fact::build(&[], &[], None, 0, false));
    log.record(Fact::scan(0, &[], false, Some(&[])));
    log.record(Fact::fired(0, 0));
    let text = log.text();
    let facts = text.lines().skip(1).map(|fact| fact.split(' '));
    facts
        .flat_map(|mut words| {
            let kind = words.next().expect("a fact opens with its kind");
            words.map(move |word| Field {
                kind: kind.to_string(),
                name: word
                    .split('=')
                    .next()
                    .expect("a field has a name")
                    .to_string(),
            })
        })
        .collect()
}
