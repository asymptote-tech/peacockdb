use std::collections::BTreeSet;
use std::sync::Arc;

use datafusion::arrow::array::{
    Array, ArrayData, ArrayRef, AsArray, BooleanArray, Date32Array, Date64Array, Decimal128Array,
    Float64Array, Int8Array, Int16Array, Int32Array, Int64Array, StringArray,
    TimestampMicrosecondArray, TimestampMillisecondArray, TimestampNanosecondArray,
    TimestampSecondArray, UInt8Array, UInt16Array, UInt32Array, UInt64Array,
};
use datafusion::arrow::buffer::{Buffer, NullBuffer};
use datafusion::arrow::datatypes::{
    DataType, Date32Type, Date64Type, Decimal128Type, Int8Type, Int16Type, Int32Type, Int64Type,
    TimeUnit, TimestampMicrosecondType, TimestampMillisecondType, TimestampNanosecondType,
    TimestampSecondType, UInt8Type, UInt16Type, UInt32Type, UInt64Type,
};

use crate::executor::{
    KEY_VALUES_LIMIT, KeySummary, key_type_has_summary, key_value, merge_key_summaries, reduce_key,
};

fn zoned(unit: TimeUnit) -> DataType {
    DataType::Timestamp(unit, Some(Arc::from("+02:00")))
}

/// Every type a key is read as, one of each timestamp unit with and without a zone.
fn read_types() -> Vec<DataType> {
    vec![
        DataType::Int8,
        DataType::Int16,
        DataType::Int32,
        DataType::Int64,
        DataType::UInt8,
        DataType::UInt16,
        DataType::UInt32,
        DataType::UInt64,
        DataType::Date32,
        DataType::Date64,
        DataType::Timestamp(TimeUnit::Second, None),
        DataType::Timestamp(TimeUnit::Millisecond, None),
        DataType::Timestamp(TimeUnit::Microsecond, None),
        DataType::Timestamp(TimeUnit::Nanosecond, None),
        zoned(TimeUnit::Second),
        zoned(TimeUnit::Nanosecond),
        DataType::Decimal128(15, 2),
        DataType::Decimal128(38, 4),
    ]
}

#[test]
fn the_gate_reads_integers_dates_timestamps_and_decimals_and_nothing_else() {
    for data_type in read_types() {
        assert!(key_type_has_summary(&data_type), "{data_type} is read");
    }
    for data_type in [
        DataType::Float32,
        DataType::Float64,
        DataType::Utf8,
        DataType::LargeUtf8,
        DataType::Boolean,
        DataType::Null,
        DataType::Decimal256(40, 2),
        DataType::Time32(TimeUnit::Second),
        DataType::Binary,
    ] {
        assert!(!key_type_has_summary(&data_type), "{data_type} is not read");
    }
}

/// `values` as an array of `data_type`, a NULL for each `None`.
fn array_of(data_type: &DataType, values: &[Option<i128>]) -> ArrayRef {
    let it = values.iter().copied();
    match data_type {
        DataType::Int8 => Arc::new(Int8Array::from_iter(it.map(|v| v.map(|v| v as i8)))),
        DataType::Int16 => Arc::new(Int16Array::from_iter(it.map(|v| v.map(|v| v as i16)))),
        DataType::Int32 => Arc::new(Int32Array::from_iter(it.map(|v| v.map(|v| v as i32)))),
        DataType::Int64 => Arc::new(Int64Array::from_iter(it.map(|v| v.map(|v| v as i64)))),
        DataType::UInt8 => Arc::new(UInt8Array::from_iter(it.map(|v| v.map(|v| v as u8)))),
        DataType::UInt16 => Arc::new(UInt16Array::from_iter(it.map(|v| v.map(|v| v as u16)))),
        DataType::UInt32 => Arc::new(UInt32Array::from_iter(it.map(|v| v.map(|v| v as u32)))),
        DataType::UInt64 => Arc::new(UInt64Array::from_iter(it.map(|v| v.map(|v| v as u64)))),
        DataType::Date32 => Arc::new(Date32Array::from_iter(it.map(|v| v.map(|v| v as i32)))),
        DataType::Date64 => Arc::new(Date64Array::from_iter(it.map(|v| v.map(|v| v as i64)))),
        DataType::Timestamp(unit, zone) => {
            let it = it.map(|v| v.map(|v| v as i64));
            match unit {
                TimeUnit::Second => {
                    Arc::new(TimestampSecondArray::from_iter(it).with_timezone_opt(zone.clone()))
                }
                TimeUnit::Millisecond => Arc::new(
                    TimestampMillisecondArray::from_iter(it).with_timezone_opt(zone.clone()),
                ),
                TimeUnit::Microsecond => Arc::new(
                    TimestampMicrosecondArray::from_iter(it).with_timezone_opt(zone.clone()),
                ),
                TimeUnit::Nanosecond => Arc::new(
                    TimestampNanosecondArray::from_iter(it).with_timezone_opt(zone.clone()),
                ),
            }
        }
        DataType::Decimal128(precision, scale) => Arc::new(
            Decimal128Array::from_iter(it)
                .with_precision_and_scale(*precision, *scale)
                .expect("a valid decimal type"),
        ),
        other => panic!("no array of {other} here"),
    }
}

