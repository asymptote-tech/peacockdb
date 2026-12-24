//! The device's answer against a committed section, shown failing: no device, no file.

use std::sync::Arc;

use datafusion::arrow::array::{Float64Array, Int32Array, RecordBatch};
use datafusion::arrow::datatypes::{DataType, Field, Schema};

use super::{
    GpuResultMode, STDDEV_TOLERANCE, declared_class, device_answer_matches, gpu_result_mode,
};
use crate::test_support::answer_rule::CellClass;
use crate::test_support::{AnswerOrder, CorpusDeclaration, RowOrder, stem};

/// Row for row, as a `no_sort` section was compared before it took its sort keys.
const SEQUENCE: AnswerOrder = AnswerOrder::Sequence;

fn answer() -> Vec<RecordBatch> {
    let schema = Arc::new(Schema::new(vec![
        Field::new("k", DataType::Int32, false),
        Field::new("v", DataType::Float64, false),
    ]));
    vec![
        RecordBatch::try_new(
            schema,
            vec![
                Arc::new(Int32Array::from(vec![1, 2])),
                Arc::new(Float64Array::from(vec![0.5, 1.25])),
            ],
        )
        .expect("a batch"),
    ]
}

/// A section as `mini.result.txt` holds one: the mode that wrote it, then the table.
fn section(rows: &[&str]) -> String {
    let mut out = "mode=tp1-single\n+---+------+\n| k | v    |\n+---+------+\n".to_string();
    for row in rows {
        out.push_str(row);
        out.push('\n');
    }
    out + "+---+------+\n"
}

fn right() -> String {
    section(&["| 1 | 0.5  |", "| 2 | 1.25 |"])
}

#[test]
fn the_device_comparison_accepts_the_right_answer() {
    assert_eq!(
        device_answer_matches(&right(), "golden(sort, exact)", &SEQUENCE, &answer()),
        Ok(())
    );
    assert_eq!(
        device_answer_matches(&right(), "golden(sort, approx_std)", &SEQUENCE, &answer()),
        Ok(())
    );
}

#[test]
fn the_device_comparison_fails_on_a_wrong_row_under_either_golden_oracle() {
    let wrong = section(&["| 1 | 0.5  |", "| 3 | 1.25 |"]);
    assert!(device_answer_matches(&wrong, "golden(sort, exact)", &SEQUENCE, &answer()).is_err());
    assert!(
        device_answer_matches(&wrong, "golden(sort, approx_std)", &SEQUENCE, &answer()).is_err()
    );
}

#[test]
fn the_device_comparison_fails_on_a_missing_row() {
    let short = section(&["| 1 | 0.5  |"]);
    assert!(device_answer_matches(&short, "golden(sort, exact)", &SEQUENCE, &answer()).is_err());
    assert!(
        device_answer_matches(&short, "golden(sort, approx_std)", &SEQUENCE, &answer()).is_err()
    );
}

/// The tolerance is a tolerance and not a shrug: a digit inside it passes and the next one
/// out fails, so the two bounds are asserted rather than one of them.
#[test]
fn the_device_comparison_holds_a_digit_to_the_tolerance_under_approx_std() {
    let near = section(&["| 1 | 0.5  |", "| 2 | 1.2500000000001 |"]);
    let far = section(&["| 1 | 0.5  |", "| 2 | 1.26 |"]);
    assert_eq!(
        device_answer_matches(&near, "golden(sort, approx_std)", &SEQUENCE, &answer()),
        Ok(())
    );
    assert!(device_answer_matches(&far, "golden(sort, approx_std)", &SEQUENCE, &answer()).is_err());
    assert!(device_answer_matches(&near, "golden(sort, exact)", &SEQUENCE, &answer()).is_err());
}

/// `live_cpu` compares against a cpu run at the same mode, which this function has not got.
/// It says so rather than passing over a section it was never meant to read.
#[test]
fn live_cpu_is_not_a_section_comparison() {
    assert!(
        device_answer_matches(&right(), "live_cpu", &SEQUENCE, &answer())
            .expect_err("live_cpu has no section to read")
            .contains("live_cpu")
    );
}

#[test]
#[should_panic(
    expected = "golden(sort, exact)|golden(sort, approx_std)|golden(no_sort, exact)|golden(no_sort, approx_std)|live_cpu"
)]
fn an_unknown_gpu_oracle_names_the_accepted_set() {
    let _ = device_answer_matches(&right(), "golden_exact", &SEQUENCE, &answer());
}

