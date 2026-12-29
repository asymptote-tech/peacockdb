//! The answers of the executor of the fused plan against DuckDB's: each row of every
//! `fused-exec-status.tsv` holds the status its answer sets. build-test.md, **The fused-exec
//! answer check**.

use peacockdb_core::test_support::{
    AnswerVerdict, BENCHMARK_SETS, FusedExecRow, fused_exec_status_for, fused_exec_status_name,
    fused_exec_status_path, fused_exec_verdict, fused_exec_verdict_in_any_order,
    parse_fused_exec_statuses, replace_fused_exec_statuses, write_fused_exec_statuses,
};

/// The note of a row whose answer has DuckDB's rows, with rows that tie on every sort key in
/// another order (#306). `scripts/fused_exec/causes.py` reads the same note.
const TIES_NOTE: &str = "#306";

const REWRITE: &str = "UPDATE_CANONICAL=1 cargo test --features rust-only -p peacockdb-core \
                       --test test_cpu_corpus -- every_fused_exec_status_meets_its_answer";

/// Each row of the status file of each benchmark holds the status its answer sets against
/// DuckDB's. Under `UPDATE_CANONICAL=1` the statuses are written instead, and nothing else in the
/// file moves. A benchmark with no status file fails, naming the command that writes it. A row
/// noted [`TIES_NOTE`] meets DuckDB's answer in any order, with or without the rewrite.
#[tokio::test]
async fn every_fused_exec_status_meets_its_answer() {
    let update = std::env::var("UPDATE_CANONICAL").is_ok();
    let mut problems = Vec::new();
    for &(dataset, sf) in BENCHMARK_SETS {
        let path = fused_exec_status_path(dataset, sf);
        let Ok(text) = std::fs::read_to_string(&path) else {
            problems.push(format!(
                "{} does not exist: run scripts/fused_exec/execute.py {dataset}",
                path.display()
            ));
            continue;
        };
        let recorded = parse_fused_exec_statuses(&text);
        let mut set = recorded.clone();
        for row in &mut set {
            let verdict = fused_exec_verdict(dataset, sf, &row.query).await;
            match fused_exec_status_for(verdict) {
                Ok(status) => row.status = status,
                Err(said) => {
                    problems.push(format!("{dataset}/{} on the executor: {said}", row.query))
                }
            }
            if row.note == TIES_NOTE {
                let in_any_order = fused_exec_verdict_in_any_order(dataset, sf, &row.query).await;
                problems.extend(ties_problem(dataset, &row.query, in_any_order));
            }
        }
        match update {
            true if set != recorded => {
                replace_fused_exec_statuses(dataset, sf, &write_fused_exec_statuses(&set))
            }
            true => {}
            false => problems.extend(status_moves(dataset, &recorded, &set)),
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

/// A line for a row noted [`TIES_NOTE`] whose answer does not meet DuckDB's in any order.
fn ties_problem(dataset: &str, query: &str, in_any_order: AnswerVerdict) -> Option<String> {
    match in_any_order {
        AnswerVerdict::Meets => None,
        other => Some(format!(
            "{dataset}/{query} is noted {TIES_NOTE}, rows that tie on the sort keys in another \
             order, and in any order its answer against DuckDB's is {other:?}"
        )),
    }
}

/// A line for each row whose recorded status is not the one its answer sets.
fn status_moves(dataset: &str, recorded: &[FusedExecRow], set: &[FusedExecRow]) -> Vec<String> {
    recorded
        .iter()
        .zip(set)
        .filter(|(was, now)| was.status != now.status)
        .map(|(was, now)| {
            format!(
                "{dataset}/{} is `{}` in fused-exec-status.tsv and its answer against DuckDB's \
                 makes it `{}` — rerun with {REWRITE}",
                was.query,
                fused_exec_status_name(was.status),
                fused_exec_status_name(now.status)
            )
        })
        .collect()
}

/// A row marked `wrong` whose answer meets DuckDB's is named, with the rewrite; its note stays.
#[test]
fn a_row_that_meets_marked_wrong_is_named() {
    let recorded = parse_fused_exec_statuses("query\tstatus\tnote\nq1\twrong\t#401\nq2\tok\t-\n");
    let mut set = recorded.clone();
    set[0].status = peacockdb_core::test_support::FusedExecStatus::Ok;
    let moves = status_moves("tpch", &recorded, &set);
    assert_eq!(moves.len(), 1, "{moves:?}");
    assert!(
        moves[0].contains("tpch/q1 ") && moves[0].contains("UPDATE_CANONICAL=1"),
        "{}",
        moves[0]
    );
    assert_eq!(
        write_fused_exec_statuses(&set),
        "query\tstatus\tnote\nq1\tok\t#401\nq2\tok\t-\n"
    );
}

/// A ties note holds only an answer that meets DuckDB's once the rows of both are sorted.
#[test]
fn a_ties_note_on_an_answer_with_other_rows_is_named() {
    assert_eq!(ties_problem("tpcds", "q18", AnswerVerdict::Meets), None);
    let other = AnswerVerdict::Differs("row 100: AAAAAAAAAAILAAAA against AAAAAAAAAAIMAAAA".into());
    let said = ties_problem("tpcds", "q18", other).expect("a row DuckDB lacks is named");
    assert!(said.contains("tpcds/q18 is noted #306"), "{said}");
}