/// The value at `row` read by hand, type by type: the reference the conversion is held to.
fn by_hand(array: &dyn Array, row: usize) -> i128 {
    match array.data_type() {
        DataType::Int8 => array.as_primitive::<Int8Type>().value(row) as i128,
        DataType::Int16 => array.as_primitive::<Int16Type>().value(row) as i128,
        DataType::Int32 => array.as_primitive::<Int32Type>().value(row) as i128,
        DataType::Int64 => array.as_primitive::<Int64Type>().value(row) as i128,
        DataType::UInt8 => array.as_primitive::<UInt8Type>().value(row) as i128,
        DataType::UInt16 => array.as_primitive::<UInt16Type>().value(row) as i128,
        DataType::UInt32 => array.as_primitive::<UInt32Type>().value(row) as i128,
        DataType::UInt64 => array.as_primitive::<UInt64Type>().value(row) as i128,
        DataType::Date32 => array.as_primitive::<Date32Type>().value(row) as i128,
        DataType::Date64 => array.as_primitive::<Date64Type>().value(row) as i128,
        DataType::Timestamp(TimeUnit::Second, _) => {
            array.as_primitive::<TimestampSecondType>().value(row) as i128
        }
        DataType::Timestamp(TimeUnit::Millisecond, _) => {
            array.as_primitive::<TimestampMillisecondType>().value(row) as i128
        }
        DataType::Timestamp(TimeUnit::Microsecond, _) => {
            array.as_primitive::<TimestampMicrosecondType>().value(row) as i128
        }
        DataType::Timestamp(TimeUnit::Nanosecond, _) => {
            array.as_primitive::<TimestampNanosecondType>().value(row) as i128
        }
        DataType::Decimal128(_, _) => array.as_primitive::<Decimal128Type>().value(row),
        other => panic!("no reading of {other} here"),
    }
}

/// The reduction written plainly: every non-NULL value read by hand, then the set.
fn plain(arrays: &[ArrayRef], declared: &DataType) -> KeySummary {
    let mut seen = BTreeSet::new();
    let mut null = false;
    for array in arrays {
        for row in 0..array.len() {
            match array.is_valid(row) {
                true => {
                    seen.insert(by_hand(array.as_ref(), row));
                }
                false => null = true,
            }
        }
    }
    KeySummary {
        data_type: declared.clone(),
        min: seen.first().copied(),
        max: seen.last().copied(),
        values: (seen.len() <= KEY_VALUES_LIMIT).then(|| seen.into_iter().collect()),
        null,
    }
}

fn reduced(array: &ArrayRef) -> KeySummary {
    reduce_key(array.as_ref(), array.data_type())
        .expect("a read type reduces")
        .expect("a read type has a summary")
}

