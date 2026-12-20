"""The text plan of one benchmark, written and read back.

Each line is a word and `key=value` pairs. A node line is indented below the scan or the event whose
rows pass the node. `node` is the node's place in the query's recorded tree.
"""

import re
from dataclasses import dataclass, field
from itertools import groupby

from cost import node_bytes
from memory import COLUMNS, until
from trees import SF

HEADER = """\
# One fused batch for every query of {dataset} at sf{sf}, from recorded sizes. All sizes are bytes.
# read     the columns that the pass reads in these row groups
# drop     every scan has a filter, so the pass could drop the rows that pass none. Between `least`
#          and `most` of its `rows` stay, and `bytes` is a copy of `most`
# scan     a scan whose rows go to the end of their path; `to` is the node that keeps them
# held     a scan whose rows stay in memory until a `replay`: the rows before node `stops`, or with
#          `stops=columns` the scan's own columns, in a `copy`
# copy     one copy of the columns that these held scans need
# replay, drain, finish
#          work after the pass: held rows go on, a stored result goes on, a join gives its last rows
# mask     a filter that writes one bit per row; `hides` is the rows that its reader gets and drops
# share    of a node above a union: the part of its rows that this scan or stored result brings
# peak     the largest sum of the pass, with the one query whose outputs are in it. `chunk` has the
#          copy of an applied drop too
# keeps    what the next pass finds in memory, by query
"""


def groups_text(groups):
    """Row groups as ranges: `[0-2,5]`."""
    runs = [[g for _, g in run] for _, run in groupby(enumerate(groups), lambda p: p[1] - p[0])]
    return "[" + ",".join(f"{r[0]}-{r[-1]}" if len(r) > 1 else str(r[0]) for r in runs) + "]"


def parse_groups(text):
    out = []
    for part in filter(None, text[1:-1].split(",")):
        first, _, last = part.partition("-")
        out += range(int(first), int(last or first) + 1)
    return out


def _listed(items):
    return "[" + ",".join(map(str, items)) + "]"


class _Writer:
    def __init__(self, queries, cluster):
        self.queries, self.cluster = queries, cluster
        self.given = {n: node_bytes(queries[n], cluster.masks[n]) for n in cluster.names}

    def nodes(self, name, nodes, stream):
        """The nodes that a stream passes. Under a mask a filter and the projections above it give
        a row for each row that the filter reads."""
        masks, full = self.cluster.masks[name], {}
        for mask in masks.values():
            rows = self.queries[name].nodes[mask.filter].rows + mask.hidden_rows
            full |= dict.fromkeys([mask.filter, *(i for i, _ in mask.projections)], rows)
        for n in nodes:
            line = (f"   {n.kind} node={n.index} rows={full.get(n.index, n.rows)} "
                    f"bytes={self.given[name][n.index]}")
            if n.is_join:
                line += f" build={n.children[0].index}"
            if n.index in masks:
                line += f" mask=yes hides={masks[n.index].hidden_rows}"
            if stream.shares[n.index] < 1:
                line += f" share={float(stream.shares[n.index]):.4f}"
            yield line

    def scan(self, one, member, flow):
        name, n = member
        scan = flow.scans[n]
        head = (f"{name}/{n} node={scan.source.index} side={scan.side} rows={scan.source.rows} "
                f"bytes={scan.source.bytes}")
        if member in one.held:
            point = one.points[member]
            stop = ("columns" if point.passed == COLUMNS
                    else scan.builds[point.passed].node.parent.index)
            nodes = until(scan, point.passed)
            yield f"  held {head} stops={stop} kept_rows={point.rows} kept_bytes={point.bytes}"
        else:
            nodes = scan.nodes
            yield f"  scan {head} to={scan.sink.node.index} as={scan.sink.kind}"
        yield from self.nodes(name, nodes, scan)

    def event(self, name, event, flow):
        if event.kind == "finish":
            node = event.stored.node
            yield f"  finish {name} node={node.index} rows={node.rows} bytes={node.bytes}"
            return
        stream = event.stream
        source = f"{name}/{stream.number}" if event.kind == "replay" else name
        yield (f"  {event.kind} {source} node={stream.source.index} to={stream.sink.node.index} "
               f"as={stream.sink.kind}")
        yield from self.nodes(name, event.nodes, stream)


