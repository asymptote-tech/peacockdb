//! The candidates: each check in its order, the admission and its null-key filter, and the
//! ordered test.

use std::path::Path;
use std::sync::Arc;

use datafusion::arrow::array::{ArrayRef, Decimal128Array, Float64Array, Int32Array};
use datafusion::arrow::datatypes::DataType;
use datafusion::common::JoinType;

use crate::executor::PlanIndex;
use crate::optimizer::filters::candidates::candidates;
use crate::optimizer::filters::survival::is_ordered;
use crate::plan::{Expr, GpuCrossJoin, GpuNestedLoopJoin, GpuNode, UnaryOp};
use crate::stats::FooterCache;
use crate::tests::filter_plans::{
    coalesce, emit, filter, filtered, hash_join, inner, int64, is_not_null, keys, load, merge,
    ordered_file, project,
};
use crate::tests::parquet::{scratch, write_table};

/// Each candidate as its join, its build key and its load.
fn found(root: &dyn GpuNode) -> Vec<(usize, u32, usize)> {
    let index = PlanIndex::build(root).expect("an index");
    let listed = candidates(&index, &FooterCache::new()).expect("the footers read");
    listed
        .into_iter()
        .map(|c| (c.join, c.build_key, c.load))
        .collect()
}

/// A load of `k: Int64` in `groups` row groups of a file that does not exist.
fn absent(groups: u32) -> Box<dyn GpuNode> {
    keys(Path::new("/absent.parquet"), groups)
}

/// `root` has no candidate, and a check before the footer's keeps it out. Its probe load's file
/// does not exist, so reading the footer would be an `Err`.
fn refused_unread(root: &dyn GpuNode) {
    let index = PlanIndex::build(root).expect("an index");
    assert_eq!(candidates(&index, &FooterCache::new()), Ok(Vec::new()));
}

fn dim(dir: &Path) -> Box<dyn GpuNode> {
    keys(&ordered_file(dir, "dim", 1), 1)
}

fn fact(dir: &Path) -> Box<dyn GpuNode> {
    keys(&ordered_file(dir, "fact", 4), 4)
}

/// The join is node 0, its build side nodes 1 and 2, and `probe` node 3.
fn one(
    join_type: JoinType,
    null_equals_null: bool,
    probe: Box<dyn GpuNode>,
    dir: &Path,
) -> Box<dyn GpuNode> {
    let build = filtered(dim(dir));
    hash_join(
        join_type,
        build,
        probe,
        vec![(0, 0)],
        null_equals_null,
        None,
    )
}

#[test]
fn the_footer_of_a_candidate_s_load_is_read() {
    let dir = scratch("filters_footer_read");
    let root = inner(filtered(dim(&dir)), absent(4));
    let index = PlanIndex::build(root.as_ref()).expect("an index");
    let said = candidates(&index, &FooterCache::new()).expect_err("no file to read");
    assert!(said.contains("/absent.parquet"), "{said}");
}

#[test]
fn a_join_that_drops_unmatched_probe_rows_is_a_candidate() {
    let dir = scratch("filters_join_types");
    let prunes = [
        JoinType::Inner,
        JoinType::Left,
        JoinType::LeftSemi,
        JoinType::LeftAnti,
        JoinType::LeftMark,
        JoinType::RightSemi,
    ];
    for join_type in prunes {
        let root = one(join_type, false, fact(&dir), &dir);
        assert_eq!(found(root.as_ref()), [(0, 0, 3)], "{join_type:?}");
    }
    for join_type in [JoinType::Right, JoinType::Full, JoinType::RightAnti] {
        refused_unread(one(join_type, false, absent(4), &dir).as_ref());
    }
}

#[test]
fn a_null_equal_join_is_no_candidate() {
    let dir = scratch("filters_null_equal");
    refused_unread(one(JoinType::Inner, true, absent(4), &dir).as_ref());
}