#[test]
fn each_type_converts_to_its_own_integer() {
    let cases: Vec<(DataType, i128)> = vec![
        (DataType::Int8, -128),
        (DataType::Int16, -32_768),
        (DataType::Int32, i32::MIN as i128),
        (DataType::Int64, i64::MIN as i128),
        (DataType::UInt8, 255),
        (DataType::UInt16, 65_535),
        (DataType::UInt32, u32::MAX as i128),
        (DataType::UInt64, u64::MAX as i128),
        (DataType::Date32, -719_162),
        (DataType::Date64, 1_700_000_000_000),
        (DataType::Timestamp(TimeUnit::Nanosecond, None), -1),
        (zoned(TimeUnit::Microsecond), 1_700_000_000_000_000),
        (DataType::Decimal128(15, 2), -999_999_999_999_999),
        (DataType::Decimal128(38, 4), -(10i128.pow(37) + 7)),
    ];
    for (data_type, value) in cases {
        let array = array_of(&data_type, &[None, Some(value)]);
        assert_eq!(
            key_value(array.as_ref(), 0, &data_type),
            Ok(None),
            "{data_type}: a NULL"
        );
        assert_eq!(
            key_value(array.as_ref(), 1, &data_type),
            Ok(Some(value)),
            "{data_type}"
        );
    }
}

#[test]
fn an_array_that_does_not_read_as_its_declared_type_is_an_error() {
    let ints = array_of(&DataType::Int32, &[Some(1)]);
    for declared in [
        DataType::Int64,
        DataType::Date32,
        DataType::Timestamp(TimeUnit::Second, None),
    ] {
        let error = reduce_key(ints.as_ref(), &declared).expect_err("another physical type");
        assert!(error.contains("Int32"), "{error}");
        assert!(key_value(ints.as_ref(), 0, &declared).is_err());
    }
    let millis = array_of(
        &DataType::Timestamp(TimeUnit::Millisecond, None),
        &[Some(1)],
    );
    assert!(
        reduce_key(
            millis.as_ref(),
            &DataType::Timestamp(TimeUnit::Second, None)
        )
        .is_err(),
        "another unit is another value"
    );
    let scaled = array_of(&DataType::Decimal128(15, 2), &[Some(1)]);
    assert!(
        reduce_key(scaled.as_ref(), &DataType::Decimal128(15, 3)).is_err(),
        "another scale is another value"
    );
    // The same values under another label are refused too: a batch holds its declared type.
    for (held, declared) in [
        (
            DataType::Timestamp(TimeUnit::Millisecond, None),
            DataType::Date64,
        ),
        (
            DataType::Timestamp(TimeUnit::Microsecond, None),
            zoned(TimeUnit::Microsecond),
        ),
        (DataType::Decimal128(38, 2), DataType::Decimal128(15, 2)),
    ] {
        let array = array_of(&held, &[Some(1)]);
        assert!(
            reduce_key(array.as_ref(), &declared).is_err(),
            "{held} read as {declared}"
        );
        assert!(key_value(array.as_ref(), 0, &declared).is_err());
    }
}

#[test]
fn a_type_with_no_summary_reduces_to_none() {
    let floats: ArrayRef = Arc::new(Float64Array::from(vec![Some(1.0), None]));
    let strings: ArrayRef = Arc::new(StringArray::from(vec![Some("a"), None]));
    let bools: ArrayRef = Arc::new(BooleanArray::from(vec![Some(true), None]));
    for array in [floats, strings, bools] {
        assert_eq!(
            reduce_key(array.as_ref(), array.data_type()),
            Ok(None),
            "{}",
            array.data_type()
        );
    }
}

fn counted(n: i128) -> Vec<Option<i128>> {
    (0..n).map(|v| Some(v * 3 - 70)).collect()
}

#[test]
fn fifty_distinct_values_are_listed() {
    let array = array_of(&DataType::Int64, &counted(50));
    let summary = reduced(&array);
    assert_eq!(summary.values.as_ref().map(Vec::len), Some(50));
    assert_eq!((summary.min, summary.max), (Some(-70), Some(77)));
    assert!(!summary.null);
}

#[test]
fn fifty_one_distinct_values_keep_the_range_alone() {
    let array = array_of(&DataType::Int64, &counted(51));
    let summary = reduced(&array);
    assert_eq!(summary.values, None);
    assert_eq!((summary.min, summary.max), (Some(-70), Some(80)));
}

