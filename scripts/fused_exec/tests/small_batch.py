"""Small tables in parquet files, small recorded trees over them, and the plan of the fused-plan
script for those trees.

A tree is written as in `scripts/fused_plan/tests/small_trees.py`: each node line ends in
`| <rows> <bytes>`. Its rows are the true rows of the node over the tables here, so that a run can
be held to them.
"""

import decimal
import pathlib
import tempfile

import pyarrow as pa
import pyarrow.parquet as pq

import support  # noqa: F401
from flow import Flow
from passes import Tables
from planner import plan_benchmark
from recorded import read_recorded
from small_trees import recorded as section
from text import render
from widths import Widths

#: The rows of a row group of the small tables.
GROUP = 4

QUANTITY = [decimal.Decimal(f"{i + 1}.00") for i in range(12)]
TABLES = {
    "lineitem": {
        "l_orderkey": pa.array([1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6], pa.int64()),
        "l_quantity": pa.array(QUANTITY, pa.decimal128(15, 2)),
        "l_comment": pa.array([f"c{i}" for i in range(12)], pa.string()),
    },
    "orders": {
        "o_orderkey": pa.array([1, 2, 3, 4, 5, 6], pa.int64()),
        "o_orderpriority": pa.array(["1-URGENT", "2-HIGH", "1-URGENT", "3-MEDIUM", "2-HIGH",
                                     "5-LOW"], pa.string()),
    },
}


def write_tables(folder, tables=None):
    """Each table in `<folder>/<table>.parquet`, in row groups of `GROUP` rows, by name."""
    out = {}
    for name, columns in (tables or TABLES).items():
        out[name] = folder / f"{name}.parquet"
        pq.write_table(pa.table(columns), out[name], row_group_size=GROUP)
    return out


def scan_line(table, columns, depth, groups, rows):
    """A scan of the first `groups` row groups, or of the row groups in the list `groups`."""
    projections = ", ".join(f"{c}@{at}" for at, c in enumerate(columns))
    ids = ",".join(map(str, range(groups) if isinstance(groups, int) else groups))
    return (f"{'  ' * depth}GpuLoadParquet: table={table}, projections=[{projections}], "
            f"partition_groups=[[[{ids}]]], lanes=1, batches=multiple | {rows} {rows * 8 * len(columns)}")


def benchmark_text(trees):
    """The text of a `*.benchmark.txt` with one section per tree."""
    return "".join(f"== {name}\n{section(tree)}" for name, tree in trees.items())


def planned(trees, chunk=10**9, budget=10**9):
    """`(plan text, recorded queries, widths)` of `trees`, by the fused-plan script."""
    queries = read_recorded(benchmark_text(trees))
    flows = {name: Flow(q.flow_query) for name, q in queries.items()}
    widths = Widths([s for q in queries.values() for s in q.flow_query.scans], GROUP)
    plan = plan_benchmark(flows, Tables(widths, chunk), budget)
    text = render("small", {n: q.flow_query for n, q in queries.items()}, plan, chunk)
    return text, queries, widths


def folder():
    return pathlib.Path(tempfile.mkdtemp(prefix="fused-exec-"))