/// An EMPTY `PCK_WRITE_GPU_RESULT` is not recording. `build-test-shadgpu.sh` exports the
/// variable on every cycle, so empty is what an ordinary `--run` sends; read as a version it
/// wrote `gpu-result-.txt` on every cycle, and `--pull-results` then found a file to bring
/// home whether or not the operator asked to record.
#[test]
fn an_empty_recording_variable_is_not_a_version() {
    use super::{GpuRecording, gpu_recording_asked};
    assert_eq!(gpu_recording_asked(None), GpuRecording::No);
    assert_eq!(gpu_recording_asked(Some("")), GpuRecording::No);
    assert_eq!(gpu_recording_asked(Some("1")), GpuRecording::Committed);
    assert_eq!(
        gpu_recording_asked(Some("26.02")),
        GpuRecording::Versioned("26.02".to_string())
    );
}

/// A NaN against a number is a difference, under the tolerant oracle too. `NaN > tol` is
/// false, so a bare magnitude test accepts a device cell that came back NaN where the golden
/// holds a value — the shape a failed reduction has.
#[test]
fn the_device_comparison_fails_on_a_nan_against_a_number() {
    let nan = section(&["| 1 | 0.5  |", "| 2 | NaN  |"]);
    assert!(device_answer_matches(&nan, "golden(sort, approx_std)", &SEQUENCE, &answer()).is_err());
    assert!(device_answer_matches(&nan, "golden(sort, exact)", &SEQUENCE, &answer()).is_err());
}

/// The release a benchmark's `cudf=` names: the patch level too, padded like the minor, so the
/// pinned 25.02.02 reads as itself. The real headers are the fixtures.
#[test]
fn the_cudf_release_is_read_with_its_patch_padded() {
    use super::cudf_release_of_config;
    let real = "#pragma once\n\n#define CUDF_VERSION_MAJOR 25\n#define CUDF_VERSION_MINOR 2\n\
                #define CUDF_VERSION_PATCH 2\n";
    assert_eq!(cudf_release_of_config(real).as_deref(), Some("25.02.02"));
    let next = "#define CUDF_VERSION_MAJOR 26\n#define CUDF_VERSION_MINOR 2\n\
                #define CUDF_VERSION_PATCH 1\n";
    assert_eq!(cudf_release_of_config(next).as_deref(), Some("26.02.01"));
    let no_patch = "#define CUDF_VERSION_MAJOR 26\n#define CUDF_VERSION_MINOR 2\n";
    assert_eq!(cudf_release_of_config(no_patch), None);
    assert_eq!(cudf_release_of_config(""), None);
}

/// cuDF's own `version_config.hpp`, the text `build.rs` copies into the build. The real 25.02
/// header is the fixture, because the one digit that matters is the zero: cuDF's `MINOR` is `2`
/// and every path, gitignore line and spec sentence in the tree says `25.02`.
#[test]
fn the_cudf_version_is_read_from_its_header_with_the_minor_padded() {
    use super::cudf_version_of_config;
    let real = "#pragma once\n\n#define CUDF_VERSION_MAJOR 25\n#define CUDF_VERSION_MINOR 2\n\
                #define CUDF_VERSION_PATCH 2\n";
    assert_eq!(cudf_version_of_config(real).as_deref(), Some("25.02"));
    let next = "#define CUDF_VERSION_MAJOR 26\n#define CUDF_VERSION_MINOR 2\n";
    assert_eq!(cudf_version_of_config(next).as_deref(), Some("26.02"));
    let october = "#define CUDF_VERSION_MAJOR 25\n#define CUDF_VERSION_MINOR 10\n";
    assert_eq!(cudf_version_of_config(october).as_deref(), Some("25.10"));
    // A rust-only build has no cuDF, so `build.rs` writes an empty file rather than a value
    // nothing checked.
    assert_eq!(cudf_version_of_config(""), None);
    assert_eq!(
        cudf_version_of_config("#define CUDF_VERSION_MAJOR 25\n"),
        None
    );
}

/// Both axes decode through `stringify!`'s spacing.
#[test]
fn the_gpu_oracle_grammar_decodes_both_axes() {
    assert_eq!(
        gpu_result_mode("golden(sort, approx_std)"),
        GpuResultMode::Golden {
            order: RowOrder::Sort,
            approx_std: true
        }
    );
    assert_eq!(
        gpu_result_mode("golden (no_sort , exact)"),
        GpuResultMode::Golden {
            order: RowOrder::NoSort,
            approx_std: false
        }
    );
    assert_eq!(gpu_result_mode("live_cpu"), GpuResultMode::LiveCpu);
}