#[test]
fn fifty_values_and_a_null_list_the_fifty() {
    let mut values = counted(50);
    values.insert(17, None);
    let summary = reduced(&array_of(&DataType::Int64, &values));
    assert_eq!(summary.values.as_ref().map(Vec::len), Some(50));
    assert!(summary.null);
}

#[test]
fn repeats_count_once() {
    let values: Vec<Option<i128>> = (0..500).map(|row| Some(row % 7)).collect();
    let summary = reduced(&array_of(&DataType::Int32, &values));
    assert_eq!(summary.values, Some((0..7).collect()));
}

#[test]
fn an_all_null_key_lists_nothing_and_saw_a_null() {
    let summary = reduced(&array_of(&DataType::Int32, &[None, None, None]));
    assert_eq!(
        summary,
        KeySummary {
            data_type: DataType::Int32,
            min: None,
            max: None,
            values: Some(vec![]),
            null: true,
        }
    );
}

#[test]
fn one_row_is_its_own_range_and_list() {
    let summary = reduced(&array_of(&DataType::UInt64, &[Some(u64::MAX as i128)]));
    assert_eq!(summary.min, Some(u64::MAX as i128));
    assert_eq!(summary.max, Some(u64::MAX as i128));
    assert_eq!(summary.values, Some(vec![u64::MAX as i128]));
}

#[test]
fn an_empty_array_is_the_empty_summary() {
    let summary = reduced(&array_of(&DataType::Date32, &[]));
    assert_eq!(summary, KeySummary::empty(DataType::Date32));
    assert_eq!(summary.values, Some(vec![]));
    assert!(!summary.null);
}

/// A NULL slot whose value buffer holds a number nothing valid holds: a reduction that read
/// under the NULL would answer it.
#[test]
fn the_value_under_a_null_slot_is_never_read() {
    let values = Buffer::from_slice_ref([5i64, i64::MAX, -3, i64::MIN]);
    let nulls = NullBuffer::from(vec![true, false, true, false]);
    let data = ArrayData::builder(DataType::Int64)
        .len(4)
        .add_buffer(values)
        .nulls(Some(nulls))
        .build()
        .expect("a valid array");
    let array: ArrayRef = Arc::new(Int64Array::from(data));
    let summary = reduced(&array);
    assert_eq!((summary.min, summary.max), (Some(-3), Some(5)));
    assert_eq!(summary.values, Some(vec![-3, 5]));
    assert!(summary.null);
}

fn summary(min: i128, max: i128, values: Option<Vec<i128>>, null: bool) -> KeySummary {
    KeySummary {
        data_type: DataType::Int64,
        min: Some(min),
        max: Some(max),
        values,
        null,
    }
}

#[test]
fn the_merge_takes_the_widest_range_the_union_and_any_null() {
    let merged = merge_key_summaries(
        &DataType::Int64,
        &[
            summary(3, 9, Some(vec![3, 9]), false),
            summary(-4, 2, Some(vec![-4, 2, 3]), true),
        ],
    );
    assert_eq!(merged, summary(-4, 9, Some(vec![-4, 2, 3, 9]), true));
}

#[test]
fn the_merge_drops_the_list_above_fifty_and_where_any_part_has_none() {
    let low: Vec<i128> = (0..30).collect();
    let high: Vec<i128> = (30..51).collect();
    let merged = merge_key_summaries(
        &DataType::Int64,
        &[
            summary(0, 29, Some(low.clone()), false),
            summary(30, 50, Some(high), false),
        ],
    );
    assert_eq!(merged, summary(0, 50, None, false));
    let merged = merge_key_summaries(
        &DataType::Int64,
        &[
            summary(0, 29, Some(low), false),
            summary(100, 200, None, false),
        ],
    );
    assert_eq!(merged, summary(0, 200, None, false));
}

#[test]
fn the_merge_of_no_part_and_of_empty_parts_lists_nothing() {
    assert_eq!(
        merge_key_summaries(&DataType::Int64, &[]),
        KeySummary::empty(DataType::Int64)
    );
    let empty = KeySummary::empty(DataType::Int64);
    let all_null = KeySummary {
        null: true,
        ..KeySummary::empty(DataType::Int64)
    };
    let merged = merge_key_summaries(&DataType::Int64, &[empty, all_null.clone()]);
    assert_eq!(merged, all_null);
    assert_eq!(merged.values, Some(vec![]));
}

