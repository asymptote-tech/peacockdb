//! The statuses of the executor of the fused plan, `testdata/goldens/<ds>.sf<sf>/
//! fused-exec-status.tsv`: a row per query of a benchmark's plan. `scripts/fused_exec/outputs.py`
//! writes a new query's row `unverified`. This is the format's one Rust reader and writer, the
//! inverse of each other. The status a row's answer sets is decided here too.

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::path::PathBuf;

use super::{AnswerVerdict, FusedExecRow, FusedExecStatus, golden_dir_for};

/// The column line, as `outputs.py` writes it.
const COLUMNS: &str = "query\tstatus\tnote";

/// What a row writes for a note it has none of.
const NONE: &str = "-";

pub(crate) fn parse(text: &str) -> Vec<FusedExecRow> {
    let mut lines = text.lines();
    let header = lines.next().unwrap_or("");
    if header != COLUMNS {
        refused(1, header, &format!("the column line is not {COLUMNS:?}"));
    }
    let mut seen = BTreeSet::new();
    lines
        .enumerate()
        .map(|(index, line)| {
            let number = index + 2;
            let row = row(line).unwrap_or_else(|why| refused(number, line, &why));
            if !seen.insert(row.query.clone()) {
                refused(number, line, "the query is listed twice");
            }
            row
        })
        .collect()
}

pub(crate) fn write(rows: &[FusedExecRow]) -> String {
    let mut text = format!("{COLUMNS}\n");
    for row in rows {
        let note = if row.note.is_empty() { NONE } else { &row.note };
        text.push_str(&format!(
            "{}\t{}\t{note}\n",
            row.query,
            status_name(row.status)
        ));
    }
    text
}

pub(crate) fn path(dataset: &str, sf: &str) -> PathBuf {
    golden_dir_for(dataset, sf).join("fused-exec-status.tsv")
}

pub(crate) fn status_for(verdict: AnswerVerdict) -> Result<FusedExecStatus, String> {
    match verdict {
        AnswerVerdict::Meets => Ok(FusedExecStatus::Ok),
        AnswerVerdict::Differs(_) => Ok(FusedExecStatus::Wrong),
        AnswerVerdict::NoReference => Ok(FusedExecStatus::Unverified),
        AnswerVerdict::Unanswered(said) => Err(format!("no status can be set: {said}")),
    }
}

/// A status as the file spells it.
pub(crate) fn status_name(status: FusedExecStatus) -> &'static str {
    match status {
        FusedExecStatus::Ok => "ok",
        FusedExecStatus::Wrong => "wrong",
        FusedExecStatus::Unverified => "unverified",
    }
}

fn row(line: &str) -> Result<FusedExecRow, String> {
    let fields: Vec<&str> = line.split('\t').collect();
    let [query, status, note] = fields[..] else {
        return Err(format!("not three fields: {COLUMNS:?}"));
    };
    let status = match status {
        "ok" => FusedExecStatus::Ok,
        "wrong" => FusedExecStatus::Wrong,
        "unverified" => FusedExecStatus::Unverified,
        other => {
            return Err(format!(
                "unknown status {other:?} (expected ok, wrong or unverified)"
            ));
        }
    };
    Ok(FusedExecRow {
        query: query.to_string(),
        status,
        note: if note == NONE {
            String::new()
        } else {
            note.to_string()
        },
    })
}

fn refused(number: usize, line: &str, why: &str) -> ! {
    panic!("fused-exec status line {number} {line:?}: {why}")
}
