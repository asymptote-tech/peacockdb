"""`aggregates.py`: partial and final aggregates, merged over batches, grouping sets and the
states of `stddev`."""

import decimal
import math

import support
from aggregates import aggregate_operator
from harness import main
from support import frame, rows, schema

D = decimal.Decimal
INPUT = schema("g:Utf8, x:Decimal128(15,2), n:Int64")
ROWS = [("a", "1.50", 1), ("a", "2.25", None), ("b", None, 3), ("b", None, None), ("c", "4.00", 5)]


def run(text, inputs=INPUT, data=ROWS, cuts=(2,)):
    """The aggregate of `text` over `data`, given in batches cut at `cuts`."""
    op = aggregate_operator(support.plan(text), [inputs])
    bounds = [0, *cuts, len(data)]
    for start, end in zip(bounds, bounds[1:]):
        op.keep(frame(inputs, data[start:end]))
    return op, rows(op.drain(), op.schema)


def test_a_partial_aggregate_merges_its_batches():
    op, got = run("GpuAggregate: group_by=[g@0], aggs=[sum(x@1) as s, count(n@2) as c, "
                  "count(1) as r, min(n@2) as lo], lanes=1, batches=multiple")
    assert [t.text for _, t in op.schema] == ["Utf8", "Decimal128(25,2)", "Int64", "Int64", "Int64"]
    assert got == [("a", D("3.75"), 1, 2, 1), ("b", None, 1, 2, 3), ("c", D("4.00"), 1, 1, 5)]


def test_a_partial_aggregate_gives_the_groups_of_each_device_batch_alone():
    op = aggregate_operator(support.plan(
        "GpuAggregate: group_by=[g@0], aggs=[count(1) as r], lanes=1, batches=multiple"), [INPUT])
    for batch, part in (("one", ROWS[:2]), ("one", ROWS[2:3]), ("two", ROWS[:1]), ("two", ROWS[4:])):
        op.keep(frame(INPUT, part), batch)
    # The first batch has the groups a and b, the second a and c.
    seen = []
    assert op.per_batch(lambda batch, f: seen.append((batch, sorted(rows(f, op.schema)))))
    assert seen == [("one", [("a", 2), ("b", 1)]), ("two", [("a", 1), ("c", 1)])]
    # Each batch keeps its merged state alone, in place of its parts.
    assert [(batch, part.height) for batch, part in op.parts] == [("one", 2), ("two", 2)]
    assert rows(op.drain(), op.schema) == [("a", 3), ("b", 1), ("c", 1)]


def test_the_state_of_each_kept_part_is_counted_before_the_merge():
    """The groups a and b, then a, b and c: 5 state rows, where the merge has 3."""
    op = aggregate_operator(support.plan(
        "GpuAggregate: group_by=[g@0], aggs=[count(1) as r], lanes=1, batches=multiple"), [INPUT])
    op.keep(frame(INPUT, ROWS[:3]))
    op.keep(frame(INPUT, ROWS[1:]))
    assert op.states.rows == 5
    # Utf8: a bitmap byte, 6 offsets of 4 bytes and 5 bytes of text. Int64: a bitmap byte and 5 x 8.
    assert op.states.bytes == (1 + 6 * 4 + 5) + (1 + 5 * 8)
    assert op.per_batch(lambda batch, f: None) is False and op.states.rows == 5


def test_one_batch_needs_no_result_of_its_own():
    op = aggregate_operator(support.plan(
        "GpuAggregate: group_by=[g@0], aggs=[count(1) as r], lanes=1, batches=multiple"), [INPUT])
    op.keep(frame(INPUT, ROWS[:2]), "one")
    op.keep(frame(INPUT, ROWS[2:]), "one")
    assert not op.per_batch(lambda batch, f: None)
    assert len(op.parts) == 2


def test_a_final_aggregate_keeps_the_state_type_and_finishes():
    state = schema("g:Utf8, s:Decimal128(25,2), c:Int64")
    data = [("a", "1.00", 2), ("a", "2.00", 1), ("b", None, 0)]
    op, got = run("GpuAggregateBatches: group_by=[g@0], aggs=[sum(s@1) as s, sum(c@2) as c], "
                  "final=[CAST(s@1 / CAST(c@2 AS Decimal128(20,0)) AS Decimal128(21,6)) as avg], "
                  "lanes=1, batches=single", state, data, cuts=(1,))
    assert [t.text for _, t in op.schema] == ["Utf8", "Decimal128(21,6)"]
    assert got == [("a", D("1.000000")), ("b", None)]


def test_a_global_aggregate_over_no_rows_has_one_row():
    op = aggregate_operator(support.plan(
        "GpuAggregate: group_by=[], aggs=[sum(x@1) as s, count(1) as c], lanes=1, batches=multiple"),
        [INPUT])
    assert rows(op.drain(), op.schema) == [(None, 0)]


def test_grouping_sets_put_nulls_and_the_grouping_id():
    op, got = run("GpuAggregate: group_by=[g@0, n@2], grouping_sets=[[], [g@0], [g@0, n@2]], "
                  "aggs=[count(1) as c], lanes=1, batches=single")
    assert [name for name, _ in op.schema] == ["g", "n", "__grouping_id", "c"]
    assert (None, None, 3, 5) in got and ("b", None, 1, 2) in got and ("b", None, 0, 1) in got
    assert len(got) == 1 + 3 + 5


def test_the_states_of_stddev_merge_over_batches():
    data = [("a", None, v) for v in (2, 4, 4, 4, 5, 5, 7, 9)]
    _, partial = run("GpuAggregate: group_by=[g@0], aggs=[count(n@2) as k, mean(n@2) as m, "
                     "m2(n@2) as q], lanes=1, batches=multiple", data=data, cuts=(3,))
    assert partial == [("a", 8, 5.0, 32.0)]
    state = schema("g:Utf8, k:Int64, m:Float64, q:Float64")
    halves = [("a", 3, 10 / 3, 8 / 3), ("a", 5, 6.0, 16.0)]
    _, merged = run("GpuAggregateBatches: group_by=[g@0], aggs=[merge_m2(k@1, m@2, q@3) as [k, m, q]], "
                    "final=[sqrt(q@3 / (CAST(k@1 AS Float64) - 1)) as sd], lanes=1, batches=single",
                    state, halves, cuts=(1,))
    assert merged[0][0] == "a" and math.isclose(merged[0][1], math.sqrt(32 / 7))


def test_the_mean_of_a_decimal_is_that_of_the_floats_nearest_its_values():
    # 35 * 0.01 is 0.35000000000000003, and so is the mean of two such.
    _, got = run("GpuAggregate: group_by=[], aggs=[mean(x@1) as m], lanes=1, batches=multiple",
                 data=[("a", "0.35", None), ("b", "0.35", None)], cuts=())
    assert got == [(0.35,)]


def test_the_mean_of_a_decimal_in_each_group_is_that_of_the_floats_nearest_its_values():
    data = [(g, "0.35", None) for g in "aabb"]
    _, got = run("GpuAggregate: group_by=[g@0], aggs=[mean(x@1) as m, m2(x@1) as q], lanes=1, "
                 "batches=multiple", data=data, cuts=())
    assert sorted(got) == [("a", 0.35, 0.0), ("b", 0.35, 0.0)]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
