"""Two answers to one query compared as strictly as SQL allows: the rows as a multiset, the
ORDER BY columns by position, money within a tolerance. The corpus suites compare the prototype
with DuckDB through `matches_oracle`; `run.py` compares an optimized run with the planned one
through `same_answer`, and the reference's stages hold theirs to DuckDB's committed answer
through `held_to_duckdb`.
"""

from __future__ import annotations

import datetime
import decimal
import functools
import hashlib
import importlib.util
import math
import re

import numpy as np
import pandas as pd

from .goldens import ROOT, sections

#: A LIMIT over unordered rows: which rows is not determined, only how many.
UNORDERED_LIMIT = frozenset({("tpch", "scan-limit"), ("tpch", "nested-limits")})


def same_answer(bench: str, query: str, got: pd.DataFrame, want: pd.DataFrame, label: str) -> None:
    """`got` is `want` as a multiset, or how many where the query does not determine which rows;
    an `AssertionError` naming what differs otherwise. Columns by position: the two runs' names
    may be spelled apart."""
    _require(len(got.columns) == len(want.columns), f"{label}: {list(got.columns)} vs {list(want.columns)}")
    got = got.set_axis(list(want.columns), axis=1)
    if (bench, query) in UNORDERED_LIMIT:
        _require(len(got) == len(want), f"{label}: {len(got)} rows vs {len(want)}")
        return
    matches_oracle(got, want, label)


def _compare_columns(got: pd.DataFrame, want: pd.DataFrame, columns, label: str, what: str):
    """Column by column, aligning only what the transport could not carry.

    A date is compared against the engine's own dtype. Money is compared with a tolerance,
    since summing six million floats in a different order moves the last bits.
    """
    for column in columns:
        left, right = got[column], want[column]
        if pd.api.types.is_datetime64_any_dtype(left):
            right = pd.to_datetime(right)
        if pd.api.types.is_numeric_dtype(left) and pd.api.types.is_numeric_dtype(right):
            _require(np.allclose(left.to_numpy(dtype=float), right.to_numpy(dtype=float),
                                 rtol=1e-9, atol=1e-2, equal_nan=True),
                     f"{label}: {what} {column} differs from the answer it is held to")
        else:
            def nulls_alike(values):
                return [None if pd.isna(v) else v for v in values]

            _require(nulls_alike(left) == nulls_alike(right),
                     f"{label}: {what} {column} differs from the answer it is held to")


def _canonical(frame: pd.DataFrame, inexact) -> pd.DataFrame:
    """One frame's rows in an order that depends on nothing but their values. Exact columns
    lead; the inexact ones follow, rounded for the sort only — money summed in another order
    differs in the last bits, and that noise must not reorder the rows. `inexact` comes from
    both frames, not this one: surrogate keys arrive as float where some are null and as int
    from DuckDB, and a per-frame split would sort the two sides by different columns."""
    keys = frame.copy()
    for column in inexact:
        keys[column] = pd.to_numeric(keys[column], errors="coerce").round(4)
    order = [c for c in keys.columns if c not in inexact] + list(inexact)
    return frame.loc[
        keys.sort_values(order, kind="stable", na_position="first").index
    ].reset_index(drop=True)


def matches_oracle(got: pd.DataFrame, want: pd.DataFrame, label: str, order_by=None):
    """`got` against another answer — DuckDB's, in the corpus suites — as strictly as SQL allows:
    the column names as declared, the rows as a multiset, and the `order_by` columns (the
    query's ORDER BY as output names; None for none) by position, since tied sort keys leave
    the rows' order open. design.md, "DuckDB, the oracle", says why not whole rows by position."""
    _require(list(got.columns) == list(want.columns),
             f"{label}: {list(got.columns)} vs the query's {list(want.columns)}")
    _require(len(got) == len(want), f"{label}: {len(got)} rows vs {len(want)} in the answer it is held to")
    if order_by:
        missing = [column for column in order_by if column not in want.columns]
        _require(not missing, f"{label}: ORDER BY names {missing}, which the output has not")
        _compare_columns(got, want, order_by, label, "sort key")
    inexact = [
        column for column in want.columns
        if pd.api.types.is_float_dtype(got[column]) or pd.api.types.is_float_dtype(want[column])
    ]
    _compare_columns(_canonical(got, inexact), _canonical(want, inexact),
                     list(want.columns), label, "column")


def _require(holds: bool, message: str) -> None:
    """An `AssertionError` raised by hand: `python -O` strips `assert`, and a compare that passes
    vacuously there would let `run.py` write a wrong answer's run."""
    if not holds:
        raise AssertionError(message)


# -- DuckDB's committed answer --------------------------------------------------------------

#: `test_support/mod.rs`'s `DUCKDB_FLOAT_TOLERANCE`: a fingerprint's triples, relative.
DUCKDB_FLOAT_TOLERANCE = 1e-11


