"""Reads, chunks and working sets of the sf40 batches.

A **chunk** is one (file, column, row group). A query's working set is the chunks of its reads in
the unfused tp1_single tree. The decoded bytes of a chunk are the table's rows per row group
times the column's decoded width. The widths are fitted by non-negative least squares over every
read's bytes per row, because a tree gives bytes per read, not per column. Where a file has more
columns than independent reads, the reads do not fix every width, and `distinct_range` gives
the lowest and highest bytes that fit the reads exactly.
"""

import itertools
import math
from collections import defaultdict
from dataclasses import dataclass
from functools import lru_cache

import numpy as np

import inputs

MAX_VERTICES = 200_000
FACTS = {"tpch": {"lineitem", "orders"},
         "tpcds": {"store_sales", "catalog_sales", "web_sales", "store_returns",
                   "catalog_returns", "web_returns", "inventory"}}


@dataclass(frozen=True)
class Read:
    """One read node: what it read, and its measured time."""
    source: str          # the query, or `fused:<batch>`
    table: str
    columns: tuple       # column names
    row_groups: tuple
    rows: int
    bytes: int
    us: int


def nnls(a, y):
    """Lawson-Hanson non-negative least squares: `argmin |a x - y|` with `x >= 0`."""
    a, y = np.asarray(a, float), np.asarray(y, float)
    n = a.shape[1]
    x, free = np.zeros(n), np.zeros(n, bool)
    for _ in range(3 * n + 10):
        gradient = a.T @ (y - a @ x)
        if free.all() or gradient[~free].max() <= 1e-10 * max(1.0, np.abs(gradient).max()):
            break
        free[np.argmax(np.where(free, -np.inf, gradient))] = True
        while True:
            z = np.zeros(n)
            z[free] = np.linalg.lstsq(a[:, free], y, rcond=None)[0]
            if (z[free] > 0).all():
                x = z
                break
            negative = free & (z <= 0)
            step = np.min(x[negative] / (x[negative] - z[negative]))
            x = x + step * (z - x)
            free &= x > 1e-12
    return x


def sum_range(a, y, weights):
    """`(min, max)` of `weights . x` over every `x >= 0` with `a x = y`. The solutions are
    `x0 + N t`, `N` the null space of `a`; the extremes lie at vertices, where `len(t)` of the
    `x >= 0` bounds hold with equality, so the vertices are enumerated."""
    a, y, weights = np.asarray(a, float), np.asarray(y, float), np.asarray(weights, float)
    read = a.any(axis=0)
    if weights[~read].any():
        raise ValueError("a weighted column is in no read, so its width has no bound")
    a, weights = a[:, read], weights[read]
    x0 = nnls(a, y)
    _, singular, vt = np.linalg.svd(a)
    rank = int((singular > 1e-9 * singular.max()).sum())
    null = vt[rank:].T
    if null.shape[1] == 0:
        value = round(float(weights @ x0), 6)
        return value, value
    if math.comb(len(x0), null.shape[1]) > MAX_VERTICES:
        raise ValueError(f"{null.shape[1]} free widths of {len(x0)}: too many vertices")
    values = []
    for bound in itertools.combinations(range(len(x0)), null.shape[1]):
        rows = list(bound)
        if abs(np.linalg.det(null[rows])) < 1e-12:
            continue
        x = x0 + null @ np.linalg.solve(null[rows], -x0[rows])
        if x.min() >= -1e-9 * max(1.0, x0.max()):
            values.append(float(weights @ x))
    return round(min(values), 6), round(max(values), 6)


def _read(source, node):
    return Read(source, node.table, node.column_names, node.row_groups, node.rows, node.bytes,
                node.total_us)


@lru_cache(None)
def unfused_reads(dataset):
    """Every read of the batch set's unfused trees."""
    timed = inputs.unfused(dataset)
    return tuple(_read(q, n) for q in inputs.counted(dataset) for n in timed[q].nodes if n.is_read)


@lru_cache(None)
def fused_reads(dataset):
    """Every distinct read of each measured fused batch, a shared read once."""
    return tuple(_read(f"fused:{name}", n) for name, batch in inputs.fused(dataset).items()
                 for n in batch.nodes if n.is_read)


class Geometry:
    """Rows per row group and decoded width per column, per table."""

    def __init__(self, reads):
        by_table = defaultdict(list)
        for read in reads:
            by_table[read.table].append(read)
        self.row_groups, self.rows_per_group, self.width, self.system = {}, {}, {}, {}
        for table, rs in by_table.items():
            count = max((max(r.row_groups) + 1 for r in rs if r.row_groups), default=1)
            whole = [r.rows for r in rs if len(r.row_groups) == count and r.rows]
            self.row_groups[table] = count
            self.rows_per_group[table] = max(whole or [r.rows for r in rs]) / count
            columns = sorted({c for r in rs for c in r.columns})
            fitted = [r for r in rs if r.rows and r.columns]
            a = [[1.0 if c in r.columns else 0.0 for c in columns] for r in fitted]
            y = [r.bytes / r.rows for r in fitted]
            self.width[table] = dict(zip(columns, nnls(a, y) if fitted else []))
            self.system[table] = (columns, a, y)

    def chunk_bytes(self, table, column):
        return self.rows_per_group[table] * self.width[table].get(column, 0.0)

    def bytes(self, table, columns, row_groups):
        return len(row_groups) * sum(self.chunk_bytes(table, c) for c in columns)


@lru_cache(None)
def geometry(dataset):
    return Geometry(unfused_reads(dataset) + fused_reads(dataset))


def working_sets(dataset, queries):
    """`{query: set of (table, column, row group)}` from the unfused reads."""
    out = {q: set() for q in queries}
    for read in unfused_reads(dataset):
        if read.source in out:
            out[read.source].update((read.table, c, g) for c in read.columns
                                    for g in read.row_groups)
    return out


def distinct_bytes(dataset, chunk_set):
    shape = geometry(dataset)
    return sum(shape.chunk_bytes(table, column) for table, column, _ in chunk_set)


def distinct_range(dataset, chunk_set):
    """`(low, high)` decoded bytes of `chunk_set` over every set of widths that fits the reads."""
    shape = geometry(dataset)
    per_column = defaultdict(int)
    for table, column, _ in chunk_set:
        per_column[(table, column)] += 1
    low = high = 0.0
    for table in {t for t, _ in per_column}:
        columns, a, y = shape.system[table]
        weights = [per_column[(table, c)] * shape.rows_per_group[table] for c in columns]
        lo, hi = sum_range(a, y, weights)
        low, high = low + lo, high + hi
    return low, high
