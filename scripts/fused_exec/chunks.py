"""The chunks of a pass: their row groups and columns, and their rows read from the file.

`scripts/fused_plan/passes.py` gives each chunk's rows, in the order of the pass's runs. The row
groups of a chunk follow from the rows of each row group. A chunk is read with only its row groups
and columns, and a column `__group` says each row's row group.
"""

import numpy as np
import polars as pl
import pyarrow.parquet as pq

from engine_types import arrow_type_text, parse_type

GROUP = "__group"


def chunk_groups(read, group_rows):
    """`(row groups, columns)` of each chunk of a pass's `read`."""
    out, pending = [], list(read.chunks)
    for columns, groups in read.runs:
        at = 0
        while at < len(groups):
            if not pending:
                raise ValueError("the row groups of the pass outrun its chunks")
            chunk, taken, rows = pending.pop(0), [], 0
            while at < len(groups) and rows < chunk.rows:
                taken.append(groups[at])
                rows += group_rows[groups[at]]
                at += 1
            if rows != chunk.rows:
                raise ValueError(f"a chunk of {chunk.rows} rows ends inside row group {taken[-1]}")
            out.append((taken, sorted(columns)))
    if pending:
        raise ValueError(f"{len(pending)} chunks of the pass have no row group")
    return out


def read_chunk(file, groups, columns, group_rows):
    """The rows of `groups` of a `pyarrow.parquet.ParquetFile`. The file's row groups must hold the
    rows that the widths give them."""
    counts = [file.metadata.row_group(g).num_rows for g in groups]
    expected = [group_rows[g] for g in groups]
    if counts != expected:
        raise ValueError(f"row groups {groups} hold {counts} rows in the file, and {expected} "
                         f"in the widths")
    frame = pl.from_arrow(file.read_row_groups(groups, columns=columns, use_threads=True))
    return frame.with_columns(pl.Series(GROUP, np.repeat(groups, counts), dtype=pl.Int32))


def file_types(files):
    """The type of each column of each table file, by table. A column of a type that the executor
    does not read is left out, and a scan of it is refused."""
    out = {}
    for table, path in files.items():
        out[table] = {}
        for field in pq.read_schema(path):
            try:
                out[table][field.name] = parse_type(arrow_type_text(field.type))
            except ValueError:
                continue
    return out
