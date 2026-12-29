"""What the tests share: the import paths, and small parquet tables written to a temporary folder.

The executor imports the fused-plan script's modules by name, and the exec model's plan reader as a
package of the repository.
"""

import pathlib
import sys

SCRIPTS = pathlib.Path(__file__).resolve().parents[2]
REPO = SCRIPTS.parent
for path in (SCRIPTS / "exec_model" / "tests", SCRIPTS / "fused_plan" / "tests", SCRIPTS / "fused_plan",
             SCRIPTS / "fused_exec",
             REPO):
    if str(path) not in sys.path:
        sys.path.insert(0, str(path))

import decimal  # noqa: E402

import polars as pl  # noqa: E402

from engine_types import parse_type, value_of  # noqa: E402
from scripts.exec_model.plans.engine_plan import parse_plans  # noqa: E402


def plan(text):
    """A plan tree from its text, each node with its `schema=`."""
    lines = [line for line in text.strip("\n").splitlines()]
    return parse_plans("== q\n" + "\n".join(lines) + "\n", "test")["q"]


def schema(text):
    """`a:Int64, b:Utf8` as (name, type) pairs."""
    pairs = [part.strip().split(":") for part in text.split(", ")] if text else []
    return [(name, parse_type(t)) for name, t in pairs]


def frame(columns, rows):
    """A frame of the executor: columns `c0`, `c1`, … of `columns` (a schema), a decimal as its
    unscaled integer."""
    out = {}
    for at, (_, t) in enumerate(columns):
        values = [row[at] for row in rows]
        if t.kind == "decimal":
            values = [None if v is None else int(decimal.Decimal(v).scaleb(t.scale)) for v in values]
        out[f"c{at}"] = pl.Series(values, dtype=t.polars)
    return pl.DataFrame(out, schema={f"c{at}": t.polars for at, (_, t) in enumerate(columns)})


def rows(frame, columns, sort=True):
    """The rows of a frame as tuples of values, sorted unless `sort` is false."""
    if frame is None:
        return []
    names = [f"c{at}" for at in range(len(columns))]
    out = [tuple(value_of(t, v) for (_, t), v in zip(columns, row))
           for row in frame.select(names).rows()]
    return sorted(out, key=repr) if sort else out
