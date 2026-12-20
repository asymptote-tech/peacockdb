"""The checker of a text plan. It walks the passes in order and works out again, from the recorded
trees, what each pass may feed, reads, masks and keeps. It shares no rule with the planner: only the
trees, the columns, the widths, the weights and the bytes of a join's session. It also
takes `DROP_BELOW`, the share of rows below which an early drop applies.
"""

from collections import Counter
from fractions import Fraction

from columns import NOT_NULL, output_columns
from cost import weights
from drop import DROP_BELOW
from join_session import build_bytes
from text import parse

ENDS_AT_LAST_ROW = {"LeftSemi", "LeftAnti", "LeftMark"}
COLLECTS = {"GpuAggregate", "GpuAggregateBatches", "GpuCoalesceAllBatches",
            "GpuAccumulateBatchesAndSort", "GpuMergeSortedPartitions", "GpuUnload"}
#: Whether the probe side of a hash join can have a mask. A Right, a RightAnti and a Full join give
#: the probe rows that match nothing, and would give the hidden ones too.
MASK_JOINS = {"Inner": True, "LeftSemi": True, "LeftAnti": True, "Left": True, "LeftMark": True,
              "RightSemi": True, "Right": False, "RightAnti": False, "Full": False}


def _collects(node):
    return node.kind in COLLECTS or (node.is_join
                                     and node.fields.get("join_type") in ENDS_AT_LAST_ROW)


def _is_build_side(node):
    return node.parent is not None and node.parent.is_join and node.parent.children[0] is node


def _inputs(node):
    """The children whose rows flow through `node`."""
    return node.children[1:] if node.is_join else node.children


def _route(node):
    """The nodes that the rows of `node` pass, and the node that keeps them in the end."""
    passed = []
    while not _is_build_side(node) and node.parent is not None:
        node = node.parent
        if _collects(node):
            return passed, node
        passed.append(node)
    return passed, node


def _part(node, source):
    """The share of the rows of `node` that came from `source`: one branch of each union between."""
    part = Fraction(1)
    while source is not node and source.parent:
        if source.parent.kind == "GpuUnion":
            part *= Fraction(source.rows, source.parent.rows or 1)
        source = source.parent
    return part


def _copies_rows(node):
    """False for a node that hands its batches on, so that it makes no bytes."""
    return weights()[node.kind] > 0


class _Query:
    """How far the rows of one query have come. A source is a scan, or a node that keeps rows."""

    def __init__(self, query):
        self.nodes, self.name = query.nodes, query.name
        self.scans = query.scans
        self.number = {s.index: i for i, s in enumerate(self.scans)}
        self.gone = set()       # sources whose rows have all gone to the end of their route
        self.through = {}       # per node, the sources whose rows have all passed it
        self.given = set()      # joins that have given their rows after the last probe row
        self.fed = Counter()

    def sources(self, node):
        if node.is_scan or _collects(node):
            return {node.index}
        return set().union(*(self.sources(c) for c in _inputs(node)))

    def is_complete(self, node):
        """True when no more rows of `node` can come."""
        if node.is_scan:
            return node.index in self.gone
        if _collects(node):
            return all(i in self.through.get(node.index, ())
                       for c in _inputs(node) for i in self.sources(c))
        return self.sources(node) <= self.through.get(node.index, set())

    def kept(self, arriving=()):
        """Bytes per node whose rows are in memory. `arriving` are sources on their way now."""
        out = {}
        for source in self.gone | set(arriving):
            end = _route(self.nodes[source])[1]
            if end.kind == "GpuUnload" or end.parent is None:
                continue
            if _is_build_side(end):
                if not self._is_read(end.parent):
                    out[end.index] = build_bytes(end.parent)
            elif end.is_join:
                if end.index in self.given and end.index not in self.gone:
                    out[end.index] = end.bytes
            elif end.index not in self.gone:
                out[end.index] = end.bytes
        return sum(out.values())

    def _is_read(self, join):
        if join.index not in self.given and join.fields.get("join_type") in ENDS_AT_LAST_ROW:
            return False
        return self.sources(join.children[1]) <= self.through.get(join.index, set())

    def move(self, source, nodes):
        for node in nodes:
            self.through.setdefault(node.index, set()).add(source)


