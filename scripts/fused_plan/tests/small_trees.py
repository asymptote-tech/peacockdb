"""Small trees for the tests, in the recorded format.

A tree here is written with its sizes at the end of each node line, `<node> | <rows> <bytes>`.
`query` turns it into the text of a recorded section and reads it with `trees.py`.
"""

import pathlib
import sys

SCRIPTS = pathlib.Path(__file__).resolve().parents[2]
sys.path.insert(0, str(SCRIPTS / "calibration" / "tests"))
sys.path.insert(0, str(SCRIPTS / "fused_plan"))

import trees  # noqa: E402

#: The rows of a row group in the small trees.
GROUP = 100


def recorded(text):
    """The body of a recorded section for `text`."""
    out = []
    for line in text.strip("\n").splitlines():
        node, _, sizes = line.rpartition(" | ")
        rows, size = sizes.split()
        indent = " " * (len(node) - len(node.lstrip()) + 2)
        out += [node, f"{indent}time_us=[[1]] total_us=1 batch_rows=[[{rows}]] batch_bytes=[[{size}]]"]
    return "\n".join(out) + "\n--- run ---\nrun_us=1\ndevice_us=1\n"


def query(name, text):
    return trees.read_query(name, recorded(text))


def scan(table, columns, groups=1, width=8, depth=0):
    """A `GpuLoadParquet` line over `groups` row groups, each column `width` bytes a row."""
    projections = ", ".join(f"{c}@{i}" for i, c in enumerate(columns))
    ids = ",".join(str(g) for g in range(groups))
    rows = groups * GROUP
    return (f"{'  ' * depth}GpuLoadParquet: table={table}, projections=[{projections}], "
            f"partition_groups=[[[{ids}]]], lanes=1, batches=multiple "
            f"| {rows} {rows * width * len(columns)}")
