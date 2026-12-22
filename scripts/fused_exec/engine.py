"""The run of a fused plan: its passes in order, and the lines of each pass in order.

`flow.py` cuts each recorded tree into streams and stored results, as for the plan. A line of the
plan names a stream, and its node lines must be the nodes of that stream. Rows go up a stream batch
by batch. A stored result is complete when every stream that feeds it has ended. A complete build
side goes to its join at once. A state or the rows of a finish-only join wait for their `drain` or
`finish` line. A Left or Full join gives its unmatched build rows when the last stream that probes
it ends, before that stream's rows reach its end.
"""

import time
from collections import Counter
from dataclasses import dataclass, field

import polars as pl
import pyarrow.parquet as pq

from aggregates import Aggregate
from chunks import GROUP, chunk_groups, file_types, read_chunk  # noqa: F401 (file_types is the API)
from exprs import frame_name
from flow import Flow
from joins import BUILD_AT_END, Join
from measure import Tally
from operators import KEEPERS, Filter, Sort, Union
from passes import Tables
from schemas import derived_schemas
from text import parse
from watch import rss

#: The part of a share that a sum of shares may miss by, per line: the plan prints 4 digits.
SHARE_ROUNDING = 0.00005
GIB = 1 << 30


@dataclass
class QueryResult:
    """`answer` is `(schema, frame)`. `tallies` has a `Tally` per node, in pre-order. `brought` has
    the rows that each line brings to a node, by `(line, node)`. `states` has the `Tally` of the
    partial states that each aggregate kept, by node."""
    answer: tuple
    tallies: list
    brought: Counter
    states: dict = field(default_factory=dict)


@dataclass
class PassRun:
    cluster: int
    number: int
    table: str
    chunks: int
    seconds: float
    peak_rss: int


@dataclass
class Result:
    queries: dict = field(default_factory=dict)
    passes: list = field(default_factory=list)


def _child_slot(node, below):
    return next(at for at, c in enumerate(node.children) if c is below)