class _Checker:
    def __init__(self, plan, queries, widths):
        self.plan, self.queries, self.widths = plan, queries, widths
        self.found = []

    def say(self, text):
        self.found.append(text)

    def run(self):
        home = Counter(q for c in self.plan.clusters for q in c.queries) + Counter(self.plan.unfit)
        for name in {*self.queries, *home}:
            if home[name] != 1 or name not in self.queries:
                self.say(f"{name} is in {home[name]} clusters")
        for number, cluster in enumerate(self.plan.clusters, 1):
            self._cluster(f"cluster {number}", cluster)
        return self.found

    def _cluster(self, where, cluster):
        self.states = {n: _Query(self.queries[n]) for n in cluster.queries}
        self.held = {}      # (query, scan) -> (bytes, in the copy of which pass, or None)
        self.copies = {}    # pass -> the scans of its copy
        peaks, loaded = [], 0
        for number, one in enumerate(cluster.passes, 1):
            at = f"{where} pass {number}"
            if any(s.query not in self.states for s in one.scans):
                self.say(f"{at} feeds a query of another cluster")
                return
            peaks.append(self._pass(at, number, one))
            loaded += self._loaded(one)
        for name, state in self.states.items():
            for i, scan in enumerate(state.scans):
                if not state.fed[i]:
                    self.say(f"{name}/{i} is not fed")
                elif scan.index not in state.gone:
                    self.say(f"{name}/{i} is held and never goes on")
        if loaded != cluster.loaded:
            self.say(f"{where}: loaded={cluster.loaded}, and its passes read {loaded}")
        if max(peaks) != cluster.peak:
            self.say(f"{where}: the peak is {max(peaks)}, not {cluster.peak}")
        if max(peaks) > self.plan.budget:
            self.say(f"{where}: the peak {max(peaks)} is over the budget {self.plan.budget}")

    # One pass.

    def _pass(self, at, number, one):
        arriving, outputs = {}, {}
        most = one.drop["most"] if one.drop.get("applied") == "yes" else None
        for s in one.scans:
            state = self.states[s.query]
            state.fed[s.scan] += 1
            if state.fed[s.scan] > 1:
                self.say(f"{s.query}/{s.scan} is fed twice")
            if state.scans[s.scan].table != one.table:
                self.say(f"{at}: {s.query}/{s.scan} reads another table than {one.table}")
            (self._held_scan if s.held else self._fed_scan)(at, s, most)
            outputs[s.query, s.scan] = self._made(s.query, s.nodes, state.scans[s.scan])
            if not s.held:
                arriving.setdefault(s.query, []).append(state.scans[s.scan].index)
        self._copies(at, number, one)
        self._reads(at, one)
        self._drop(at, one)
        held = self._held_bytes()
        during = sum(q.kept(arriving.get(n, ())) for n, q in self.states.items())
        total = during + held + self._chunk(one, outputs)
        for s in one.scans:
            state, scan = self.states[s.query], self.states[s.query].scans[s.scan]
            state.move(scan.index, [state.nodes[n.node] for n in s.nodes])
            if not s.held:
                self._end(state, scan)
        for event in one.events:
            total = max(total, held + self._event(at, event))
        self.held = {m: h for m, h in self.held.items()
                     if self.states[m[0]].scans[m[1]].index not in self.states[m[0]].gone}
        if total != one.peak["total"]:
            self.say(f"{at}: the peak is {total}, not {one.peak['total']}")
        return total

    @staticmethod
    def _end(state, source):
        """All rows of `source` have come to the node that keeps them."""
        state.gone.add(source.index)
        state.move(source.index, [_route(source)[1]])

    def _ready(self, at, label, state, nodes):
        """Every join in `nodes` finds its build side complete."""
        for node in nodes:
            if node.is_join and not state.is_complete(node.children[0]):
                self.say(f"{at}: {label} comes to join {node.index}, and its build side is not complete")

    def _fed_scan(self, at, s, most):
        state, label = self.states[s.query], f"{s.query}/{s.scan}"
        scan = state.scans[s.scan]
        passed, end = _route(scan)
        self._ready(at, label, state, [*passed, end])
        self._nodes(at, s.query, scan, s.nodes, passed, most=most)
        if s.values["to"] != end.index:
            self.say(f"{at}: {label} ends at {end.index}, not {s.values['to']}")

    def _held_scan(self, at, s, most):
        """Own rows stop below the first join on the route whose build side is not complete."""
        state, label = self.states[s.query], f"{s.query}/{s.scan}"
        scan, stop = state.scans[s.scan], s.values["stops"]
        passed, end = _route(scan)
        joins = [n for n in (*passed, end) if n.is_join and not _is_build_side(n)
                 or n is end and n.is_join and n.fields.get("join_type") in ENDS_AT_LAST_ROW]
        waits = next((j for j in joins if not state.is_complete(j.children[0])), None)
        if waits is None:
            self.say(f"{at}: {label} is held and waits for no build side")
            return
        before = passed[:passed.index(waits)] if waits in passed else passed
        if stop == "columns":
            last, moved = scan, []
            if any(n.kind == "GpuFilter" for n in before):
                self.say(f"{at}: {label} holds its columns, and has a filter")
        else:
            last, moved = [scan, *filter(_copies_rows, before)][-1], before
            if stop != waits.index:
                self.say(f"{at}: {label} stops at {stop}, and waits for join {waits.index}")
        self._nodes(at, s.query, scan, s.nodes, moved, waits.index, most)
        part = _part(last, scan)
        kept = round(last.rows * part), round(last.bytes * part)
        if (s.values["kept_rows"], s.values["kept_bytes"]) != kept:
            self.say(f"{at}: the kept rows of {label} are {kept[0]} and {kept[1]} bytes")
        self.held[s.query, s.scan] = kept[1], stop == "columns"

    def _event(self, at, event):
        """The bytes of one piece of work after a pass: all that is kept, and what it makes."""
        state = self.states[event.query]
        others = sum(q.kept() for q in self.states.values() if q is not state)
        source = state.nodes[event.values["node"]]
        label, share = f"{event.query} {event.kind} {source.index}", 1.0
        if event.kind == "finish":
            if not state.is_complete(source) or source.index in state.given:
                self.say(f"{at}: {label} comes before the last probe row, or again")
            total = others + state.kept() + source.bytes
            state.given.add(source.index)
            return total
        passed, end = _route(source)
        if event.kind == "replay":
            size, _ = self.held.get((event.query, event.scan), (None, None))
            if size is None:
                self.say(f"{at}: {label} has no held rows")
                return 0
            passed = [n for n in passed if source.index not in state.through.get(n.index, ())]
            share = min(1.0, self.plan.chunk / size) if size else 1.0
        elif source.index in state.gone or not state.is_complete(source) or (
                source.is_join and source.index not in state.given):
            self.say(f"{at}: {label} is not complete, or has gone on before")
        self._ready(at, label, state, [*passed, end])
        self._nodes(at, event.query, source, event.nodes, passed)
        made = round(self._made(event.query, event.nodes, source) * share)
        total = others + state.kept([source.index]) + made
        state.move(source.index, passed)
        self._end(state, source)
        return total

    # Nodes and masks.

    def _made(self, name, listed, source):
        """The recorded bytes that the listed nodes make from the rows of `source`. The peak counts
        no mask as a saving."""
        nodes = [self.queries[name].nodes[n.node] for n in listed]
        return round(sum(n.bytes * _part(n, source) for n in nodes if _copies_rows(n)))

    def _nodes(self, at, name, source, listed, expected, stopped_at=None, most=None):
        """The listed nodes are the route, each with its recorded size or the size of a mask. After
        an early drop, `most` rows at most come to the filter of a scan."""
        nodes = self.queries[name].nodes
        if [n.node for n in listed] != [n.index for n in expected]:
            self.say(f"{at}: {name} lists nodes {[n.node for n in listed]}, and the rows pass "
                     f"{[n.index for n in expected]}")
            return
        rows = None     # under a mask, the rows that its filter read
        for line in listed:
            node = nodes[line.node]
            size = node.rows, node.bytes
            if line.share != f"{float(_part(node, source)):.4f}":
                self.say(f"{at}: {name} node {line.node} has another share of {source.index}")
            if line.hides is not None:
                rows = node.children[0].rows
                if most is not None and node.children[0] is source:
                    rows = min(rows, most)
                size = rows, -(-rows // 8)
                self._mask(at, name, node, line, stopped_at, rows)
            elif rows is not None and node.kind == "GpuProject":
                size = rows, round(node.bytes * rows / node.rows)
            else:
                rows = None
            if line.kind != node.kind or (line.rows, line.bytes) != size:
                self.say(f"{at}: {name} node {line.node} gives {size[0]} rows and {size[1]} bytes")

    def _mask(self, at, name, node, line, stopped_at, rows):
        reader, below = node.parent, node
        while reader.kind == "GpuProject":
            reader, below = reader.parent, reader
        if reader.kind == "GpuHashJoin":
            allowed = (reader.children[1] is below and MASK_JOINS[reader.fields["join_type"]]
                       and reader.fields.get("null_equals_null") != "true"
                       and reader.index != stopped_at)
        elif reader.kind in ("GpuAggregate", "GpuAggregateBatches"):
            columns = output_columns(below)
            keys = [columns[int(k.rpartition("@")[2])] for k in reader.items("group_by")]
            allowed = ("grouping_sets" not in reader.fields
                       and all(k.base in NOT_NULL and not k.nullable for k in keys))
        else:
            allowed = False
        if not allowed:
            self.say(f"{at}: {name} node {node.index} has a mask, and its reader {reader.kind} "
                     "does not drop the hidden rows")
        if line.hides != rows - node.rows:
            self.say(f"{at}: {name} node {node.index} hides another number of rows")

    # What a pass reads, and the held rows.

    def _scans_of(self, one):
        return [self.states[s.query].scans[s.scan] for s in one.scans]

    def _reads(self, at, one):
        needed = {}
        for scan in self._scans_of(one):
            for group in scan.row_groups:
                needed.setdefault(group, set()).update(scan.columns)
        read = {g: set(columns) for groups, columns in one.reads for g in groups}
        if read != needed or sum(len(groups) for groups, _ in one.reads) != len(needed):
            self.say(f"{at}: reads other columns or row groups than the needed ones")
        if one.values["loaded"] != self._loaded(one):
            self.say(f"{at}: loaded={one.values['loaded']}, and the columns take {self._loaded(one)}")

    def _drop(self, at, one):
        """The line of an early drop is there when it is legal, with the bounds of its rows."""
        scans, sizes = self._scans_of(one), self.widths.group_rows(one.table)
        bare = [f"{s.query}/{s.scan}" for s, scan in zip(one.scans, scans)
                if self.states[s.query].nodes[scan.index - 1].kind != "GpuFilter"]
        if bare or len(scans) == 1:
            if one.drop:
                self.say(f"{at}: drops rows, and {', '.join(bare) or 'its one scan'} has no filter "
                         "to share")
            return
        outputs = [self.states[s.query].nodes[scan.index - 1].rows for s, scan in zip(one.scans, scans)]
        rows = sum(sizes[g] for groups, _ in one.reads for g in groups)
        most = sum(outputs) if sum(outputs) < rows else rows
        width = self._scale(one) * max(self.widths.bytes(one.table, c, [g]) / sizes[g]
                                       for groups, c in one.reads for g in groups if sizes[g])
        expected = {"applied": "yes" if most < rows * DROP_BELOW else "no", "rows": rows, "most": most,
                    "least": sorted(outputs)[-1], "bytes": min(self._loaded(one), round(most * width))}
        if one.drop != expected:
            self.say(f"{at}: the early drop is {expected}, not {one.drop}")

    def _loaded(self, one):
        scans = self._scans_of(one)
        if len(scans) == 1:
            return scans[0].bytes
        return round(sum(self.widths.bytes(one.table, columns, groups)
                         for groups, columns in one.reads))

    def _scale(self, one):
        """What the recorded bytes of a scan alone are over those of `widths.py`."""
        return self._loaded(one) / sum(self.widths.bytes(one.table, columns, groups)
                                       for groups, columns in one.reads)

    def _chunk(self, one, outputs):
        """The most that a chunk and the outputs of one query take."""
        scans, best = self._scans_of(one), 0
        sizes = self.widths.group_rows(one.table)
        scale = self._scale(one)
        drops = one.drop.get("applied") == "yes"
        for groups, columns in one.reads:
            chunk = []
            for group in (*groups, None):
                rows = sum(sizes[g] for g in chunk)
                if group is None or chunk and self.widths.bytes(
                        one.table, columns, [*chunk, group]) > self.plan.chunk:
                    inside, made, kept = set(chunk), Counter(), 0
                    size = round(self.widths.bytes(one.table, columns, chunk) * scale)
                    for s, scan in zip(one.scans, scans):
                        part = Fraction(sum(sizes[g] for g in inside.intersection(scan.row_groups)),
                                        scan.rows)
                        made[s.query] += outputs[s.query, s.scan] * float(part)
                        kept += scan.parent.rows * part
                    copy = min(size, round(size * kept / rows)) if drops else 0
                    best = max(best, size + copy + round(max(made.values())))
                    chunk = []
                if group is not None:
                    chunk.append(group)
        return best

    def _copies(self, at, number, one):
        in_copy = {m for members, _ in one.copies for m in members}
        columns = {(s.query, s.scan) for s in one.scans if s.values.get("stops") == "columns"}
        if in_copy != columns:
            self.say(f"{at}: the copy has other scans than those that hold their columns")
        for members, size in one.copies:
            self.copies[number] = members
            if size != self._copy_bytes(members):
                self.say(f"{at}: the copy takes {self._copy_bytes(members)} bytes, not {size}")

    def _copy_bytes(self, members):
        scans = [self.states[q].scans[n] for q, n in members]
        if len(scans) == 1:
            return scans[0].bytes
        needed = {}
        for scan in scans:
            for group in scan.row_groups:
                needed.setdefault(group, set()).update(scan.columns)
        alike = {}
        for group, columns in needed.items():
            alike.setdefault(frozenset(columns), []).append(group)
        return round(sum(self.widths.bytes(scans[0].table, c, g) for c, g in alike.items()))

    def _held_bytes(self):
        own = sum(size for size, in_copy in self.held.values() if not in_copy)
        left = ([m for m in members if m in self.held] for members in self.copies.values())
        return own + sum(self._copy_bytes(members) for members in left if members)


def problems(text, queries, widths):
    """What is wrong with the plan `text` of `queries`. A good plan gives an empty list."""
    return _Checker(parse(text), queries, widths).run()