#[test]
fn a_nested_loop_or_cross_join_is_no_candidate() {
    let dir = scratch("filters_keyless");
    let schema = crate::tests::filter_plans::schema_of(absent(4).as_ref());
    let crossed = GpuCrossJoin::new(
        filtered(dim(&dir)),
        absent(4),
        Some(vec![1]),
        schema.clone(),
    );
    refused_unread(&crossed);
    let looped = GpuNestedLoopJoin::new(
        filtered(dim(&dir)),
        absent(4),
        JoinType::Inner,
        Expr::Literal(datafusion::scalar::ScalarValue::Boolean(Some(true))),
        Vec::new(),
        Some(vec![1]),
        schema,
    );
    refused_unread(&looped);
}

#[test]
fn a_bare_build_is_not_admitted_and_a_filter_or_a_join_admits_it() {
    let dir = scratch("filters_admission");
    refused_unread(inner(dim(&dir), absent(4)).as_ref());
    assert_eq!(
        found(inner(filtered(dim(&dir)), fact(&dir)).as_ref()),
        [(0, 0, 3)]
    );
    // The lower join's build is bare, so only the upper join prunes: node 0's probe is node 4.
    let joined = inner(dim(&dir), dim(&dir));
    assert_eq!(found(inner(joined, fact(&dir)).as_ref()), [(0, 0, 4)]);
}

/// The planner's `IS NOT NULL` below the build's shuffle filters nothing the join emits.
#[test]
fn the_null_key_filter_does_not_admit_a_build() {
    let dir = scratch("filters_null_key_filter");
    let shuffled = || emit(filter(dim(&dir), is_not_null(0)), vec![0]);
    refused_unread(inner(shuffled(), absent(4)).as_ref());
    let both = Expr::binary(
        is_not_null(0),
        crate::plan::BinaryOp::And,
        is_not_null(0),
        DataType::Boolean,
    );
    let conjunction = emit(filter(dim(&dir), both), vec![0]);
    refused_unread(inner(conjunction, absent(4)).as_ref());
    let picked = project(shuffled(), vec![Expr::column(0, "k")], &[DataType::Int64]);
    refused_unread(inner(picked, absent(4)).as_ref());
    // The corpus's shape: the shuffle is merged and its batches coalesced above the filter.
    let gathered = coalesce(merge(shuffled()));
    refused_unread(inner(gathered, absent(4)).as_ref());
}

/// A filter that is not the null-key filter admits the build. It may test another predicate or a
/// column the shuffle does not hash. Or its key keeps its NULLs, as a `Left` join's build does.
#[test]
fn an_is_not_null_that_is_not_the_null_key_filter_admits_a_build() {
    let dir = scratch("filters_user_is_not_null");
    let is_null = Expr::unary(UnaryOp::IsNull, Expr::column(0, "k"));
    let other = emit(filter(dim(&dir), is_null), vec![0]);
    assert_eq!(found(inner(other, fact(&dir)).as_ref()).len(), 1);
    let two = load(
        &ordered_file(&dir, "dim", 1),
        &[("k", DataType::Int64), ("v", DataType::Int64)],
        &[&[0]],
    );
    let unhashed = emit(filter(two, is_not_null(0)), vec![1]);
    assert_eq!(found(inner(unhashed, fact(&dir)).as_ref()).len(), 1);
    let user = emit(filter(dim(&dir), is_not_null(0)), vec![0]);
    let left = hash_join(JoinType::Left, user, fact(&dir), vec![(0, 0)], false, None);
    assert_eq!(found(left.as_ref()).len(), 1);
}

#[test]
fn probe_and_build_keys_of_different_types_are_no_candidate() {
    let dir = scratch("filters_key_types");
    let narrow = write_table(
        &dir,
        "narrow",
        vec![("k", Arc::new(Int32Array::from(vec![1, 2])) as ArrayRef)],
        2,
    );
    let build = filtered(load(&narrow, &[("k", DataType::Int32)], &[&[0]]));
    refused_unread(inner(build, absent(4)).as_ref());
}

