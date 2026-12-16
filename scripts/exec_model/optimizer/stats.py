"""Table statistics for the estimator: NDV and strings' mean length from the dataset's sidecar
(`testdata/stats/<dataset>.json`, written by `peacockdb analyze --exact`), everything else — rows,
min/max, null counts — from the parquet footer, over whichever row groups a scan reads.

A missing sidecar, a table or column it lacks, or a table whose file no longer matches the
fingerprint recorded for it is refused, table by table. Never a guess in its place: NDV =
rows is exactly the error the sidecar exists to remove.
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import struct
from dataclasses import dataclass
from decimal import Decimal

import pyarrow.parquet as pq

from ..errors import StatsError

FORMAT = 3


@dataclass(frozen=True)
class ColumnStats:
    """One column over some row groups: `ndv` and `avg_bytes` — a string's mean length over
    its non-null values, None for any other type — are the whole table's, the rest those
    groups'. `nulls`, `low`, `high` are None where a group's footer does not say."""

    ndv: int
    nulls: int | None
    low: object | None
    high: object | None
    avg_bytes: float | None = None


def column_paths(metadata) -> list[str]:
    """The footer's leaf columns by path, in schema order: the index of one is its chunk's."""
    return [metadata.schema.column(i).path for i in range(metadata.num_columns)]


def flat_columns(metadata) -> list[str]:
    """The columns whose footer min/max bound a row's value, in schema order. A list column's
    leaf, `name.list.element`, has min/max over its elements, so the embeddings are not among them."""
    return [p for p in column_paths(metadata) if "." not in p]


def fingerprint(metadata) -> dict:
    """What `peacockdb analyze` records per table: the rows, and the sha256 of
    `fingerprint_text`. The vector columns are left out, so one sidecar fits a dataset whichever
    embeddings it was generated with."""
    digest = hashlib.sha256(fingerprint_text(metadata).encode()).hexdigest()
    return {"rows": metadata.num_rows, "statistics_sha256": digest}


def fingerprint_text(metadata) -> str:
    """One line per flat column and row group, as the engine writes it: the path, the group, its
    rows, its NULL count or `-`, its minimum and maximum or `-` for both. An INT96's bounds count
    as absent. pyarrow reads the deprecated bounds of a footer that records no column orders,
    where the engine reads none; `peacockdb analyze` refuses such a file."""
    lines = []
    for i, path in enumerate(column_paths(metadata)):
        if "." in path:
            continue
        physical = metadata.schema.column(i).physical_type
        for g in range(metadata.num_row_groups):
            stats = metadata.row_group(g).column(i).statistics
            nulls = str(stats.null_count) if stats is not None and stats.has_null_count else "-"
            low = high = "-"
            if stats is not None and stats.has_min_max and physical != "INT96":
                low, high = (bound_text(v, physical) for v in (stats.min_raw, stats.max_raw))
            lines.append(f"{path} {g} {metadata.row_group(g).num_rows} {nulls} {low} {high}\n")
    return "".join(lines)


def bound_text(value, physical: str) -> str:
    """A bound as the fingerprint writes it: an integer or a boolean in decimal, a float as the
    hex of its 64-bit pattern, bytes as `x` and their hex."""
    if physical in ("FLOAT", "DOUBLE"):
        return struct.pack(">d", value).hex()
    if physical in ("BYTE_ARRAY", "FIXED_LEN_BYTE_ARRAY"):
        return "x" + (value if isinstance(value, bytes) else value.encode()).hex()
    return str(int(value))


def chunk_bounds(stats, column) -> tuple:
    """A chunk's (min, max) as values. A decimal is built from the stored integer: pyarrow
    before 23 cannot convert one kept as INT32/INT64, which is how DuckDB writes them."""
    if column.logical_type.type != "DECIMAL":
        return stats.min, stats.max
    unscaled = lambda v: int.from_bytes(v, "big", signed=True) if isinstance(v, bytes) else v
    return tuple(Decimal(f"{unscaled(v)}e-{column.scale}") for v in (stats.min_raw, stats.max_raw))


class Statistics:
    """The statistics of one dataset directory of `<table>.parquet`; the sidecar defaults to
    `<directory>/../stats/<directory name>.json`."""

    def __init__(self, directory: pathlib.Path, sidecar: pathlib.Path | None = None):
        self.directory = pathlib.Path(directory)
        path = sidecar or self.directory.parent / "stats" / f"{self.directory.name}.json"
        if not path.exists():
            raise StatsError(f"no statistics sidecar {path}: count it with `peacockdb analyze --exact`")
        document = json.loads(path.read_text())
        if document.get("format") != FORMAT:
            raise StatsError(f"{path}: format {document.get('format')}, this reader knows {FORMAT}")
        self._sidecar, self._tables, self._footers = path, document["tables"], {}

    def rows(self, table: str, row_groups=None) -> int:
        metadata = self._footer(table)
        return sum(metadata.row_group(g).num_rows for g in self._groups(metadata, row_groups))

    def column(self, table: str, column: str, row_groups=None) -> ColumnStats:
        metadata = self._footer(table)
        entry = self._tables[table]["columns"].get(column)
        if entry is None:
            raise StatsError(f"{self._sidecar}: no column {table}.{column}")
        paths = column_paths(metadata)
        if column not in paths:
            raise StatsError(f"{table}.{column} is not a flat column: its footer has no min/max")
        at = paths.index(column)
        stats = [metadata.row_group(g).column(at).statistics for g in self._groups(metadata, row_groups)]
        nulls = None if any(s is None or not s.has_null_count for s in stats) else sum(s.null_count for s in stats)
        # A group of only NULLs (`num_values` counts non-nulls) has no min/max and bounds
        # nothing; one without statistics could hold any value, so the range is unknown.
        if any(s is None or not s.has_min_max and s.num_values > 0 for s in stats):
            low = high = None
        else:
            bounds = [chunk_bounds(s, metadata.schema.column(at)) for s in stats if s.has_min_max]
            low = min((b[0] for b in bounds), default=None)
            high = max((b[1] for b in bounds), default=None)
        return ColumnStats(entry["ndv"], nulls, low, high, entry.get("avg_bytes"))

    def columns(self, table: str) -> list[str]:
        """The table's flat columns, in schema order."""
        return column_paths(self._footer(table))

    def composite_ndv(self, table: str, columns) -> int | None:
        """The NDV of a same-table key set, in any order; None where the sidecar did not count it."""
        self._footer(table)
        wanted = sorted(columns)
        return next((k["ndv"] for k in self._tables[table].get("composite", [])
                     if sorted(k["columns"]) == wanted), None)

    def _footer(self, table: str):
        """The table's footer, once its file is checked against the sidecar's fingerprint."""
        if table not in self._footers:
            if table not in self._tables:
                raise StatsError(f"{self._sidecar}: no table {table}")
            path = self.directory / f"{table}.parquet"
            metadata = pq.ParquetFile(path).metadata
            recorded, actual = self._tables[table]["fingerprint"], fingerprint(metadata)
            if recorded != actual:
                raise StatsError(f"{path} does not match {self._sidecar} (recorded {recorded}, file "
                                 f"{actual}): count the sidecar again with `peacockdb analyze --exact`")
            self._footers[table] = metadata
        return self._footers[table]

    @staticmethod
    def _groups(metadata, row_groups):
        return range(metadata.num_row_groups) if row_groups is None else row_groups
