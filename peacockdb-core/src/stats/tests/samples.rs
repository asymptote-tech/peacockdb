//! The samples: `analyze`'s text on crafted tables and, byte for byte, the committed sf1 files;
//! the file read back; and a `LIKE`'s share of a sampled column.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Int64Array, LargeStringArray, StringArray};
use datafusion::parquet::data_type::{ByteArray, ByteArrayType};
use datafusion::parquet::file::writer::SerializedFileWriter;
use datafusion::parquet::schema::parser::parse_message_type;

use crate::stats::samples::sampled_text;
use crate::stats::{Method, Samples};
use crate::test_support::{data_dir_for, testdata_root};
use crate::tests::parquet::{scratch, write_table};

fn strings(values: Vec<Option<&str>>) -> ArrayRef {
    Arc::new(StringArray::from(values)) as ArrayRef
}

#[test]
fn a_table_under_1024_rows_gives_every_row_with_each_escape() {
    let dir = scratch("samples_escapes").join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    let values = vec![
        Some("a\\b"),
        Some("line\nbreak"),
        None,
        Some("cr\rtab\t"),
        Some(""),
    ];
    write_table(
        &dir,
        "t",
        vec![
            (
                "k",
                Arc::new(Int64Array::from(vec![1, 2, 3, 4, 5])) as ArrayRef,
            ),
            ("s", strings(values)),
        ],
        2,
    );
    let expected = "== t.s null_ppm=200000\na\\\\b\nline\\nbreak\n\\N\ncr\\rtab\\t\n\n";
    assert_eq!(sampled_text(&dir).expect("the samples"), expected);
}

/// `<dir>/t.parquet`: one STRING column of one value that is not UTF-8, which the count reads as
/// bytes and the sampler refuses.
fn write_unreadable_string(dir: &Path) {
    let schema = parse_message_type("message t { REQUIRED BYTE_ARRAY s (STRING); }").unwrap();
    let file = std::fs::File::create(dir.join("t.parquet")).unwrap();
    let mut writer = SerializedFileWriter::new(file, Arc::new(schema), Default::default()).unwrap();
    let mut group = writer.next_row_group().unwrap();
    let mut column = group.next_column().unwrap().expect("the column");
    let values = [ByteArray::from(vec![0xffu8, 0xfe])];
    let written = column
        .typed::<ByteArrayType>()
        .write_batch(&values, None, None);
    written.unwrap();
    column.close().unwrap();
    group.close().unwrap();
    writer.close().unwrap();
}

#[test]
fn a_table_the_sampler_cannot_read_leaves_no_sidecar_written() {
    let dir = scratch("samples_unreadable").join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    write_unreadable_string(&dir);
    let found = crate::stats::analyze(&dir, Method::Exact, None, None, None);
    let sampler = sampled_text(&dir).expect_err("a string the sampler refuses");
    assert_eq!(found, Err(sampler));
    let stats = dir.parent().unwrap().join("stats");
    assert!(!stats.join("toy.sf1.json").exists());
    assert!(!stats.join("toy.sf1.samples").exists());
}

#[test]
fn a_table_of_no_row_gives_its_headings_only_and_tables_go_by_file() {
    let dir = scratch("samples_empty").join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    let large = Arc::new(LargeStringArray::from(vec![Some("x"), None])) as ArrayRef;
    write_table(&dir, "b", vec![("l", large)], 8);
    write_table(
        &dir,
        "a",
        vec![("s", strings(vec![])), ("t", strings(vec![]))],
        8,
    );
    let expected = "== a.s null_ppm=0\n== a.t null_ppm=0\n== b.l null_ppm=500000\nx\n\\N\n";
    assert_eq!(sampled_text(&dir).expect("the samples"), expected);
}

#[test]
fn a_large_table_gives_the_row_at_each_1024th_of_its_rows() {
    let dir = scratch("samples_positions").join("toy.sf1");
    std::fs::create_dir_all(&dir).expect("the dataset directory");
    let rows = 3000;
    let values: Vec<String> = (0..rows).map(|i| format!("v{i}")).collect();
    let array = Arc::new(StringArray::from(values)) as ArrayRef;
    write_table(&dir, "t", vec![("s", array)], 700);
    let text = sampled_text(&dir).expect("the samples");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1 + 1024);
    assert_eq!(lines[1], "v0");
    assert_eq!(lines[2], format!("v{}", rows / 1024));
    assert_eq!(lines[1024], format!("v{}", 1023 * rows / 1024));
}

