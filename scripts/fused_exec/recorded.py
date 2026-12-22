"""The recorded trees of the separate runs, read as the engine's plan text.

The measurement lines of a section are removed, and a section with no `device_us=` is left out, as
`trees.py` does. The executor's sizes file has no time, and reads with all its sections. A node is named by its place in the tree in pre-order. `trees.py` reads the same
sections for the rows and bytes of each node and for the cut into streams (`flow.py`).
"""

import re
from dataclasses import dataclass

import trees
from scripts.exec_model.plans.engine_plan import parse_plans


@dataclass
class Recorded:
    """`nodes` are in pre-order, and `rows` and `bytes` are those of the recording, by node. `lines`
    are the node lines of the tree as recorded. `batches` has the rows of each recorded batch of
    each node, its lanes one after the other."""
    name: str
    root: object
    nodes: list
    rows: list
    bytes: list
    flow_query: object
    lines: list
    batches: list


def preorder(root):
    out, todo = [], [root]
    while todo:
        node = todo.pop()
        out.append(node)
        todo.extend(reversed(node.children))
    return out


def read_recorded(text, timed=True):
    """Every timed section of a `*.benchmark.txt` text. With `timed` false, every section, as of
    the executor's sizes file."""
    sized = (trees.read_queries(text) if timed else
             {name: trees.read_query(name, body) for name, body in trees.sections(text)})
    out = {}
    for name, body in trees.sections(text):
        if name not in sized:
            continue
        lines = body.partition("--- run ---")[0].splitlines()
        tree = [line for line in lines
                if line.strip() and not line.lstrip().startswith(("time_us=", "batch_rows="))]
        batches = [_batch_rows(line) for line in lines if "batch_rows=" in line]
        root = parse_plans(f"== {name}\n" + "\n".join(tree) + "\n", name)[name]
        query = sized[name]
        out[name] = Recorded(name, root, preorder(root), [n.rows for n in query.nodes],
                             [n.bytes for n in query.nodes], query, tree, batches)
    return out


def _batch_rows(line):
    return [int(n) for n in re.findall(r"\d+", re.search(r"batch_rows=(\[\[.*?\]\])", line)[1])]


def recorded(dataset, results=trees.RESULTS):
    """The planned queries of a benchmark, a query of another mode from that mode's file."""
    folder = results / f"{dataset}.sf{trees.SF[dataset]}"
    out = read_recorded((folder / "tp1_single.benchmark.txt").read_text())
    for name, mode in trees.OTHER_MODE.get(dataset, {}).items():
        out[name] = read_recorded((folder / f"{mode}.benchmark.txt").read_text())[name]
    return out
