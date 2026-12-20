#!/usr/bin/env python3
"""Read the ClickBench file once, and write the sizes of its row groups: `clickbench.sf10.sizes.tsv`.

It needs `testdata/clickbench.sf10/hits.parquet`, the file that the recorded runs read. Then it
compares the sizes with every recorded scan, and fails when one is wrong. Run it as
`scripts/build-test.sh -- python3 scripts/fused_plan/measure_sizes.py`.
"""

import sys

import pyarrow as pa
import pyarrow.compute as pc
import pyarrow.parquet as pq

import trees
from sizes import Column, render
from widths import Widths

FILE = trees.REPO / "testdata" / "clickbench.sf10" / "hits.parquet"
COMMENT = """\
# The sizes of testdata/clickbench.sf10/hits.parquet as libcudf holds it, from measure_sizes.py.
# rows: the rows of each row group. Then per column: its name, the bytes of a row, and 1 if it can be
# null, which takes one more bit per row. A string column has the bytes of its strings per row group.
"""
LARGEST_ERROR = 1e-6


def measure(path):
    """The rows per row group, and the columns. One row group is in memory at a time."""
    file = pq.ParquetFile(path)
    schema = file.schema_arrow
    strings = [f.name for f in schema if pa.types.is_string(f.type)]
    rows, text = [], {name: [] for name in strings}
    for group in range(file.num_row_groups):
        rows.append(file.metadata.row_group(group).num_rows)
        batch = file.read_row_group(group, columns=strings)
        for name in strings:
            text[name].append(pc.sum(pc.binary_length(batch[name])).as_py() or 0)
    # A string has an offset of 4 bytes.
    return rows, {f.name: Column(4 if f.name in text else f.type.bit_width // 8, f.nullable,
                                 tuple(text.get(f.name, ()))) for f in schema}


def run(path=FILE):
    pa.set_cpu_count(4)
    trees.SIZES["clickbench"].write_text(render(*measure(path), COMMENT))
    trees.measured.cache_clear()
    scans = [s for q in trees.recorded_queries("clickbench").values() for s in q.scans]
    error, query, _ = Widths(scans, measured=trees.measured("clickbench")).largest_error()
    print(f"wrote {trees.SIZES['clickbench']}\nthe largest error over {len(scans)} scans is "
          f"{100 * error:.7f}%, in {query}")
    return int(error > LARGEST_ERROR)


if __name__ == "__main__":
    sys.exit(run())