/// A float key has no key summary, so its join gives no candidate before any footer is read.
#[test]
fn a_key_type_with_no_summary_is_no_candidate() {
    let dir = scratch("filters_float_keys");
    let floats = write_table(
        &dir,
        "dim",
        vec![("k", Arc::new(Float64Array::from(vec![1.0])) as ArrayRef)],
        2,
    );
    let build = filtered(load(&floats, &[("k", DataType::Float64)], &[&[0]]));
    let probe = load(
        Path::new("/absent.parquet"),
        &[("k", DataType::Float64)],
        &[&[0, 1, 2, 3]],
    );
    refused_unread(inner(build, probe).as_ref());
}

fn decimals(precision: u8, scale: i8, values: &[i128]) -> ArrayRef {
    Arc::new(
        Decimal128Array::from_iter_values(values.iter().copied())
            .with_precision_and_scale(precision, scale)
            .expect("a decimal type"),
    )
}

/// Two decimals of one scale are one type here, whatever their precision.
#[test]
fn decimals_of_one_scale_are_one_key_type() {
    let dir = scratch("filters_decimal_keys");
    let ordered = [0, 9, 10, 19, 20, 29];
    let probe_file = write_table(&dir, "fact", vec![("d", decimals(15, 2, &ordered))], 2);
    let probe = |file: &Path| load(file, &[("d", DataType::Decimal128(15, 2))], &[&[0, 1, 2]]);
    let build = |precision: u8, scale: i8| {
        let declared = DataType::Decimal128(precision, scale);
        let values = decimals(precision, scale, &[5]);
        let file = write_table(&dir, "dim", vec![("d", values)], 2);
        filtered(load(&file, &[("d", declared)], &[&[0]]))
    };
    for precision in [7, 25] {
        let root = inner(build(precision, 2), probe(&probe_file));
        assert_eq!(found(root.as_ref()).len(), 1, "{precision}");
    }
    refused_unread(inner(build(15, 3), probe(Path::new("/absent.parquet"))).as_ref());
}

#[test]
fn a_load_of_one_row_group_is_no_candidate() {
    let dir = scratch("filters_one_group");
    refused_unread(inner(filtered(dim(&dir)), absent(1)).as_ref());
}

#[test]
fn a_probe_key_the_lift_stops_at_is_no_candidate() {
    let dir = scratch("filters_lift_stop");
    let one = Expr::Literal(datafusion::scalar::ScalarValue::Int64(Some(1)));
    let computed = project(absent(4), vec![one], &[DataType::Int64]);
    refused_unread(inner(filtered(dim(&dir)), computed).as_ref());
}

#[test]
fn an_unordered_column_is_no_candidate() {
    let dir = scratch("filters_unordered");
    let spread = write_table(&dir, "fact", vec![("k", int64(&[0, 90, 1, 91, 2, 92]))], 2);
    let probe = keys(&spread, 3);
    assert_eq!(found(inner(filtered(dim(&dir)), probe).as_ref()), []);
}

#[test]
fn the_ordered_test_is_two_sums_of_spans_under_three_extents() {
    // Two groups over the extent 0..20: their spans sum to 29, 30 and 31.
    assert!(is_ordered(&[(0, 10), (1, 20)]));
    assert!(!is_ordered(&[(0, 10), (0, 20)]));
    assert!(!is_ordered(&[(0, 11), (0, 20)]));
    assert!(is_ordered(&[(0, 9), (10, 19), (20, 29)]));
}

#[test]
fn there_is_no_ordered_test_without_an_extent() {
    assert!(!is_ordered(&[]));
    assert!(!is_ordered(&[(5, 5), (5, 5)]));
}

/// A `Decimal128(38, s)` column's extent overflows an `i128` once doubled or tripled.
#[test]
fn an_overflow_is_no_ordered_test() {
    let wide = 10i128.pow(38) - 1;
    assert!(!is_ordered(&[(-wide, 0), (0, wide)]));
    assert!(!is_ordered(&[(-wide, wide), (-wide, wide)]));
}
