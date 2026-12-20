"""`held_to_duckdb`: a run's answer against DuckDB's committed one, `duckdb-result.txt` — a table
parsed at the plan's declared types, a fingerprint compared as `test_support/fingerprint.rs`
compares one."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/plans/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.plans"

import datetime
import decimal

import numpy as np
import pandas as pd

from ..harness import main, raises
from ...plans.answers import duckdb_result, duckdb_sections, held_to_duckdb

D = decimal.Decimal
SCHEMA = [("k", "Int64"), ("price", "Decimal128(15,2)"), ("day", "Date32"), ("name", "Utf8"),
          ("flag", "Boolean"), ("ratio", "Float64")]
ROWS = [
    (1, D("10.25"), datetime.date(1994, 1, 2), "a | b", True, 0.5),
    (2, D("-3.00"), datetime.date(1995, 3, 4), None, False, 1.25),
    (None, None, None, " c ", None, None),  # a value's own spaces: the table pads on the right only
]


def ours(rows=ROWS) -> pd.DataFrame:
    """`rows` as the prototype's frames carry them: a decimal as float64, a date as datetime64,
    an integer column with a NULL as float64."""
    columns = list(zip(*rows))
    return pd.DataFrame({
        "k": pd.array(columns[0], dtype="float64"),
        "price": [np.nan if v is None else float(v) for v in columns[1]],
        "day": pd.to_datetime(list(columns[2])),
        "name": list(columns[3]),
        "flag": list(columns[4]),
        "ratio": [np.nan if v is None else v for v in columns[5]],
    })


def table(rows=ROWS) -> str:
    return duckdb_result().render(["k", "sum(price)", "day", "name", "flag", "ratio"], rows)


def fingerprinted(rows=ROWS, types=("BIGINT", "DECIMAL(15,2)", "DATE", "VARCHAR", "BOOLEAN", "DOUBLE")) -> str:
    return duckdb_result().fingerprint(["k", "price", "day", "name", "flag", "ratio"], list(types), rows)


def test_a_table_is_read_at_the_plan_s_types_and_held_as_a_multiset():
    held_to_duckdb("tpch", "q1", ours(ROWS[::-1]), SCHEMA, table())


def test_a_changed_cell_in_a_table_is_another_answer():
    changed = ours()
    changed.loc[0, "price"] = 10.35
    with raises(AssertionError, "price"):
        held_to_duckdb("tpch", "q1", changed, SCHEMA, table())
    with raises(AssertionError, "rows"):
        held_to_duckdb("tpch", "q1", ours(ROWS[:2]), SCHEMA, table())


def test_an_unordered_limit_is_held_to_its_count():
    other = [(9, D("1.00"), datetime.date(2000, 1, 1), "z", True, 2.0)] + ROWS[1:]
    held_to_duckdb("tpch", "scan-limit", ours(other), SCHEMA, table())


def test_an_empty_answer_keeps_its_columns():
    empty = ours().iloc[:0]
    held_to_duckdb("tpcds", "q17", empty, SCHEMA, table([]))
    with raises(AssertionError, "rows"):
        held_to_duckdb("tpcds", "q17", ours(), SCHEMA, table([]))


def test_a_fingerprint_is_matched_from_the_declared_types():
    held_to_duckdb("tpch", "q18", ours(ROWS[::-1]), SCHEMA, fingerprinted())


def test_a_fingerprint_reads_each_column_s_class_off_the_section():
    """DuckDB's `avg` is a DOUBLE where the plan declares a decimal: the section's triple
    classes it, and the decimal's cells, at its scale, are what the triple sums."""
    schema = SCHEMA[:1] + [("price", "Decimal128(19,6)")] + SCHEMA[2:]
    section = fingerprinted(types=("BIGINT", "DOUBLE", "DATE", "VARCHAR", "BOOLEAN", "DOUBLE"),
                            rows=[(r[0], None if r[1] is None else float(r[1])) + r[2:] for r in ROWS])
    held_to_duckdb("tpch", "q18", ours(), schema, section)


def test_a_fingerprint_names_what_moved():
    moved = ours()
    moved.loc[0, "name"] = "a | c"
    with raises(AssertionError, "hash"):
        held_to_duckdb("tpch", "q18", moved, SCHEMA, fingerprinted())
    off = ours()
    off.loc[0, "ratio"] = 0.5 * (1 + 1e-9)
    with raises(AssertionError, "col 5: sum"):
        held_to_duckdb("tpch", "q18", off, SCHEMA, fingerprinted())
    near = ours()
    near.loc[0, "ratio"] = 0.5 * (1 + 1e-13)
    held_to_duckdb("tpch", "q18", near, SCHEMA, fingerprinted())
    with raises(AssertionError, "col 0"):
        held_to_duckdb("tpch", "q18", ours().assign(k=np.nan), SCHEMA, fingerprinted())


def test_a_decimal_cell_is_written_at_its_scale_whatever_its_float():
    drifted = ours()
    drifted.loc[0, "price"] = 10.249999999
    held_to_duckdb("tpch", "q18", drifted, SCHEMA, fingerprinted())
    zero = ours([(1, D("0.00"),) + ROWS[0][2:]])
    zero.loc[0, "price"] = -1e-12
    held_to_duckdb("tpch", "q18", zero, SCHEMA, fingerprinted([(1, D("0.00"),) + ROWS[0][2:]]))


def test_the_committed_files_hold_a_table_or_a_fingerprint_per_query():
    for bench in ("tpch", "tpcds"):
        found = duckdb_sections(bench)
        assert "q1" in found and all(
            text.startswith(("+", "fingerprint: ")) for text in found.values()), bench


if __name__ == "__main__":
    raise SystemExit(main(globals()))
