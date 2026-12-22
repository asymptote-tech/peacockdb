"""The executor's answers, rendered as DuckDB's answers are (`testdata/duckdb_result.py`).

A section has the rows sorted as text, or in the answer's order for a query whose registry line says
`no_sort`. An answer that reaches the size limit becomes a fingerprint. Its approximate columns are
those of a float type, as DuckDB's declared types decide there.
"""

import sys

import trees
from engine_types import value_of

sys.path.insert(0, str(trees.REPO / "testdata"))
import duckdb_result  # noqa: E402

_DUCKDB = {"float": "DOUBLE", "decimal": "DECIMAL", "string": "VARCHAR", "date": "DATE",
           "boolean": "BOOLEAN", "timestamp": "TIMESTAMP", "integer": "BIGINT", "null": "INTEGER"}
#: Rows of an answer that is rendered from batches, so that its values are never all held.
BATCH = 100_000


def duckdb_type(t):
    """The DuckDB type name whose class (`is_approximate`) is that of `t`."""
    return _DUCKDB[t.kind]


def _values(columns, frame):
    names = [f"c{at}" for at in range(len(columns))]
    types = [t for _, t in columns]
    for start in range(0, frame.height, BATCH):
        part = frame.slice(start, BATCH).select(names)
        yield [tuple(value_of(t, v) for t, v in zip(types, row)) for row in part.rows()]


def render_answers(dataset, answers):
    """The text of a `fused-exec-result.txt`: `answers` has, per query, its schema and its frame."""
    def answer(stem):
        columns, frame = answers[stem]
        names = [name for name, _ in columns]
        types = [duckdb_type(t) for _, t in columns]
        width = len("| " + " | ".join(names) + " |") + 1
        if (frame.height + 4) * width >= duckdb_result.CAP:
            return duckdb_result.Streamed(names, types, frame.height, _values(columns, frame))
        return names, types, [row for batch in _values(columns, frame) for row in batch]
    return duckdb_result.sections(dataset, list(answers), answer)