def _pass(writer, flows, number, one, kept):
    yield (f" pass {number} table={one.table} loaded={one.read.bytes} groups={one.read.groups} "
           f"chunks={len(one.read.chunks)} feeds={len(one.fed)} holds={len(one.held)}")
    for columns, groups in one.read.runs:
        yield f"  read groups={groups_text(groups)} columns={_listed(sorted(columns))}"
    if one.drop:
        yield (f"  drop applied={'yes' if one.drop.applied else 'no'} rows={one.drop.rows} "
               f"most={one.drop.most} least={one.drop.least} bytes={one.drop.bytes}")
    for member in one.members:
        yield from writer.scan(one, member, flows[member[0]])
    for hold in one.new_holds:
        if hold.shared:
            scans = [f"{q}/{n}" for q, n in one.members if (q, n) in hold.members]
            yield f"  copy scans={_listed(scans)} bytes={hold.bytes}"
    for name, step in one.steps.items():
        for event in step.events:
            yield from writer.event(name, event, flows[name])
    p = one.parts
    yield (f"  peak total={p.total} stored={p.stored} held={p.held} chunk={p.chunk} "
           f"outputs={p.outputs} query={p.query} at={'after' if p.after_pass else 'pass'}")
    yield (f"  keeps stored={sum(kept.values())} held={sum(h.bytes for h in one.state.holds)} "
           f"queries={_listed(f'{q}:{b}' for q, b in kept.items() if b)}")


def render(dataset, queries, plan, chunk_bytes):
    lines = [HEADER.format(dataset=dataset, sf=SF).rstrip("\n"),
             f"batch dataset={dataset} budget={plan.budget} chunk={chunk_bytes} "
             f"clusters={len(plan.clusters)} loaded={plan.loaded} unfit={_listed(plan.unfit)}"]
    for i, cluster in enumerate(plan.clusters, 1):
        lines.append(f"cluster {i} passes={len(cluster.passes)} loaded={cluster.loaded} "
                     f"peak={cluster.peak} queries={_listed(cluster.names)}")
        writer = _Writer(queries, cluster)
        for number, one in enumerate(cluster.passes, 1):
            lines += _pass(writer, cluster.flows, number, one, cluster.kept(one.state))
    return "\n".join(lines) + "\n"


@dataclass
class ParsedNode:
    kind: str
    node: int
    rows: int
    bytes: int
    hides: int | None
    share: str


@dataclass
class ParsedScan:
    query: str
    scan: int
    values: dict
    nodes: list = field(default_factory=list)

    @property
    def held(self):
        return "stops" in self.values


@dataclass
class ParsedEvent:
    kind: str
    query: str
    scan: int | None
    values: dict
    nodes: list = field(default_factory=list)


@dataclass
class ParsedPass:
    table: str
    values: dict
    reads: list = field(default_factory=list)    # (row groups, columns)
    scans: list = field(default_factory=list)
    copies: list = field(default_factory=list)   # (scans, bytes)
    events: list = field(default_factory=list)
    drop: dict = field(default_factory=dict)
    peak: dict = field(default_factory=dict)
    keeps: dict = field(default_factory=dict)


@dataclass
class ParsedCluster:
    queries: list
    loaded: int
    peak: int
    passes: list = field(default_factory=list)


@dataclass
class ParsedPlan:
    dataset: str
    budget: int
    chunk: int
    unfit: list
    clusters: list = field(default_factory=list)


def _values(words):
    out = {}
    for word in words:
        key, _, value = word.partition("=")
        out[key] = int(value) if re.fullmatch(r"\d+", value) else value
    return out


def _items(text):
    return [item for item in text[1:-1].split(",") if item]


def _member(text):
    query, _, scan = text.partition("/")
    return query, int(scan) if scan else None


def parse(text):
    plan = one = owner = None
    for line in text.splitlines():
        if line.startswith("#"):
            continue
        word, *rest = line.split()
        if word == "batch":
            v = _values(rest)
            plan = ParsedPlan(v["dataset"], v["budget"], v["chunk"], _items(v["unfit"]))
        elif word == "cluster":
            v = _values(rest[1:])
            plan.clusters.append(ParsedCluster(_items(v["queries"]), v["loaded"], v["peak"]))
        elif word == "pass":
            v = _values(rest[1:])
            one = ParsedPass(v["table"], v)
            plan.clusters[-1].passes.append(one)
        elif word == "read":
            v = _values(rest)
            one.reads.append((parse_groups(str(v["groups"])), _items(v["columns"])))
        elif word in ("scan", "held"):
            owner = ParsedScan(*_member(rest[0]), _values(rest[1:]))
            one.scans.append(owner)
        elif word == "copy":
            v = _values(rest)
            one.copies.append(([_member(s) for s in _items(v["scans"])], v["bytes"]))
        elif word in ("replay", "drain", "finish"):
            owner = ParsedEvent(word, *_member(rest[0]), _values(rest[1:]))
            one.events.append(owner)
        elif word == "drop":
            one.drop = _values(rest)
        elif word == "peak":
            one.peak = _values(rest)
        elif word == "keeps":
            one.keeps = _values(rest)
        else:
            v = _values(rest)
            owner.nodes.append(ParsedNode(word, v["node"], v["rows"], v["bytes"], v.get("hides"),
                                          v.get("share", "1.0000")))
    return plan