class QueryRun:
    """One query of a cluster: its operators, its streams, and what it keeps between the lines."""

    def __init__(self, recorded, types, copy=None):
        self.name = recorded.name
        self.nodes = recorded.flow_query.nodes
        self.ops = derived_schemas(recorded.root, types, copy=copy)
        self.flow = Flow(recorded.flow_query)
        self.tallies = [Tally(op.schema) for op in self.ops]
        self.brought = Counter()
        self.ended = set()
        self.held = {}
        self.collected = {}
        self.finished = {}
        self.answer = None
        self.line = None
        #: The device batch of the rows going up: a scan's stream, a drained result, or the
        #: unmatched build rows of a join.
        self.batch = None
        #: The line that brings each batch, and the lines that bring rows to each keeper.
        self.batch_lines = {}
        self.keeper_lines = {}

    # The lines of the plan.

    def feed(self, number, chunk, stops=None):
        """One chunk to scan `number`. With `stops`, its rows stop before that node, or before its
        first node with `stops="columns"`, and are held."""
        stream = self.flow.scans[number]
        self._at(("scan", number))
        frame = self.ops[stream.source.index].read(chunk)
        self._count(stream.source, frame)
        if stops is None:
            self._deliver(stream, *self._through(stream.nodes, frame, stream.source))
            return
        cut = self.held_part(number, stops)
        frame, below = self._through(stream.nodes[:cut], frame, stream.source)
        self.held.setdefault(number, (stream.nodes[cut:], below, []))[2].append(frame)

    def held_part(self, number, stops):
        """The number of nodes of scan `number` that its held rows have passed."""
        nodes = self.flow.scans[number].nodes
        if stops == "columns":
            return 0
        return next((at for at, n in enumerate(nodes) if n.index == stops), len(nodes))

    def end_scan(self, number):
        if number not in self.held:
            self._end(self.flow.scans[number])

    def replay(self, number):
        stream = self.flow.scans[number]
        self._at(("scan", number))
        nodes, below, frames = self.held.pop(number)
        for frame in frames:
            self._deliver(stream, *self._through(nodes, frame, below))
        self._end(stream)

    def drain(self, source):
        stream = self.reader(source)
        start = stream.start
        if not self._is_complete(start):
            raise ValueError(f"{self.name}: node {source} is drained before its last feed")
        self._at(("drain", source))
        if start.kind == "finish":
            frame = self.finished.pop(source)
        else:
            frame = self._drained(stream.source)
        self._deliver(stream, *self._through(stream.nodes, frame, stream.source))
        self._end(stream)

    def finish(self, join):
        stored = next(k for k in self.flow.stored if k.kind == "finish" and k.node.index == join)
        if not self._is_complete(stored):
            raise ValueError(f"{self.name}: join {join} finishes before its last probe row")
        frame = self.ops[join].finish()
        self._count(stored.node, frame)
        self.finished[join] = frame
        self.ops[join].release()

    def reader(self, source):
        return next(s for s in self.flow.streams if s.number is None and s.source.index == source)

    def close(self):
        """The answer, after the last line. A sort with a fetch records the rows that each device
        batch gives whole."""
        if self.answer is None:
            raise ValueError(f"{self.name}: the plan ends before the answer is complete")
        for at, op in enumerate(self.ops):
            if isinstance(op, Sort) and op.fetch is not None:
                self.tallies[at] = Tally(op.schema)
                for key in [k for k in self.brought if k[1] == at]:
                    del self.brought[key]
                for batch, frame in op.per_batch().items():
                    self.tallies[at].add(frame)
                    self.brought[(self.batch_lines[batch], at)] += frame.height
        root = self.nodes[0]
        schema = self.ops[root.index].schema
        states = {at: op.states for at, op in enumerate(self.ops) if isinstance(op, Aggregate)}
        return QueryResult((schema, self.answer), self.tallies, self.brought, states)

    # Rows up a stream.

    def _at(self, batch):
        self.batch = batch
        self.batch_lines[batch] = self.line

    def _count(self, node, frame, line=None):
        """`line` brings the rows, by default the current line. A keeper's rows that several lines
        bring are credited to none."""
        tally = self.tallies[node.index]
        before = tally.rows
        tally.add(frame)
        line = self.line if line is None else line
        if line:
            self.brought[(line, node.index)] += tally.rows - before

    def _drained(self, node):
        """A keeper's output. A partial aggregate counts the result of each device batch alone,
        by the line that brings the batch."""
        op = self.ops[node.index]
        partial = node.kind == "GpuAggregate" and "final" not in node.fields
        counted = partial and op.per_batch(
            lambda batch, frame: self._count(node, frame, self.batch_lines[batch]))
        frame = op.drain()
        if not counted:
            lines = self.keeper_lines.get(node.index, ())
            self._count(node, frame, next(iter(lines)) if len(lines) == 1 else "")
        return frame

    def _through(self, nodes, frame, below):
        for node in nodes:
            op = self.ops[node.index]
            if isinstance(op, Join):
                frame = op.probe(frame)
            elif isinstance(op, Union):
                frame = op.push(frame, _child_slot(node, below))
            elif isinstance(op, Sort):
                frame = op.push(frame, self.batch)
            else:
                frame = op.push(frame)
            self._count(node, frame)
            below = node
        return frame, below

    def _deliver(self, stream, frame, below):
        sink = stream.sink
        node = sink.node
        if sink.kind == "finish":
            self.ops[node.index].probe(frame)
        elif node is below:
            self.collected.setdefault(node.index, []).append(frame)
        else:
            self.keeper_lines.setdefault(node.index, set()).add(self.line)
            self.ops[node.index].keep(frame, self.batch)

    def _end(self, stream):
        self.ended.add(id(stream))
        for at, node in enumerate(stream.nodes):
            op = self.ops[node.index]
            if not isinstance(op, Join) or not self._probes_ended(node):
                continue
            if op.join_type in BUILD_AT_END:
                self._at(("end", node.index))
                frame = op.finish()
                self._count(node, frame)
                self._deliver(stream, *self._through(stream.nodes[at + 1:], frame, node))
            op.release()
        self._complete(stream.sink)

    def _probes_ended(self, join):
        return all(id(s) in self.ended for s in self.flow.streams
                   if any(n is join for n in s.nodes))

    def _is_complete(self, stored):
        return all(id(s) in self.ended for s in stored.feeders)

    def _complete(self, stored):
        if stored.kind not in ("build", "answer") or not self._is_complete(stored):
            return
        node = stored.node
        if node.kind in KEEPERS:
            frame = self._drained(node)
        else:
            frames = self.collected.pop(node.index, [])
            frame = pl.concat(frames) if frames else _empty(self.ops[node.index].schema)
        if stored.kind == "build":
            self.ops[node.parent.index].set_build(frame)
        else:
            self.answer = frame


def _empty(schema):
    return pl.DataFrame(schema={frame_name(at): t.polars for at, (_, t) in enumerate(schema)})


