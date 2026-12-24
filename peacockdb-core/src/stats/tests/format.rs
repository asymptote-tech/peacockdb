//! Format 3's text, which the committed sidecars are byte for byte, and its reader.

use std::sync::Arc;

use datafusion::arrow::array::{DictionaryArray, Int32Array, Int64Array, StringArray};
use datafusion::arrow::datatypes::Int32Type;

use crate::stats::Method;
use crate::stats::count::count_table;
use crate::stats::sidecar::{
    ColumnEntry, Fingerprint, SetEntry, Sidecar, TableEntry, mean_text, parse, text,
};
use crate::tests::parquet::{scratch, write_table};

#[test]
fn a_mean_length_is_rounded_to_three_places_and_keeps_one() {
    // 625,695 bytes over 10,000 rows, `supplier.s_comment`: the binary value lies below the half.
    assert_eq!(mean_text(625_695.0 / 10_000.0), "62.569");
    assert_eq!(mean_text(18.0), "18.0");
    assert_eq!(mean_text(7.08), "7.08");
    assert_eq!(mean_text(25.0544), "25.054");
    assert_eq!(mean_text(1.0005), "1.0");
    assert_eq!(mean_text(0.0), "0.0");
}

/// A string column's mean is its bytes over its non-NULL rows, and 0.0 where every row is NULL.
#[test]
fn a_string_column_counts_its_mean_length_over_its_values() {
    let dir = scratch("mean");
    let path = write_table(
        &dir,
        "t",
        vec![
            (
                "s",
                Arc::new(StringArray::from(vec![
                    Some("ab"),
                    None,
                    Some("abcd"),
                    Some(""),
                ])),
            ),
            ("n", Arc::new(StringArray::from(vec![None::<&str>; 4]))),
        ],
        2,
    );
    let entry = count_table(&path, &[], Method::Exact)
        .expect("counted")
        .entry();
    let means: Vec<Option<f64>> = entry.columns.iter().map(|(_, c)| c.avg_bytes).collect();
    assert_eq!(means, [Some(2.0), Some(0.0)]);
}

/// A column the file's Arrow schema hints as a dictionary is read as its values: a string's mean
/// length, and an integer's extent, which the span bound and the range check use.
#[test]
fn a_dictionary_column_is_read_as_its_values() {
    let dir = scratch("dictionary");
    let keys = || Int32Array::from(vec![0, 1, 0]);
    let strings = DictionaryArray::<Int32Type>::try_new(
        keys(),
        Arc::new(StringArray::from(vec!["ab", "abcd"])),
    )
    .expect("a dictionary");
    let integers =
        DictionaryArray::<Int32Type>::try_new(keys(), Arc::new(Int64Array::from(vec![5, 9])))
            .expect("a dictionary");
    let path = write_table(
        &dir,
        "t",
        vec![("s", Arc::new(strings)), ("i", Arc::new(integers))],
        3,
    );
    let counted = count_table(&path, &[], Method::Exact).expect("counted");
    let read: Vec<(Option<f64>, Option<(i128, i128)>)> = counted
        .columns
        .iter()
        .map(|c| (c.entry.avg_bytes, c.extent))
        .collect();
    assert_eq!(read, [(Some(8.0 / 3.0), None), (None, Some((5, 9)))]);
}

fn sidecar() -> Sidecar {
    let column = |ndv, method, avg_bytes| ColumnEntry {
        ndv,
        method,
        avg_bytes,
    };
    Sidecar {
        method: Method::Estimated,
        tables: vec![
            (
                "t".to_string(),
                TableEntry {
                    fingerprint: Fingerprint {
                        rows: 3,
                        statistics_sha256: "ab".to_string(),
                    },
                    columns: vec![
                        ("a".to_string(), column(3, Method::Exact, None)),
                        (
                            "s".to_string(),
                            column(70_000, Method::Estimated, Some(18.0)),
                        ),
                    ],
                    sets: vec![SetEntry {
                        columns: vec!["a".to_string(), "s".to_string()],
                        ndv: 2,
                        method: Method::Exact,
                    }],
                },
            ),
            (
                "u".to_string(),
                TableEntry {
                    fingerprint: Fingerprint {
                        rows: 0,
                        statistics_sha256: "cd".to_string(),
                    },
                    columns: vec![("b".to_string(), column(0, Method::Exact, Some(0.0)))],
                    sets: vec![],
                },
            ),
        ],
    }
}

const TEXT: &str = r#"{
  "format": 3,
  "method": "hll",
  "tables": {
    "t": {
      "fingerprint": {"rows": 3, "statistics_sha256": "ab"},
      "columns": {
        "a": {"ndv": 3, "method": "exact"},
        "s": {"ndv": 70000, "method": "hll", "avg_bytes": 18.0}
      },
      "composite": [
        {"columns": ["a", "s"], "ndv": 2, "method": "exact"}
      ]
    },
    "u": {
      "fingerprint": {"rows": 0, "statistics_sha256": "cd"},
      "columns": {
        "b": {"ndv": 0, "method": "exact", "avg_bytes": 0.0}
      }
    }
  }
}
"#;

#[test]
fn format_3_is_one_line_per_column_and_reads_back() {
    assert_eq!(text(&sidecar()), TEXT);
    assert_eq!(parse(TEXT), Ok(sidecar()));
}

#[test]
fn another_format_or_a_malformed_text_is_refused() {
    let format_2 = TEXT.replace("\"format\": 3", "\"format\": 2");
    assert!(parse(&format_2).unwrap_err().contains("format 2"));
    assert!(parse("{").is_err());
    let no_method = TEXT.replace("\"method\": \"hll\",\n", "");
    assert!(parse(&no_method).is_err());
}
