"""The committed sf40 inputs of the batch-loading report, read into plain objects.

The trailers, the fused blocks, the case list and the DuckDB results go through the readers of
`scripts/calibration/batching_report.py`, which owns their formats. This module adds the timed
tree: one `Node` per printed plan node. A fused tree prints a shared read once, as `@k <node>`,
and each later reader of it as a bare `@k`, which is no node.
"""

import os
import pathlib
import re
import sys
from dataclasses import dataclass, field

REPO = pathlib.Path(__file__).resolve().parents[3]
sys.path.insert(0, str(REPO / "scripts" / "calibration"))

import batching_report  # noqa: E402
import device_cases  # noqa: E402
import record  # noqa: E402

TESTDATA = REPO / "testdata"
DEVICE = TESTDATA / "benchmark-results" / batching_report.DEVICE
PROFILES = TESTDATA / "calibration" / batching_report.DEVICE
DATASETS = batching_report.DATASETS
TITLES = batching_report.TITLES
MODE = batching_report.MODE
PROFILE_MODE = batching_report.LOADS_MODE
READ = "GpuLoadParquet"
POOL_BYTES = 69 << 30  # BENCH_POOL_BYTES, test_support/corpus_benchmark.rs


def duckdb_extension_sql():
    """DuckDB's tpch and tpcds extensions come from the build image's pinned copies when it names
    them, as `testdata/generate_testdata.sh` does; otherwise from DuckDB's default directory."""
    folder = os.environ.get("PEACOCK_DUCKDB_EXTENSION_DIR")
    return f"SET extension_directory='{folder}'" if folder else ""


_TIMING = re.compile(r"total_us=(\d+) batch_rows=(\[.*?\]) batch_bytes=(\[.*?\])")
_SHARED = re.compile(r"@(\d+) (.*)")
_ORDINAL = re.compile(r"(\w+)@(\d+)")


@dataclass
class Node:
    op: str
    params: str
    depth: int
    root: int
    shared: int | None
    total_us: int = 0
    rows: int = 0
    bytes: int = 0
    parent: "Node | None" = field(default=None, repr=False, compare=False)
    children: list = field(default_factory=list, repr=False, compare=False)
    readers: list = field(default_factory=list, repr=False, compare=False)

    @property
    def is_read(self):
        return self.op == READ

    @property
    def table(self):
        return re.search(r"table=(\w+)", self.params)[1]

    def _projection(self):
        found = re.search(r"projections=\[(.*?)\]", self.params)
        return _ORDINAL.findall(found[1]) if found else []

    @property
    def columns(self):
        """The ordinals of the projected columns in the file's schema."""
        return tuple(int(ordinal) for _, ordinal in self._projection())

    @property
    def column_names(self):
        return tuple(name for name, _ in self._projection())

    @property
    def row_groups(self):
        """The surviving row groups, over every lane."""
        found = re.search(r"partition_groups=(\[\[\[.*?\]\]\])", self.params)
        return tuple(int(g) for g in re.findall(r"\d+", found[1])) if found else ()


@dataclass
class Timed:
    """One timed tree and its `--- run ---` trailer."""
    nodes: list
    run: dict


@dataclass
class Batch(Timed):
    """One measured fused batch: the tree, the trailer, and the `--- batch ---` keys."""
    queries: list
    batch: dict
    pipeline: dict
    merge_saved_us: int


def tree(lines):
    """The nodes of a printed timed tree, in pre-order. A node's `parent` is its first reader;
    a shared read lists every reader in `readers`."""
    nodes, root, stack, named = [], 0, [], {}
    for line in lines:
        text = line.lstrip(" ")
        if not text:
            continue
        depth = (len(line) - len(text)) // 2
        if text.startswith("root "):
            root, stack = int(text[5:].rstrip(":")), []
        elif text.startswith("time_us="):
            timing = _TIMING.search(text)
            node = nodes[-1]
            node.total_us = int(timing[1])
            node.rows = sum(int(n) for n in re.findall(r"\d+", timing[2]))
            node.bytes = sum(int(n) for n in re.findall(r"\d+", timing[3]))
        else:
            while stack and stack[-1].depth >= depth:
                stack.pop()
            parent = stack[-1] if stack else None
            if re.fullmatch(r"@\d+", text):
                node = named[int(text[1:])]
            else:
                shared = _SHARED.fullmatch(text)
                body = shared[2] if shared else text
                op, _, params = body.partition(":")
                node = Node(op.strip(), params, depth, root, int(shared[1]) if shared else None,
                            parent=parent)
                if shared:
                    named[node.shared] = node
                nodes.append(node)
                stack.append(node)
            if parent is not None:
                parent.children.append(node)
                node.readers.append(parent)
    return nodes


def cases():
    return device_cases.rows(DEVICE / "cases.csv")


def counted(dataset):
    """The batch set of `dataset`, in list order (query-fuser's `batch_set`)."""
    return batching_report.counted(cases(), dataset)


def unfused(dataset):
    """Every timed section of the unfused tp1_single tree, by name."""
    path = DEVICE / f"{dataset}.sf{batching_report.SF}" / f"{MODE}.benchmark.txt"
    out = {}
    for name, body in batching_report.sections(path.read_text()):
        run = batching_report.trailer(body)
        if run is not None:
            lines = body.splitlines()
            out[name] = Timed(tree(lines[:lines.index("--- run ---")]), run)
    return out


def fused(dataset):
    """Every measured fused batch, by name (first3, first10, first20, all)."""
    path = DEVICE / "fused" / f"{dataset}.sf{batching_report.SF}" / f"{MODE}.fused.txt"
    out = {}
    for name, body in batching_report.sections(path.read_text()):
        read = batching_report.fused_batch(body)
        if "run" not in read:
            continue
        lines = body.splitlines()
        nodes = tree(lines[lines.index("--- tree ---") + 1:lines.index("--- run ---")])
        out[name] = Batch(nodes, read["run"], read["queries"], read["batch"], read["pipeline"],
                          read["merge"]["saved_us"])
    return out


def duckdb(dataset):
    """`(preamble, rows by query)` of DuckDB's sf40 results on 128 cores."""
    path = (TESTDATA / "benchmark-results" / batching_report.DUCKDB_TREE
            / f"{dataset}.sf{batching_report.SF}" / "duckdb.tsv")
    return batching_report.duckdb(path.read_text())


def profile(dataset, name, batch=None):
    """The tp1-single rows of an Nsight profile: `loads.tsv`, `calls.tsv` or `hbm.tsv`, or a
    fused batch's `<batch>.loads.tsv` when `batch` is given."""
    folder = PROFILES / ("fused" if batch else "") / f"{dataset}.sf{batching_report.SF}"
    rows = record.read_tsv(folder / (f"{batch}.{name}.tsv" if batch else f"{name}.tsv"))
    return [row for row in rows if row["mode"] == PROFILE_MODE]


def ms(us):
    return int(us) / 1e3
