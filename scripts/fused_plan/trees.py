"""The recorded trees of the separate runs, and today's fused run.

A section of `tp1_single.benchmark.txt` prints one line per plan node, indented by depth. Under it
are the rows and bytes of each batch that the node gave. The first child of a join is its build
side.
"""

import pathlib
import re
from dataclasses import dataclass, field
from functools import cached_property, lru_cache

from sizes import parse

REPO = pathlib.Path(__file__).resolve().parents[2]
RESULTS = REPO / "testdata" / "benchmark-results" / "h100-80gb-hbm3"
#: The scale factor of the recorded runs of each benchmark.
SF = {"tpch": 40, "tpcds": 40, "clickbench": 10}
DATASETS = tuple(SF)
#: Queries with no section in `tp1_single`, and the mode that has one. With 4 lanes, the batches of
#: all lanes count as those of one.
OTHER_MODE = {"clickbench": {"q24": "tp4_sized"}}
#: The measured sizes of the row groups, for files where a fit is not good enough.
SIZES = {"clickbench": pathlib.Path(__file__).parent / "clickbench.sf10.sizes.tsv"}
TABLES = {"clickbench": "hits"}
SCAN = "GpuLoadParquet"

_SIZES = re.compile(r"batch_rows=(\[.*?\]\]) batch_bytes=(\[.*?\]\])")
_OPEN, _CLOSE = "([", ")]"


def split_top(text):
    """`text` at its commas outside brackets and backticks."""
    parts, nesting, quoted, start = [], 0, False, 0
    for at, c in enumerate(text):
        if c == "`":
            quoted = not quoted
        elif quoted:
            continue
        elif c in _OPEN:
            nesting += 1
        elif c in _CLOSE:
            nesting -= 1
        elif c == "," and nesting == 0:
            parts.append(text[start:at].strip())
            start = at + 1
    last = text[start:].strip()
    return parts + [last] if last else parts


@dataclass(eq=False)
class Node:
    """One plan node. `index` is its place in the query's tree, in the order of the file."""
    query: str
    kind: str
    params: str
    index: int
    depth: int
    rows: int = 0
    bytes: int = 0
    parent: "Node | None" = field(default=None, repr=False)
    children: list = field(default_factory=list, repr=False)

    @cached_property
    def fields(self):
        """The `key=value` pairs. A piece with no key belongs to the value before it, as in a
        predicate that holds a comma."""
        out, key = {}, None
        for part in split_top(self.params):
            found = re.match(r"(\w+)=(.*)", part, re.S)
            if found:
                key = found[1]
                out[key] = found[2]
            else:
                out[key] += ", " + part
        return out

    def items(self, key):
        """The elements of the list `key`; an absent key has none."""
        return split_top(self.fields.get(key, "[]")[1:-1])

    @property
    def is_scan(self):
        return self.kind == SCAN

    @property
    def is_join(self):
        return self.kind.endswith("Join")

    @cached_property
    def table(self):
        return self.fields["table"]

    @cached_property
    def columns(self):
        return tuple(item.rpartition("@")[0] for item in self.items("projections"))

    @cached_property
    def row_groups(self):
        return tuple(sorted(int(g) for g in re.findall(r"\d+", self.fields["partition_groups"])))


@dataclass(eq=False)
class Query:
    """`load_us` is the part of `device_us` that the loads take."""
    name: str
    nodes: list
    load_us: int = 0
    device_us: int = 0

    @property
    def scans(self):
        return [n for n in self.nodes if n.is_scan]


def sections(text):
    """`(name, body)` of every `== <name>` section."""
    parts = re.split(r"^== (.*)\n", text, flags=re.M)
    return list(zip(parts[1::2], parts[2::2]))


def _time(key, body):
    found = re.search(rf"^{key}=(\d+)$", body, re.M)
    return int(found[1]) if found else 0


def read_query(name, body):
    """The tree and the times of one measured section."""
    nodes, stack = [], []
    for line in body.partition("--- run ---")[0].splitlines():
        text = line.lstrip(" ")
        if not text:
            continue
        if text.startswith(("time_us=", "batch_rows=")):
            rows, sizes = _SIZES.search(text).groups()
            nodes[-1].rows = sum(int(n) for n in re.findall(r"\d+", rows))
            nodes[-1].bytes = sum(int(n) for n in re.findall(r"\d+", sizes))
            continue
        depth = (len(line) - len(text)) // 2
        kind, _, params = text.partition(":")
        node = Node(name, kind, params.strip(), len(nodes), depth)
        del stack[depth:]
        if stack:
            node.parent = stack[-1]
            node.parent.children.append(node)
        stack.append(node)
        nodes.append(node)
    return Query(name, nodes, _time("load_us", body), _time("device_us", body))


def read_queries(text):
    """Every measured section. A failed one has a status line and no tree."""
    return {name: read_query(name, body) for name, body in sections(text)
            if "\ndevice_us=" in body}


def sized_queries(path):
    """Every section of a sizes file: a recorded tree whose nodes have their rows and bytes and no
    time, such as the executor writes."""
    return {name: read_query(name, body) for name, body in sections(path.read_text())}


def sized_sf(path):
    """The scale factor that the header of a sizes file names."""
    return int(re.search(r" at sf(\d+)\b", path.read_text().partition("\n== ")[0])[1])


@dataclass(frozen=True)
class FusedRun:
    """Today's fused run of all queries: its passes per table, and the bytes and time of its loads.
    `re_reads` has the table and the reason of each scan that waited and then read alone."""
    passes: dict
    loaded: int
    load_us: int
    re_reads: tuple


def read_fused_run(text):
    """Section `all`. Its tree writes a load that several queries share once."""
    body = dict(sections(text))["all"]
    line = re.search(r"^reads=\[(.*)\]$", body, re.M)[1]
    tree = body.partition("--- tree ---\n")[2].partition("--- run ---")[0]
    loads = re.findall(rf"{SCAN}: .*\n *time_us=.*batch_bytes=(\[.*\]\])", tree)
    return FusedRun({table: int(n) for table, n in (item.split(":") for item in line.split(","))},
                    sum(int(n) for sizes in loads for n in re.findall(r"\d+", sizes)),
                    _time("load_us", body.partition("--- run ---")[2]),
                    tuple(re.findall(r"^hold .*table=(\S+) .*choice=re-read .*why=([^:]*)", body, re.M)))


@lru_cache(None)
def recorded_queries(dataset):
    """Every measured section of the dataset's separate runs, the extra TPC-H cases included."""
    folder = RESULTS / f"{dataset}.sf{SF[dataset]}"
    out = read_queries((folder / "tp1_single.benchmark.txt").read_text())
    for name, mode in OTHER_MODE.get(dataset, {}).items():
        out[name] = read_queries((folder / f"{mode}.benchmark.txt").read_text())[name]
    return out


def fused_run(dataset):
    """Today's fused run, or None for a benchmark that has none."""
    path = RESULTS / "fused" / f"{dataset}.sf{SF[dataset]}" / "tp1_single.fused.txt"
    return read_fused_run(path.read_text()) if path.exists() else None


@lru_cache(None)
def measured(dataset):
    """The tables whose sizes come from the file, by name."""
    return {TABLES[dataset]: parse(SIZES[dataset].read_text())} if dataset in SIZES else {}


def number(name):
    return int(name[1:])


def planned(dataset):
    """The benchmark's own queries, in number order."""
    return sorted((n for n in recorded_queries(dataset) if re.fullmatch(r"q\d+", n)), key=number)