@functools.cache
def duckdb_result():
    """`testdata/duckdb_result.py`, the file's writer: its fingerprint's text is reused, not
    rewritten, so the two cannot drift apart."""
    spec = importlib.util.spec_from_file_location("duckdb_result", ROOT / "duckdb_result.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


@functools.cache
def duckdb_sections(bench: str) -> dict[str, str]:
    return dict(sections((ROOT / "goldens" / f"{bench}.sf1" / "duckdb-result.txt").read_text()))


def held_to_duckdb(bench: str, query: str, got: pd.DataFrame, schema, section: str) -> None:
    """`got`, a run's answer under the plan's output `schema` ((name, type) per column), against
    `section`, DuckDB's: a table read at the declared types and held by `same_answer`, or a
    fingerprint compared as `fingerprint.rs`'s `compare_over_cap` compares one. An
    `AssertionError` naming what differs otherwise."""
    label = f"{bench} {query} against DuckDB"
    types = [type_text for _, type_text in schema]
    _require(len(got.columns) == len(types), f"{label}: {len(got.columns)} columns, the plan declares {len(types)}")
    cells = [[_cell(v, t) for v in got.iloc[:, at]] for at, t in enumerate(types)]
    if section.startswith("fingerprint: "):
        _fingerprint_matches(cells, section, label)
        return
    names, rows = _table(section)
    _require(len(names) == len(types), f"{label}: DuckDB answers {len(names)} columns, the plan declares {len(types)}")
    want = pd.DataFrame({name: _typed([row[at] for row in rows], types[at])
                         for at, name in enumerate(names)})
    # A string's trailing spaces are lost in the table's padding, so ours lose them too.
    ours = pd.DataFrame({name: _typed([c.rstrip() for c in column], types[at]) if _is_text(types[at])
                         else got.iloc[:, at].to_numpy()
                         for at, (name, column) in enumerate(zip(names, cells))})
    same_answer(bench, query, ours, want, label)


def _table(section: str) -> tuple[list[str], list[list[str]]]:
    """A rendered table's header and rows as cells, cut at the border's `+`: a cell may hold
    ` | ` itself. Only the padding on the right is taken off; a value's leading space is its own."""
    lines = section.splitlines()
    spans = [(m.start() + 2, m.end() - 1) for m in re.finditer(r"\+-+(?=\+)", lines[0])]
    split = lambda line: [line[start:end].rstrip() for start, end in spans]
    return split(lines[1]), [split(line) for line in lines[3:-1]]


def _is_text(type_text: str) -> bool:
    return type_text in ("Utf8", "LargeUtf8")


def _typed(cells: list[str], type_text: str):
    """Cells, rendered, as the prototype's frames carry the declared type. An empty cell is NULL:
    the rendering cannot tell an empty string from one."""
    if _is_text(type_text):
        return [c if c else None for c in cells]
    if type_text == "Boolean":
        return [{"true": True, "false": False}.get(c) for c in cells]
    if type_text.startswith(("Date", "Timestamp")):
        return pd.to_datetime([c if c else None for c in cells])
    return np.array([float(c) if c else np.nan for c in cells])


def _cell(value, type_text: str) -> str:
    """`value` as `fingerprint.rs` renders the declared type, NULL as empty: a decimal at its
    scale from the float the prototype carries it in, rounded half away from zero as arrow's
    cast is, and never as -0."""
    if value is None or value is pd.NaT or (isinstance(value, float) and math.isnan(value)):
        return ""
    if type_text.startswith("Decimal128"):
        scale = int(type_text.rstrip(")").split(",")[1])
        exact = decimal.Decimal(float(value)).quantize(decimal.Decimal(1).scaleb(-scale),
                                                       rounding=decimal.ROUND_HALF_UP)
        return format(abs(exact) if exact == 0 else exact, "f")
    if type_text == "Boolean":
        return "true" if value else "false"
    if type_text.startswith(("Int", "UInt")):
        return str(int(value))
    if type_text.startswith("Float"):
        return repr(float(value))
    if type_text.startswith("Date"):
        return pd.Timestamp(value).strftime("%Y-%m-%d")
    if type_text.startswith("Timestamp"):
        return duckdb_result().cell(pd.Timestamp(value).to_pydatetime())
    if _is_text(type_text):
        return str(value)
    raise ValueError(f"type `{type_text}` has no rendering in fingerprint.rs's cells")


def _fingerprint_matches(cells: list[list[str]], section: str, label: str) -> None:
    """`cells`, by column, fingerprinted under the classes `section` declares — a column with a
    triple is approximate, whatever the plan declares — and held to it as `compare_fingerprints`
    holds two: rows, then per column its values and its triple, then the hash."""
    lines = section.splitlines()
    want_rows = int(lines[0].split("rows=")[1])
    columns = [dict(re.findall(r"(\w+)=(\S+)", line.split(":", 1)[1])) for line in lines[1:-1]]
    want_hash = lines[-1].removeprefix("hash: ")
    rows = len(cells[0]) if cells else 0
    _require(rows == want_rows, f"{label}: ours has {rows} rows, DuckDB {want_rows}")
    _require(len(cells) == len(columns), f"{label}: ours has {len(cells)} columns against {len(columns)} in DuckDB's")
    for at, (column, want) in enumerate(zip(cells, columns)):
        nonnull = sum(1 for text in column if text)
        _require(nonnull == int(want["nonnull"]), f"{label}: col {at}: ours holds {nonnull} values, DuckDB {want['nonnull']}")
        if "sum" not in want:
            continue
        text = duckdb_result().fingerprint_text(
            0, [True], [0], [[float(t) for t in column if t]], "").splitlines()[1]
        ours = dict(re.findall(r"(\w+)=(\S+)", text))
        for what in ("sum", "min", "max"):
            a, b = float(ours[what]), float(want[what])
            agree = (math.isnan(a) and math.isnan(b)) if (math.isnan(a) or math.isnan(b)) else \
                abs(a - b) <= DUCKDB_FLOAT_TOLERANCE * max(abs(a), abs(b))
            _require(agree, f"{label}: col {at}: {what} is {a} against DuckDB's {b}")
    exact = [at for at, want in enumerate(columns) if "sum" not in want]
    separator = duckdb_result().CELL_SEPARATOR
    hashed = sorted("".join(cells[at][row] + separator for at in exact) for row in range(rows))
    digest = hashlib.sha256("\n".join(hashed).encode()).hexdigest()
    _require(digest == want_hash, f"{label}: the exact columns' hash differs from DuckDB's")

