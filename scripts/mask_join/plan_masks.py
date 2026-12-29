"""The mask filters of the fused plans, with the node that reads each. Also the part of its rows
that each mask filter passed in the executor's run.

A plan is `llm-wiki/artifacts/fused-plan/<ds>.txt`. Its lines (`scan`, `held`, `replay`, `drain`,
`finish`) list the nodes that rows pass, from the source up, with the sink in `as=`. The run is
the executor's comparison, `llm-wiki/artifacts/fused-exec/<ds>.txt`. Both name a filter by its
query and node.
"""

import re
from dataclasses import dataclass

_LINE = re.compile(r"  (?:scan|held|replay|drain|finish) (q\d+)\b")
_NODE = re.compile(r"   (Gpu\w+) node=(\d+) ")
_FILTER = re.compile(r"\s+(\d+) GpuFilter .* read=(\d+) .*hidden=(\d+) .*passed=")
#: The end of a line past a mask. The fused-plan script writes a mask only for a hash join or an
#: aggregate (`masks.py`, `reader_takes_mask`), so a state there is an aggregate. Held rows stop
#: in front of the join whose build is not complete (`stops=<node>`).
_SINKS = {"state": "aggregate", "finish": "join", "stop": "join"}


@dataclass(frozen=True)
class Mask:
    query: str
    node: int
    reader: str  # "join" or "aggregate"
    selectivity: float


def _lines(plan_text):
    """`(query, head, nodes)` per line of the plan; `nodes` are `(kind, node, text)`."""
    out = []
    for text in plan_text.splitlines():
        head = _LINE.match(text)
        node = _NODE.match(text)
        if head:
            out.append((head[1], text, []))
        elif node:
            if not out or out[-1] is None:
                raise ValueError(f"a node outside a line of the plan: {text.strip()}")
            out[-1][2].append((node[1], int(node[2]), text))
        elif out and out[-1] is not None:
            out.append(None)
    return [line for line in out if line is not None]


def readers(plan_text):
    """`{(query, node): reader}` of each mask filter: the next node past its projections, or the
    sink of its line."""
    out = {}
    for query, head, nodes in _lines(plan_text):
        for at, (kind, node, text) in enumerate(nodes):
            if kind != "GpuFilter" or " mask=yes " not in text + " ":
                continue
            if (query, node) in out:
                raise ValueError(f"{query} node {node}: a mask on two lines of the plan")
            past = [k for k, _, _ in nodes[at + 1:] if k != "GpuProject"]
            if past:
                if past[0] != "GpuHashJoin":
                    raise ValueError(f"{query} node {node}: a mask read by {past[0]}")
                out[(query, node)] = "join"
                continue
            sink = re.search(r" as=(\w+)| stops=\d+ ", head)
            sink = (sink[1] or "stop") if sink else "no node"
            if sink not in _SINKS:
                raise ValueError(f"{query} node {node}: a mask at the end of a line to `{sink}`")
            out[(query, node)] = _SINKS[sink]
    return out


def selectivities(comparison_text):
    """`{(query, node): selectivity}` of each mask filter of the run: its rows read less those
    that it hides, over the rows read."""
    out, query = {}, None
    for text in comparison_text.splitlines():
        if text.startswith("== "):
            query = text.split()[1]
            continue
        found = _FILTER.match(text)
        if found:
            read, hidden, key = int(found[2]), int(found[3]), (query, int(found[1]))
            if key in out:
                raise ValueError(f"{key[0]} node {key[1]}: a mask filter twice in the run")
            out[key] = (read - hidden) / read if read else 1.0
    return out


def masks(plan_text, comparison_text):
    """The masks of a plan with their selectivities in the run, by query number and node."""
    of_plan, of_run = readers(plan_text), selectivities(comparison_text)
    if set(of_plan) != set(of_run):
        differ = sorted(set(of_plan) ^ set(of_run), key=_order)
        raise ValueError("the plan and the run have other masks: "
                         + ", ".join(f"{q} node {n}" for q, n in differ))
    return [Mask(q, n, of_plan[(q, n)], of_run[(q, n)]) for q, n in sorted(of_plan, key=_order)]


def _order(key):
    return int(key[0][1:]), key[1]
