//! The CLI as a user runs it: a query over a dataset directory, and `analyze`, which asks for no
//! query, over pbench's committed tables.

use std::path::PathBuf;
use std::process::{Command, Output};

fn testdata() -> PathBuf {
    match std::env::var_os("PEACOCK_TESTDATA_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../testdata"),
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("peacockdb_cli_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory");
    dir
}

fn peacockdb(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_peacockdb"))
        .args(args)
        .output()
        .expect("the CLI runs")
}

fn said(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

#[test]
fn a_query_runs_over_its_data_dir_as_before() {
    let data = testdata().join("tpch.minimal");
    let output = peacockdb(&[
        "--data-dir",
        data.to_str().expect("a path"),
        "--query",
        "select n_name from nation where n_nationkey = 7",
        "--target-partitions",
        "1",
    ]);
    assert!(output.status.success(), "{}", said(&output));
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("GERMANY"),
        "{}",
        said(&output)
    );
}

#[test]
fn a_query_without_its_data_dir_is_refused() {
    let output = peacockdb(&["--query", "select 1"]);
    assert!(!output.status.success());
    assert!(said(&output).contains("--data-dir"), "{}", said(&output));
}

/// `analyze <dir>` needs no `--query`, and counts pbench to its committed sidecar and samples it
/// to its committed samples, beside the sidecar.
#[test]
fn analyze_asks_for_no_query_and_counts_the_committed_sidecar() {
    let out = scratch("analyze").join("pbench.sf1.json");
    let data = testdata().join("pbench.sf1");
    let output = peacockdb(&[
        "analyze",
        data.to_str().expect("a path"),
        "--exact",
        "--out",
        out.to_str().expect("a path"),
    ]);
    assert!(output.status.success(), "{}", said(&output));
    let committed = std::fs::read(testdata().join("stats/pbench.sf1.json")).expect("the sidecar");
    assert!(std::fs::read(&out).expect("the written sidecar") == committed);
    let samples = std::fs::read(out.with_file_name("pbench.sf1.samples")).expect("the samples");
    let committed = std::fs::read(testdata().join("stats/pbench.sf1.samples")).expect("committed");
    assert!(samples == committed);
}

/// `--asked` inserts the set a decision log names into the list and counts it.
#[test]
fn analyze_asked_inserts_a_logged_set_and_counts_it() {
    let dir = scratch("asked");
    let (list, log, out) = (
        dir.join("pbench.composites"),
        dir.join("decisions.txt"),
        dir.join("pbench.sf1.json"),
    );
    std::fs::write(&list, "").expect("the list");
    std::fs::write(
        &log,
        "rules=order\nasked cluster=MJ1 table=fact columns=f_k,f_id\n",
    )
    .expect("the log");
    let data = testdata().join("pbench.sf1");
    let path = |p: &PathBuf| p.to_str().expect("a path").to_string();
    let output = peacockdb(&[
        "analyze",
        &path(&data),
        "--exact",
        "--composites",
        &path(&list),
        "--asked",
        &path(&log),
        "--out",
        &path(&out),
    ]);
    assert!(output.status.success(), "{}", said(&output));
    assert_eq!(
        std::fs::read_to_string(&list).expect("the list"),
        "fact(f_k, f_id)\n"
    );
    let sidecar = std::fs::read_to_string(&out).expect("the sidecar");
    // 20,000 rows less f_k's NULLs: a tuple with a NULL is not counted.
    assert!(
        sidecar
            .contains("{\"columns\": [\"f_k\", \"f_id\"], \"ndv\": 18966, \"method\": \"exact\"}"),
        "{sidecar}"
    );
}

#[test]
fn analyze_asked_without_a_list_is_refused() {
    let data = testdata().join("pbench.sf1");
    let output = peacockdb(&[
        "analyze",
        data.to_str().expect("a path"),
        "--asked",
        "log.txt",
    ]);
    assert!(!output.status.success());
    assert!(said(&output).contains("--composites"), "{}", said(&output));
}