/// splitmix64, so a seed and a draw give one number.
struct Draws(u64);

impl Draws {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// The least value a type holds, and how far above it the draws may go: unsigned keys near
/// their maximum and wide decimals past `i64`, which are the widths the conversion is for.
fn domain(data_type: &DataType) -> (i128, i128) {
    match data_type {
        DataType::Int8 => (i8::MIN as i128, 256),
        DataType::Int16 => (i16::MIN as i128, 65_536),
        DataType::UInt8 => (0, 256),
        DataType::UInt16 => (0, 65_536),
        DataType::UInt32 => (u32::MAX as i128 - 100_000, 100_001),
        DataType::UInt64 => (u64::MAX as i128 - 100_000, 100_001),
        DataType::Decimal128(38, _) => (-5 * 10i128.pow(36), 10i128.pow(37)),
        _ => (-1_000_000, 2_000_000),
    }
}

/// `rows` draws over `data_type`, about one in eight NULL. A `narrow` batch draws from 40
/// values, so its list is kept; the rest from the type's whole domain.
fn drawn(draws: &mut Draws, data_type: &DataType, rows: usize, narrow: bool) -> ArrayRef {
    let (low, span) = domain(data_type);
    let pool: Vec<i128> = (0..40)
        .map(|_| low + (draws.next() as i128 % span).abs())
        .collect();
    let values: Vec<Option<i128>> = (0..rows)
        .map(|_| match draws.below(8) {
            0 => None,
            _ if narrow => Some(pool[draws.below(40) as usize]),
            _ => Some(low + (draws.next() as i128 % span).abs()),
        })
        .collect();
    array_of(data_type, &values)
}

fn permutations(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![vec![]];
    }
    let mut out = Vec::new();
    for rest in permutations(n - 1) {
        for at in 0..=rest.len() {
            let mut order = rest.clone();
            order.insert(at, n - 1);
            out.push(order);
        }
    }
    out
}

/// Random batches of every type cut into up to four lanes, some lanes empty and some with
/// no batch at all: the lanes' reductions merged in every order are the plain reduction of
/// the whole.
#[test]
fn lanes_merged_in_every_order_are_the_reduction_of_the_whole() {
    let mut draws = Draws(0x6b65_7973);
    for data_type in read_types() {
        for round in 0..12 {
            let rows = draws.below(300) as usize;
            let whole = drawn(&mut draws, &data_type, rows, round % 2 == 0);
            let lanes = 1 + draws.below(4) as usize;
            let mut cuts: Vec<usize> = (1..lanes)
                .map(|_| draws.below(rows as u64 + 1) as usize)
                .collect();
            cuts.sort_unstable();
            let mut parts: Vec<Option<ArrayRef>> = Vec::new();
            let mut from = 0;
            for to in cuts.into_iter().chain([rows]) {
                let lane = whole.slice(from, to - from);
                parts.push((draws.below(5) != 0 || lane.is_empty()).then_some(lane));
                from = to;
            }
            let expected = plain(&[whole.clone()], &data_type);
            assert_eq!(reduced(&whole), expected, "{data_type}, round {round}");
            let summaries: Vec<KeySummary> = parts
                .iter()
                .flatten()
                .map(|lane| {
                    reduce_key(lane.as_ref(), &data_type)
                        .expect("a read type reduces")
                        .expect("a read type has a summary")
                })
                .collect();
            let seen: Vec<ArrayRef> = parts.iter().flatten().cloned().collect();
            let expected = plain(&seen, &data_type);
            for order in permutations(summaries.len()) {
                let ordered: Vec<KeySummary> =
                    order.iter().map(|at| summaries[*at].clone()).collect();
                assert_eq!(
                    merge_key_summaries(&data_type, &ordered),
                    expected,
                    "{data_type}, round {round}, lanes in order {order:?}"
                );
            }
        }
    }
}
