//! The fingerprint's text over a crafted file of every flat physical type, which the prototype's
//! test reads to the same committed text: the two languages agree or one of them goes red.
//!
//! `PEACOCK_WRITE_FINGERPRINT_FIXTURE=1` writes `testdata/fixtures/fingerprint.parquet` with
//! [`write_fixture`] and the text beside it from this reading; nothing else writes either, so a
//! regeneration under `UPDATE_CANONICAL` leaves the two languages' contract alone.

use std::path::Path;
use std::sync::Arc;

use datafusion::parquet::data_type::{
    BoolType, ByteArray, ByteArrayType, DoubleType, FixedLenByteArray, FixedLenByteArrayType,
    FloatType, Int32Type, Int64Type, Int96, Int96Type,
};
use datafusion::parquet::file::properties::{EnabledStatistics, WriterProperties};
use datafusion::parquet::file::writer::SerializedFileWriter;
use datafusion::parquet::schema::parser::parse_message_type;

use crate::stats::fingerprint::text;
use crate::stats::footer::decode;
use crate::test_support::testdata_root;
use crate::tests::parquet::rewrite_footer;

const MESSAGE: &str = "message fixture {
    REQUIRED BOOLEAN flag;
    OPTIONAL INT32 i32;
    OPTIONAL INT32 u32 (INTEGER(32, false));
    OPTIONAL INT64 i64;
    OPTIONAL INT96 t96;
    OPTIONAL FLOAT f;
    OPTIONAL DOUBLE d;
    OPTIONAL BYTE_ARRAY s (STRING);
    OPTIONAL FIXED_LEN_BYTE_ARRAY (9) dec (DECIMAL(20, 2));
}";

/// Two row groups of three rows: `i32` all NULL in the second, `u32` past `i32::MAX`, a zero at
/// each end of the float and double bounds, and the second group's `i64` without a NULL count.
fn write_fixture(path: &Path) {
    let schema = Arc::new(parse_message_type(MESSAGE).expect("the schema"));
    let properties = Arc::new(
        WriterProperties::builder()
            .set_statistics_enabled(EnabledStatistics::Chunk)
            .build(),
    );
    let file = std::fs::File::create(path).expect("the file");
    let mut writer = SerializedFileWriter::new(file, schema, properties).expect("a writer");
    let decimal = |v: i128| FixedLenByteArray::from(v.to_be_bytes()[7..].to_vec());
    let int96 = |days: u32| {
        let mut value = Int96::new();
        value.set_data(0, 1_000, days);
        value
    };
    for group in 0..2 {
        let first = group == 0;
        let mut row_group = writer.next_row_group().expect("a row group");
        let mut at = 0;
        while let Some(mut column) = row_group.next_column().expect("a column") {
            let all = [1i16, 1, 1];
            match at {
                0 => column
                    .typed::<BoolType>()
                    .write_batch(&[true, first, true], None, None),
                1 => match first {
                    true => {
                        column
                            .typed::<Int32Type>()
                            .write_batch(&[-5, 7], Some(&[1, 0, 1]), None)
                    }
                    false => column
                        .typed::<Int32Type>()
                        .write_batch(&[], Some(&[0, 0, 0]), None),
                },
                2 => column.typed::<Int32Type>().write_batch(
                    &[1, 3_000_000_000u32 as i32, 2],
                    Some(&all),
                    None,
                ),
                3 => column.typed::<Int64Type>().write_batch(
                    if first { &[10, 20, 30] } else { &[-1, 0, 1] },
                    Some(&all),
                    None,
                ),
                4 => column.typed::<Int96Type>().write_batch(
                    &[int96(2_440_588), int96(2_460_000)],
                    Some(&[1, 1, 0]),
                    None,
                ),
                5 => column.typed::<FloatType>().write_batch(
                    if first { &[0.0, 1.5] } else { &[-2.5, -0.0] },
                    Some(&[1, 1, 0]),
                    None,
                ),
                6 => column.typed::<DoubleType>().write_batch(
                    if first {
                        &[0.0, 2.25, 3.0]
                    } else {
                        &[-1.0, -0.0, 0.5]
                    },
                    Some(&all),
                    None,
                ),
                7 => column.typed::<ByteArrayType>().write_batch(
                    &[
                        ByteArray::from("b"),
                        ByteArray::from(if first { "a" } else { "é" }),
                    ],
                    Some(&[1, 0, 1]),
                    None,
                ),
                _ => column.typed::<FixedLenByteArrayType>().write_batch(
                    &[decimal(123), decimal(if first { -45 } else { 1 << 70 })],
                    Some(&[1, 1, 0]),
                    None,
                ),
            }
            .expect("the values");
            column.close().expect("the column");
            at += 1;
        }
        row_group.close().expect("the row group");
    }
    writer.close().expect("the footer");
    rewrite_footer(path, |footer| {
        let meta = footer.row_groups[1].columns[3].meta_data.as_mut();
        meta.and_then(|m| m.statistics.as_mut())
            .expect("statistics")
            .null_count = None;
    });
}

fn text_of_file(path: &Path) -> String {
    let footer = decode(path).unwrap_or_else(|e| panic!("{e}"));
    text(&footer.metadata, &footer.nulls)
}

#[test]
fn the_fixture_s_fingerprint_text_is_the_committed_one() {
    let fixtures = testdata_root().join("fixtures");
    let (file, expected) = (
        fixtures.join("fingerprint.parquet"),
        fixtures.join("fingerprint.txt"),
    );
    if std::env::var("PEACOCK_WRITE_FINGERPRINT_FIXTURE").is_ok() {
        write_fixture(&file);
        std::fs::write(&expected, text_of_file(&file)).expect("the text");
    }
    let read = text_of_file(&file);
    let committed = std::fs::read_to_string(&expected).expect("the committed text");
    assert_eq!(read, committed);
}