class Batch:
    """A plan text and what it needs: the recorded queries, the table files, the widths of the
    plan, and the column types of the tables. `copies` has the sf1 tree of a query whose schemas
    are copied. `watch` measures the memory of each pass. With `only`, the lines of those queries
    alone run, and the chunks are still those of the whole plan. `log` takes a line per chunk and
    per pass."""

    def __init__(self, text, recorded, files, widths, types, copies=None, watch=None, only=None,
                 log=None):
        self.plan = parse(text)
        for cluster in self.plan.clusters:
            for one in cluster.passes:
                if one.drop.get("applied") == "yes":
                    raise ValueError(f"pass over {one.table}: the executor runs no applied drop")
        self.recorded, self.files, self.types = recorded, files, types
        self.widths, self.copies, self.watch, self.only = widths, copies or {}, watch, only
        self.log = log or (lambda line: None)
        self.reads = Tables(widths, self.plan.chunk)

    def run(self, done=None, ended=None):
        """Every cluster in order. `done(name, result)` takes each query's result after the pass
        that completes its answer. The query's operators then go. With no `done`, the results are in
        the `Result`. `ended` takes the `PassRun` of each pass as it ends."""
        self.check()
        self.check_files()
        result = Result()
        for number, cluster in enumerate(self.plan.clusters, 1):
            runs, flows = self._runs(cluster)
            for at, one in enumerate(cluster.passes, 1):
                result.passes.append(self._pass(number, at, one, runs, flows))
                if ended is not None:
                    ended(result.passes[-1])
                for name in [n for n, run in runs.items() if run.answer is not None]:
                    self._close(runs.pop(name), cluster, result, done)
            for run in runs.values():
                self._close(run, cluster, result, done)
        return result

    def check(self):
        """Every check that needs no rows, over all passes. These are each line against its stream,
        each mask, each read and its chunks, and the types of every query."""
        for cluster in self.plan.clusters:
            runs, flows = self._runs(cluster)
            cuts = {}
            for one in cluster.passes:
                self._check_pass(one, runs, flows, cuts)

    def check_files(self):
        """The row groups that the plan reads hold the rows that the widths give them."""
        read = {}
        for one in (one for c in self.plan.clusters for one in c.passes):
            read.setdefault(one.table, set()).update(g for groups, _ in one.reads for g in groups)
        for table, groups in sorted(read.items()):
            meta = pq.read_metadata(self.files[table])
            got = [meta.row_group(g).num_rows for g in range(meta.num_row_groups)]
            want = list(self.widths.group_rows(table))
            if any(g >= len(got) or got[g] != want[g] for g in groups):
                raise ValueError(f"{table}: the file has row groups of {got} rows, and the widths "
                                 f"{want}")

    def _runs(self, cluster):
        """The `QueryRun` of each query that runs, and the flow of every query of `cluster`."""
        runs = {name: QueryRun(self.recorded[name], self.types, self.copies.get(name))
                for name in cluster.queries if self.only is None or name in self.only}
        flows = {name: runs[name].flow if name in runs else Flow(self.recorded[name].flow_query)
                 for name in cluster.queries}
        return runs, flows

    def _check_pass(self, one, runs, flows, cuts):
        """`cuts` has the nodes that each held scan has passed, by `(query, scan)`."""
        for scan in (s for s in one.scans if s.query in runs):
            run = runs[scan.query]
            stream = run.flow.scans[scan.scan]
            cut = run.held_part(scan.scan, scan.values.get("stops")) if scan.held else None
            cuts[(scan.query, scan.scan)] = cut
            _check_lines(run, f"{scan.query}/{scan.scan}", scan.nodes, stream.nodes[:cut])
            _set_masks(run, scan.nodes)
        members = [(s.query, s.scan) for s in one.scans]
        read = self.reads.read([flows[q].scans[n].source for q, n in members])
        if len(read.chunks) != one.values["chunks"]:
            raise ValueError(f"pass over {one.table}: {len(read.chunks)} chunks, and the plan "
                             f"has chunks={one.values['chunks']}")
        _check_reads(one, read)
        for event in (e for e in one.events if e.query in runs):
            run = runs[event.query]
            if event.kind == "replay":
                nodes = run.flow.scans[event.scan].nodes[cuts[(event.query, event.scan)]:]
                line = f"{event.query}/{event.scan}"
            elif event.kind == "drain":
                nodes = run.reader(event.values["node"]).nodes
                line = f"{event.query}@{event.values['node']}"
            else:
                continue
            _check_lines(run, line, event.nodes, nodes)
            _set_masks(run, event.nodes)

    @staticmethod
    def _close(run, cluster, result, done):
        answer = run.close()
        _check_shares(run.name, run, cluster)
        if done is None:
            result.queries[run.name] = answer
        else:
            done(run.name, answer)

    def _pass(self, cluster, number, one, runs, flows):
        started = time.perf_counter()
        if self.watch:
            self.watch.start()
        members = [(s.query, s.scan) for s in one.scans]
        scans = [s for s in one.scans if s.query in runs]
        for scan in scans:
            _set_masks(runs[scan.query], scan.nodes)
        read = self.reads.read([flows[q].scans[n].source for q, n in members])
        place = f"cluster {cluster} pass {number} {one.table}"
        file = pq.ParquetFile(self.files[one.table])
        group_rows = self.widths.group_rows(one.table)
        chunks = chunk_groups(read, group_rows) if scans else []
        for at, (groups, columns) in enumerate(chunks, 1):
            where = f"{place}, chunk {at} of {len(chunks)}"
            chunk = read_chunk(file, groups, columns, group_rows)
            for scan in scans:
                self._feed(runs[scan.query], scan, chunk, groups, where)
            # Freed before the next read, which would otherwise hold two chunks.
            del chunk
            self.log(f"{where.replace(',', ':', 1)}, {rss() / GIB:.2f} GiB resident, "
                     f"{time.perf_counter() - started:.0f} s")
        for scan in scans:
            if not scan.held:
                runs[scan.query].end_scan(scan.scan)
        for event in one.events:
            if event.query in runs:
                self._event(runs[event.query], event, place)
        peak = self.watch.peak() if self.watch else 0
        seconds = time.perf_counter() - started
        self.log(f"{place}: {len(read.chunks)} chunks, {seconds:.1f} s, peak {peak / GIB:.2f} GiB")
        return PassRun(cluster, number, one.table, len(read.chunks), seconds, peak)

    def _at(self, place):
        if self.watch:
            self.watch.where = place

    def _feed(self, run, scan, chunk, groups, where):
        source = run.flow.scans[scan.scan].source
        own = sorted(set(groups) & set(source.row_groups))
        if not own:
            return
        if len(own) < len(groups):
            # The scan's own columns first: a filter of the whole chunk would copy all of it.
            columns = run.ops[source.index].columns
            chunk = chunk.select(*columns, GROUP).filter(pl.col(GROUP).is_in(own))
        run.line = f"{scan.query}/{scan.scan}"
        self._at(f"{where}, line {run.line}")
        run.feed(scan.scan, chunk, scan.values.get("stops") if scan.held else None)

    def _event(self, run, event, place):
        run.line = (f"{event.query}/{event.scan}" if event.kind == "replay"
                    else f"{event.query}@{event.values['node']}")
        self._at(f"{place}, line {run.line}")
        if event.kind == "finish":
            run.finish(event.values["node"])
            return
        _set_masks(run, event.nodes)
        if event.kind == "replay":
            run.replay(event.scan)
        else:
            run.drain(event.values["node"])