/// A section the cpu wrote in engine order — `| 2 |` above `| 1 |` — still serves a
/// `golden(sort, …)` line: the section's rows are sorted before comparing, as the device's are.
#[test]
fn golden_sort_sorts_a_section_written_in_engine_order() {
    let engine_order = section(&["| 2 | 1.25 |", "| 1 | 0.5  |"]);
    for oracle in ["golden(sort, exact)", "golden(sort, approx_std)"] {
        assert_eq!(
            device_answer_matches(&engine_order, oracle, &SEQUENCE, &answer()),
            Ok(())
        );
    }
}

/// Under `no_sort` the device's rows, in the order they arrived, meet the section's row for
/// row: the device answering `1, 2` against a section holding `2, 1` is out of order.
#[test]
fn golden_no_sort_fails_on_two_swapped_rows() {
    let engine_order = section(&["| 2 | 1.25 |", "| 1 | 0.5  |"]);
    for oracle in ["golden(no_sort, exact)", "golden(no_sort, approx_std)"] {
        let said = device_answer_matches(&engine_order, oracle, &SEQUENCE, &answer())
            .expect_err("two rows out of order");
        assert!(said.contains("row 0"), "{oracle}: {said}");
    }
}

#[test]
fn golden_no_sort_passes_rows_in_the_same_order() {
    let near = section(&["| 1 | 0.5  |", "| 2 | 1.2500000000001 |"]);
    assert_eq!(
        device_answer_matches(&right(), "golden(no_sort, exact)", &SEQUENCE, &answer()),
        Ok(())
    );
    assert_eq!(
        device_answer_matches(&near, "golden(no_sort, approx_std)", &SEQUENCE, &answer()),
        Ok(())
    );
    assert!(device_answer_matches(&near, "golden(no_sort, exact)", &SEQUENCE, &answer()).is_err());
}

/// #306: under `no_sort` the device's rows meet the section's by their sort keys, and rows tied
/// on every key may come in either order. Keyed on `k` alone the two rows do not tie, so a swap
/// is still out of order.
#[test]
fn golden_no_sort_meets_rows_tied_on_every_key_in_another_order() {
    let engine_order = section(&["| 2 | 1.25 |", "| 1 | 0.5  |"]);
    let on_nothing = AnswerOrder::Keyed {
        keys: vec![],
        skip: 0,
        fetch: None,
    };
    let on_k = AnswerOrder::Keyed {
        keys: vec![0],
        skip: 0,
        fetch: None,
    };
    for oracle in ["golden(no_sort, exact)", "golden(no_sort, approx_std)"] {
        assert_eq!(
            device_answer_matches(&engine_order, oracle, &on_nothing, &answer()),
            Ok(()),
            "{oracle}"
        );
        assert!(
            device_answer_matches(&engine_order, oracle, &on_k, &answer()).is_err(),
            "{oracle}"
        );
    }
}

/// The class a query's line declares for the device: q39's `approx_std` the tolerance, an
/// `exact` line and a `live_cpu` one exact. A hyphenated query finds its line through `stem`, and
/// a query with no line is an `Err`.
#[test]
fn the_class_is_the_one_the_line_declares() {
    assert_eq!(
        declared_class("tpcds", "1", "q39"),
        Ok(CellClass::Within(STDDEV_TOLERANCE))
    );
    assert_eq!(declared_class("tpch", "1", "q2"), Ok(CellClass::Exact));
    assert_eq!(
        declared_class("tpch", "1", "filter-project"),
        Ok(CellClass::Exact)
    );
    assert_eq!(
        declared_class("tpch", "1", "anti-join"),
        Ok(CellClass::Exact)
    );
    let said = declared_class("tpch", "1", "q999").expect_err("no line");
    assert!(said.contains("tpch/q999"), "{said}");
}

/// Every line of the corpus is declared in this binary, and each one's `gpu_oracle` decodes to
/// a class.
#[test]
fn every_line_declares_a_class() {
    let lines: Vec<&CorpusDeclaration> = inventory::iter::<CorpusDeclaration>.into_iter().collect();
    assert!(lines.len() > 200, "{} lines declared", lines.len());
    for line in lines {
        let query = stem(line.query);
        declared_class(line.dataset, line.sf, &query)
            .unwrap_or_else(|said| panic!("{}/{query}: {said}", line.dataset));
    }
}
