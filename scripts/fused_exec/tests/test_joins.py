"""`joins.py`: each join type, both null rules, a residual filter, and the rows a join gives at its
end."""

import support
from harness import main, raises
from joins import join_operator
from support import frame, rows, schema

BUILD = schema("k:Int64, b:Utf8")
PROBE = schema("k:Int64, p:Utf8")
BUILD_ROWS = [(1, "b1"), (2, "b2"), (None, "bn"), (4, "b4")]
PROBE_ROWS = [(1, "p1"), (1, "p1x"), (None, "pn"), (3, "p3")]


def join(join_type, extra="", projection=None):
    proj = f", projection=[{projection}]" if projection else ""
    tree = support.plan(f"""
GpuHashJoin: join_type={join_type}, on=[(k@0, k@0)]{extra}{proj}, lanes=1, batches=multiple
  GpuLoadParquet: table=b, projections=[k@0, b@1], partition_groups=[[[0]]], lanes=1, batches=multiple
  GpuLoadParquet: table=p, projections=[k@0, p@1], partition_groups=[[[0]]], lanes=1, batches=multiple
""")
    op = join_operator(tree, [BUILD, PROBE])
    op.set_build(frame(BUILD, BUILD_ROWS))
    return op


def run(op, batches=((0, 2), (2, 4))):
    """The rows of each probe batch, then those of the end."""
    out = []
    for start, end in batches:
        got = op.probe(frame(PROBE, PROBE_ROWS[start:end]))
        out += rows(got, op.schema, sort=False)
    out += rows(op.finish(), op.schema, sort=False)
    return sorted(out, key=repr)


def test_inner_matches_equal_keys_and_no_null_key():
    assert run(join("Inner")) == [(1, "b1", 1, "p1"), (1, "b1", 1, "p1x")]


def test_left_keeps_each_build_row_once_at_the_end():
    assert run(join("Left")) == [(1, "b1", 1, "p1"), (1, "b1", 1, "p1x"), (2, "b2", None, None),
                                 (4, "b4", None, None), (None, "bn", None, None)]


def test_right_and_full_keep_the_probe_rows():
    assert run(join("Right")) == [(1, "b1", 1, "p1"), (1, "b1", 1, "p1x"),
                                  (None, None, 3, "p3"), (None, None, None, "pn")]
    full = [(1, "b1", 1, "p1"), (1, "b1", 1, "p1x"), (2, "b2", None, None), (4, "b4", None, None),
            (None, "bn", None, None), (None, None, 3, "p3"), (None, None, None, "pn")]
    assert run(join("Full")) == sorted(full, key=repr)


def test_semi_anti_and_mark_on_either_side():
    assert run(join("LeftSemi")) == [(1, "b1")]
    assert run(join("LeftAnti")) == [(2, "b2"), (4, "b4"), (None, "bn")]
    assert run(join("LeftMark")) == [(1, "b1", True), (2, "b2", False), (4, "b4", False),
                                     (None, "bn", False)]
    assert run(join("RightSemi")) == [(1, "p1"), (1, "p1x")]
    assert run(join("RightAnti")) == [(3, "p3"), (None, "pn")]


def test_each_join_type_that_the_plans_run_with_null_equals_null_takes_both_rules():
    # The null key of the build side matches the null key of the probe side only under the rule.
    for rule, null_matches in (("", False), (", null_equals_null=true", True)):
        assert run(join("Inner", rule)) == [(1, "b1", 1, "p1"), (1, "b1", 1, "p1x")] + \
            [(None, "bn", None, "pn")] * null_matches
        assert run(join("LeftSemi", rule)) == [(1, "b1")] + [(None, "bn")] * null_matches
        assert run(join("RightSemi", rule)) == [(1, "p1"), (1, "p1x")] + [(None, "pn")] * null_matches
        assert run(join("RightAnti", rule)) == [(3, "p3")] + [(None, "pn")] * (not null_matches)


def test_a_residual_filter_decides_the_match():
    assert run(join("Inner", ", filter=p@probe:1 != p1x")) == [(1, "b1", 1, "p1")]
    assert run(join("LeftAnti", ", filter=p@probe:1 = nothing")) == \
        [(1, "b1"), (2, "b2"), (4, "b4"), (None, "bn")]
    assert run(join("Left", ", filter=b@build:1 = b2")) == \
        [(1, "b1", None, None), (2, "b2", None, None), (4, "b4", None, None), (None, "bn", None, None)]
    assert run(join("RightSemi", ", filter=p@probe:1 = p1x")) == [(1, "p1x")]


def test_a_projection_picks_from_the_join_output():
    op = join("Inner", projection="p@3, b@1")
    assert [name for name, _ in op.schema] == ["p", "b"]
    assert run(op) == [("p1", "b1"), ("p1x", "b1")]


def test_a_projection_that_names_another_column_is_refused():
    with raises(ValueError, r"projection `p@2` is `k`"):
        join("Inner", projection="p@2")


def test_a_cross_join_and_a_nested_loop_join():
    tree = support.plan("""
GpuCrossJoin: lanes=1, batches=multiple
  GpuLoadParquet: table=b, projections=[k@0, b@1], partition_groups=[[[0]]], lanes=1, batches=multiple
  GpuLoadParquet: table=p, projections=[k@0, p@1], partition_groups=[[[0]]], lanes=1, batches=multiple
""")
    op = join_operator(tree, [BUILD, PROBE])
    op.set_build(frame(BUILD, BUILD_ROWS))
    assert len(run(op)) == 16
    tree = support.plan("""
GpuNestedLoopJoin: join_type=Left, filter=k@build:0 < k@probe:0, lanes=1, batches=multiple
  GpuLoadParquet: table=b, projections=[k@0, b@1], partition_groups=[[[0]]], lanes=1, batches=multiple
  GpuLoadParquet: table=p, projections=[k@0, p@1], partition_groups=[[[0]]], lanes=1, batches=multiple
""")
    op = join_operator(tree, [BUILD, PROBE])
    op.set_build(frame(BUILD, BUILD_ROWS))
    assert run(op) == [(1, "b1", 3, "p3"), (2, "b2", 3, "p3"), (4, "b4", None, None),
                       (None, "bn", None, None)]


def test_a_probe_batch_under_a_mask_loses_the_rows_that_the_mask_hides():
    op = join("Inner")
    batch = frame(PROBE, PROBE_ROWS).with_columns(__mask=support.pl.Series([True, False, True, True]))
    assert rows(op.probe(batch), op.schema) == [(1, "b1", 1, "p1")]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
