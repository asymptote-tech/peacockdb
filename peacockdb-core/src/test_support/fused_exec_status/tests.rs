//! The executor's status file over literal texts, and the texts the format refuses.

use crate::test_support::{
    AnswerVerdict, FusedExecRow, FusedExecStatus, fused_exec_status_for, parse_fused_exec_statuses,
    write_fused_exec_statuses,
};

const TEXT: &str = "query\tstatus\tnote\nq1\tok\t-\nq2\twrong\t#401\nq3\tunverified\t-\n";

fn row(query: &str, status: FusedExecStatus, note: &str) -> FusedExecRow {
    FusedExecRow {
        query: query.to_string(),
        status,
        note: note.to_string(),
    }
}

#[test]
fn reads_and_writes_back_its_rows() {
    let rows = parse_fused_exec_statuses(TEXT);
    assert_eq!(
        rows,
        vec![
            row("q1", FusedExecStatus::Ok, ""),
            row("q2", FusedExecStatus::Wrong, "#401"),
            row("q3", FusedExecStatus::Unverified, ""),
        ]
    );
    assert_eq!(write_fused_exec_statuses(&rows), TEXT);
}

#[test]
#[should_panic(expected = "line 1")]
fn refuses_a_text_with_no_column_line() {
    parse_fused_exec_statuses("q1\tok\t-\n");
}

#[test]
#[should_panic(expected = "unknown status \"failed\"")]
fn refuses_a_status_it_does_not_know() {
    parse_fused_exec_statuses("query\tstatus\tnote\nq1\tfailed\t-\n");
}

#[test]
#[should_panic(expected = "listed twice")]
fn refuses_a_query_listed_twice() {
    parse_fused_exec_statuses("query\tstatus\tnote\nq1\tok\t-\nq1\twrong\t-\n");
}

#[test]
fn an_answer_sets_its_status_or_says_why_it_cannot() {
    assert_eq!(
        fused_exec_status_for(AnswerVerdict::Meets),
        Ok(FusedExecStatus::Ok)
    );
    assert_eq!(
        fused_exec_status_for(AnswerVerdict::Differs("row 1".to_string())),
        Ok(FusedExecStatus::Wrong)
    );
    assert_eq!(
        fused_exec_status_for(AnswerVerdict::NoReference),
        Ok(FusedExecStatus::Unverified)
    );
    let said = fused_exec_status_for(AnswerVerdict::Unanswered("no file".to_string()));
    assert!(matches!(said, Err(text) if text.contains("no file")));
}