def _check_lines(run, line, parsed, nodes):
    got, want = [n.node for n in parsed], [n.index for n in nodes]
    if got != want:
        raise ValueError(f"{line}: the plan has nodes {got}, and the stream passes {want}")


def _set_masks(run, parsed):
    for line in parsed:
        if line.hides is not None:
            op = run.ops[line.node]
            if not isinstance(op, Filter):
                raise ValueError(f"{run.name}: node {line.node} has a mask and is no filter")
            op.mask = True


def _check_reads(one, read):
    planned = [(groups, sorted(columns)) for groups, columns in one.reads]
    got = [(list(groups), sorted(columns)) for columns, groups in read.runs]
    if planned != got:
        raise ValueError(f"pass over {one.table}: the plan reads {planned}, and the chunks {got}")


def _check_shares(name, run, cluster):
    """The shares of each node add up to its whole rows, in the plan."""
    shares = Counter()
    lines = Counter()
    for one in cluster.passes:
        for owner in (*one.scans, *one.events):
            if owner.query != name:
                continue
            for line in owner.nodes:
                shares[line.node] += float(line.share)
                lines[line.node] += 1
    for node, total in shares.items():
        if run.nodes[node].rows and abs(total - 1) > SHARE_ROUNDING * lines[node]:
            raise ValueError(f"{name}: the shares of node {node} add up to {total:.4f}")
