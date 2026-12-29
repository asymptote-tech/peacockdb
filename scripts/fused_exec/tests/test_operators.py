"""`operators.py`: the nodes that are not joins or aggregates, and the type of each node's output."""

import decimal

import pyarrow as pa

import support
from harness import main, raises
from operators import build_operator
from support import frame, rows, schema

INPUT = schema("k:Int64, s:Utf8, x:Decimal128(15,2)")
ROWS = [(3, "c", "3.00"), (1, "a", "1.00"), (None, "n", None), (2, "b", "2.50")]


def op(text, inputs=(INPUT,), tables=None):
    return build_operator(support.plan(text), list(inputs), tables)


def test_a_scan_selects_its_columns_by_name_and_types_them():
    tables = {"t": dict(schema("x:Decimal128(15,2), k:Int64, s:Utf8, z:Int32"))}
    scan = op("GpuLoadParquet: table=t, projections=[k@1, x@0], partition_groups=[[[0]]], lanes=1, "
              "batches=multiple", (), tables)
    assert [(n, t.text) for n, t in scan.schema] == [("k", "Int64"), ("x", "Decimal128(15,2)")]
    named = frame(INPUT, ROWS).rename({"c0": "k", "c1": "s", "c2": "x"})
    assert rows(scan.read(named), scan.schema)[0] == (1, decimal.Decimal("1.00"))


def test_a_scan_holds_a_parquet_decimal_as_its_unscaled_integer():
    tables = {"t": dict(schema("x:Decimal128(15,2)"))}
    scan = op("GpuLoadParquet: table=t, projections=[x@0], partition_groups=[[[0]]], lanes=1, "
              "batches=multiple", (), tables)
    read = support.pl.from_arrow(pa.table({"x": pa.array([decimal.Decimal("1.25"), None],
                                                         pa.decimal128(15, 2))}))
    assert rows(scan.read(read), scan.schema, sort=False) == [(decimal.Decimal("1.25"),), (None,)]


def test_a_parquet_decimal_of_another_scale_than_the_plan_is_refused():
    tables = {"t": dict(schema("x:Decimal128(15,2)"))}
    scan = op("GpuLoadParquet: table=t, projections=[x@0], partition_groups=[[[0]]], lanes=1, "
              "batches=multiple", (), tables)
    read = support.pl.from_arrow(pa.table({"x": pa.array([decimal.Decimal("1.250")],
                                                         pa.decimal128(15, 3))}))
    with raises(ValueError, r"t.x is Decimal\(precision=15, scale=3\) in the file, and "
                            r"Decimal128\(15,2\) in the plan"):
        scan.read(read)


def test_a_scan_of_a_column_of_a_type_the_executor_does_not_read_is_refused():
    with raises(ValueError, r"t has no column \['y'\]"):
        op("GpuLoadParquet: table=t, projections=[y@0], partition_groups=[[[0]]], lanes=1, "
           "batches=multiple", (), {"t": dict(schema("x:Int64"))})


def test_a_filter_keeps_rows_or_writes_a_mask():
    f = op("GpuFilter: predicate=k@0 >= 2, projection=[s@1], lanes=1, batches=multiple")
    assert [n for n, _ in f.schema] == ["s"]
    assert rows(f.push(frame(INPUT, ROWS)), f.schema) == [("b",), ("c",)]
    f.mask = True
    masked = f.push(frame(INPUT, ROWS))
    assert masked.height == 4 and masked["__mask"].to_list() == [True, False, False, True]


def test_a_projection_computes_and_names_its_columns_and_carries_a_mask():
    p = op("GpuProject: exprs=[x@2 * 2 as y, s@1], lanes=1, batches=multiple")
    assert [(n, t.text) for n, t in p.schema] == [("y", "Decimal128(36,2)"), ("s", "Utf8")]
    masked = frame(INPUT, ROWS).with_columns(__mask=True)
    assert p.push(masked).columns == ["c0", "c1", "__mask"]


def test_a_projection_of_literals_alone_gives_a_row_per_row():
    p = op("GpuProject: exprs=[0 as __rowmarker__], lanes=1, batches=multiple")
    assert rows(p.push(frame(INPUT, ROWS)), p.schema) == [(0,)] * 4


def test_a_sort_with_a_fetch_cuts_each_part_and_keeps_the_best_of_each_batch():
    s = op("GpuSort: by=[k@0 desc nulls_first], fetch=2, lanes=1, batches=multiple, sorted_on=[k@0 desc nulls_first]")
    first = s.push(frame(INPUT, ROWS[:2]), "a")
    second = s.push(frame(INPUT, ROWS[2:]), "a")
    other = s.push(frame(INPUT, ROWS[:1]), "b")
    assert [r[0] for r in rows(first, s.schema, sort=False)] == [3, 1]
    assert [r[0] for r in rows(second, s.schema, sort=False)] == [None, 2]
    assert [[r[0] for r in rows(best, s.schema, sort=False)] for best in s.per_batch().values()] == [[None, 3], [3]]
    assert other.height == 1


def test_a_limit_counts_its_rows_over_batches():
    lim = op("GpuLimit: skip=1, fetch=2, lanes=1, batches=multiple")
    got = [r[0] for b in (ROWS[:2], ROWS[2:]) for r in rows(lim.push(frame(INPUT, b)), lim.schema, sort=False)]
    assert got == [1, None]


def test_the_keepers_sort_and_cut_at_their_end():
    acc = op("GpuAccumulateBatchesAndSort: by=[x@2 asc nulls_last], fetch=3, lanes=1, batches=single, "
             "sorted_on=[x@2 asc nulls_last]")
    acc.keep(frame(INPUT, ROWS[:2]))
    acc.keep(frame(INPUT, ROWS[2:]))
    assert [r[0] for r in rows(acc.drain(), acc.schema, sort=False)] == [1, 2, 3]
    unload = op("GpuUnload: skip=1, fetch=1")
    unload.keep(frame(INPUT, ROWS))
    assert rows(unload.drain(), unload.schema, sort=False)[0][0] == 1


def test_a_union_takes_the_types_of_its_first_child():
    u = op("GpuUnion: lanes=1, batches=multiple", (INPUT, INPUT))
    assert u.schema == INPUT and u.push(frame(INPUT, ROWS), 1).height == 4


def test_an_unknown_node_is_refused():
    with raises(ValueError, match="GpuEmpty"):
        op("GpuEmpty: lanes=1")


if __name__ == "__main__":
    raise SystemExit(main(globals()))
