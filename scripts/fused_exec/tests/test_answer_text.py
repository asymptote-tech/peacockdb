"""`answer_text.py`: an answer rendered as DuckDB's answers are, a fingerprint over the size limit."""

import datetime

import support  # noqa: F401
from answer_text import duckdb_type, render_answers
from harness import main
from support import frame, schema

COLUMNS = schema("name:Utf8, price:Decimal128(15,2), f:Float64, d:Date32, n:Int64")
ROWS = [("b", "1.50", 0.25, None, 3), ("a", "-2.00", None, None, None)]


def test_a_section_sorts_its_rows_and_keeps_the_decimal_scale():
    rows = [ROWS[0][:3] + (datetime.date(1995, 3, 15), 3), ROWS[1]]
    text = render_answers("tpch", {"unordered": (COLUMNS, frame(COLUMNS, rows))})
    assert text.splitlines()[0] == "== unordered"
    body = text.splitlines()[4:6]
    assert body == ["| a    | -2.00 |      |            |   |", "| b    | 1.50  | 0.25 | 1995-03-15 | 3 |"]


def test_an_ordered_query_keeps_its_order():
    text = render_answers("tpch", {"q3": (COLUMNS, frame(COLUMNS, ROWS))})
    assert text.splitlines()[4].startswith("| b ")


def test_an_answer_over_the_limit_is_a_fingerprint():
    many = [(f"name {i:07d}", "1.00", 1.0, None, i) for i in range(10000)]
    text = render_answers("tpch", {"q1": (COLUMNS, frame(COLUMNS, many))})
    assert text.splitlines()[1] == "fingerprint: rows=10000"
    assert "col 2: nonnull=10000 sum=1.00000000000000000e4" in text


def test_each_kind_has_a_duckdb_type_for_the_fingerprint():
    assert [duckdb_type(t) for _, t in COLUMNS] == ["VARCHAR", "DECIMAL", "DOUBLE", "DATE", "BIGINT"]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
