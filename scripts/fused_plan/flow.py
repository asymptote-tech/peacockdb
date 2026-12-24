"""A recorded tree cut into streams and stored results.

A **stream** takes the rows of a scan or of a stored result up the tree, batch by batch, until a
node keeps them. A **stored result** is what that node keeps. It is a build side, an aggregate state,
or the rows that a join gives only after its last probe row. A later stream takes it on, so a build
side above it need not be complete before. The copy that a coalesce makes of its batches is not
counted. The trees name the build side first, so a stream reads a join's second child.
"""

from dataclasses import dataclass, field
from fractions import Fraction
from functools import cached_property

from join_session import build_bytes
from trees import Node

#: Nodes that give nothing until their input ends, and so keep what they were given.
KEEPERS = frozenset({"GpuAggregate", "GpuAggregateBatches", "GpuCoalesceAllBatches",
                     "GpuAccumulateBatchesAndSort", "GpuMergeSortedPartitions"})
#: Nodes that hand batches on without a copy. Their weight in `testdata/cost_model.conf` is 0.
COPY_NOTHING = frozenset({"GpuUnion", "GpuMergePartitions", "GpuInterleave", "GpuHoldBuffer"})
#: Joins that give build rows alone, so only after the last probe row.
FINISH_ONLY = frozenset({"LeftSemi", "LeftAnti", "LeftMark"})


def is_build(node):
    """True for the build side of a join."""
    return node.parent is not None and node.parent.is_join and node.parent.children[0] is node


@dataclass(eq=False)
class Stored:
    """`kind` is `build`, `state`, `finish` (the rows of a finish-only join) or `answer`. An answer
    is on the host and takes no device memory. `reader` is the stream that takes the rows on; a
    build has the streams that probe it instead, in `probes`."""
    node: Node
    kind: str
    bytes: int
    #: The scans under the node, set when the whole tree is cut.
    scans: frozenset = frozenset()
    feeders: list = field(default_factory=list)
    reader: "Stream | None" = None
    probes: list = field(default_factory=list)


@dataclass(eq=False)
class Stream:
    """`nodes` are the nodes that the rows pass, from the source up, the source and the sink left
    out. `builds` are the build sides on the path, in the same order."""
    source: Node
    number: int | None          # of a scan, within its query
    nodes: list
    builds: list
    sink: Stored
    start: Stored | None = None    # the stored result that a stream not from a scan reads

    @cached_property
    def needs(self):
        """The scans that must end before every build on the path is complete."""
        return frozenset().union(*(b.scans for b in self.builds))

    @cached_property
    def shares(self):
        """Per node of the path, the share of its rows that came with this stream. It is 1 up to
        the first union, and above that the rows of the branch over the rows of the union."""
        out, share, below = {}, Fraction(1), self.source
        for node in self.nodes:
            if node.kind == "GpuUnion":
                share *= Fraction(below.rows, node.rows) if node.rows else 0
            out[node.index], below = share, node
        return out

    def made(self, nodes):
        """The new bytes that `nodes` of the path make from the rows of this stream."""
        return round(sum(n.bytes * self.shares[n.index] for n in nodes if n.kind not in COPY_NOTHING))

    def last_copy(self, nodes):
        """`(rows, bytes)` of this stream after `nodes`, which are the first ones of its path."""
        copies = [n for n in nodes if n.kind not in COPY_NOTHING]
        if not copies:
            return self.source.rows, self.source.bytes
        last, share = copies[-1], self.shares[copies[-1].index]
        return round(last.rows * share), round(last.bytes * share)

    @property
    def side(self):
        """Where the rows of a scan arrive first: `probe`, `aggregate`, `build` or `other`."""
        if self.builds:
            return "probe"
        return {"GpuAggregate": "aggregate"}.get(self.sink.node.kind,
                                                 "build" if self.sink.kind == "build" else "other")


class Flow:
    def __init__(self, query):
        self.query = query
        self.stored, self.streams = [], []
        self._at = {}
        self._numbers = {s.index: i for i, s in enumerate(query.scans)}
        self._builds = {}
        for node in query.scans:
            self._stream(node, self._numbers[node.index])
        # A stream that ends at a keeper starts the next one, up to the root.
        for kept in self.stored:
            if kept.kind in ("state", "finish"):
                kept.reader = self._stream(kept.node, None)
                kept.reader.start = kept
        for stream in self.streams:
            stream.builds = [self._at[j.children[0].index] for j in stream.builds]
            for build in stream.builds:
                build.probes.append(stream)
        for kept in self.stored:
            kept.scans = frozenset(self._numbers[i] for i in _scans_under(kept.node))
        self.scans = self.streams[:len(query.scans)]

    def _stream(self, source, number):
        nodes, joins, node = [], [], source
        while True:
            parent = node.parent
            if is_build(node):
                kept = self._keep(node, "build")
                break
            if parent is None or parent.kind == "GpuUnload":
                kept = self._keep(parent or node, "answer")
                break
            if parent.is_join:
                joins.append(parent)
                if parent.fields.get("join_type") in FINISH_ONLY:
                    if is_build(parent):
                        raise ValueError(f"{parent.query}: a finish-only join is a build side itself")
                    kept = self._keep(parent, "finish")
                    break
            elif parent.kind in KEEPERS:
                kept = self._keep(parent, "build" if is_build(parent) else "state")
                break
            nodes.append(parent)
            node = parent
        stream = Stream(source, number, nodes, joins, kept)
        kept.feeders.append(stream)
        self.streams.append(stream)
        return stream

    def _keep(self, node, kind):
        if node.index not in self._at:
            size = build_bytes(node.parent) if kind == "build" else node.bytes
            kept = Stored(node, kind, 0 if kind == "answer" else size)
            self._at[node.index] = kept
            self.stored.append(kept)
        return self._at[node.index]


def _scans_under(node):
    found, todo = [], [node]
    while todo:
        n = todo.pop()
        todo += n.children
        if n.is_scan:
            found.append(n.index)
    return found