fn assert_resamples(dataset: &str) {
    let path = testdata_root().join(format!("stats/{dataset}.sf1.samples"));
    let committed = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let made = sampled_text(&data_dir_for(dataset, "1")).unwrap_or_else(|e| panic!("{e}"));
    assert!(
        made.as_bytes() == committed.as_slice(),
        "{dataset}: the samples differ from {}: run `peacockdb analyze` over the data",
        path.display()
    );
}

#[test]
fn the_tpch_samples_are_what_analyze_writes() {
    assert_resamples("tpch");
}

#[test]
fn the_tpcds_samples_are_what_analyze_writes() {
    assert_resamples("tpcds");
}

#[test]
fn the_pbench_samples_are_what_analyze_writes() {
    assert_resamples("pbench");
}

#[test]
fn every_committed_sf1_samples_file_opens_beside_its_data() {
    for dataset in ["tpch", "tpcds", "pbench"] {
        Samples::open_beside(&data_dir_for(dataset, "1")).unwrap_or_else(|e| panic!("{e}"));
    }
}

#[test]
fn a_missing_or_malformed_samples_file_fails_the_opening() {
    let dir = scratch("samples_missing");
    assert!(Samples::open(&dir.join("none.samples")).is_err());
    let bad = dir.join("bad.samples");
    std::fs::write(&bad, "a value before any heading\n").expect("the file");
    assert!(Samples::open(&bad).is_err());
    std::fs::write(&bad, "== t.s null_ppm=0\nan \\x escape\n").expect("the file");
    assert!(Samples::open(&bad).is_err());
}

#[test]
fn a_like_keeps_the_share_of_the_sampled_values_it_matches_less_the_nulls() {
    let samples = Samples::parse("== part.name null_ppm=250000\nforest 1\ngreen 2\ngreen 3\n\\N\n")
        .expect("the samples");
    let share = samples
        .share("part", "name", "forest%", false)
        .expect("a sample");
    assert!((share - (1.0 / 3.0) * 0.75).abs() < 1e-12, "{share}");
    let share = samples
        .share("part", "name", "forest%", true)
        .expect("a sample");
    assert!((share - (2.0 / 3.0) * 0.75).abs() < 1e-12, "{share}");
    assert_eq!(samples.share("part", "size", "forest%", false), None);
    assert_eq!(samples.share("supply", "name", "forest%", false), None);
}

#[test]
fn a_like_no_sampled_value_matches_keeps_one_in_2048() {
    let samples = Samples::parse("== part.name null_ppm=0\ngreen 2\n").expect("the samples");
    assert_eq!(
        samples.share("part", "name", "forest%", false),
        Some(1.0 / 2048.0)
    );
    assert_eq!(
        samples.share("part", "name", "forest%", true),
        Some(1.0 - 1.0 / 2048.0)
    );
    let none = Samples::parse("== part.name null_ppm=1000000\n\\N\n").expect("the samples");
    assert_eq!(none.share("part", "name", "%", false), Some(0.0));
}

#[test]
fn a_pattern_matches_case_sensitively_with_two_wildcards_across_a_newline() {
    let samples = Samples::parse("== t.s null_ppm=0\nabc\nAbc\na\\nc\nab\nabcd\nx%y\nx\\\\y\n")
        .expect("the samples");
    let share = |pattern: &str| samples.share("t", "s", pattern, false).expect("a sample") * 7.0;
    assert!((share("a_c") - 2.0).abs() < 1e-9); // abc, a\nc
    assert!((share("a%") - 4.0).abs() < 1e-9); // abc, a\nc, ab, abcd
    assert!((share("%c%") - 4.0).abs() < 1e-9); // abc, Abc, a\nc, abcd
    assert!((share("x%y") - 2.0).abs() < 1e-9); // x%y, x\y
    assert!((share("x\\y") - 1.0).abs() < 1e-9); // the backslash is itself
    assert!((share("") - 1.0 / 2048.0 * 7.0).abs() < 1e-9);
}
