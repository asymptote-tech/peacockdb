"""Every figure of the report and the page, for one benchmark."""

import re
from collections import Counter
from dataclasses import dataclass
from functools import cached_property, lru_cache

import trees
from columns import output_columns
from cost import processing, rows_handed, weights
from flow import Flow
from masks import choose_masks, reader_takes_mask
from passes import CHUNK_BYTES, Tables
from planner import BUDGET, passes_without_holds, plan_benchmark
from widths import GROUP_ROWS, Widths

TITLES = {"tpch": "TPC-H", "tpcds": "TPC-DS", "clickbench": "ClickBench"}
LARGE_ROWS = 10_000_000


@dataclass(frozen=True)
class Pair:
    without: int
    masked: int

    @property
    def change(self):
        """The share that masks add, or remove when it is below zero."""
        return self.masked / self.without - 1


@dataclass(frozen=True)
class Alone:
    loaded: int
    processing: int


@dataclass(frozen=True)
class TableFigures:
    """`sides` counts the scans by where their rows arrive first. `today` is the passes of today's
    fused run, and `without_holds` those of a plan that holds no rows."""
    name: str
    rows: int
    is_large: bool
    passes: int
    scans: int
    held: int
    today: int | None
    without_holds: int
    loaded: int
    separate: int
    sides: dict
    unread_groups: int
    groups: int


class Benchmark:
    """`measured` are the queries whose scans fix the widths, the planned ones included. `today` is
    None for a benchmark with no fused run. `sizes` has
    the tables that were measured in their file. `other_mode` has the queries recorded in another mode,
    whose times do not compare with the rest."""

    def __init__(self, dataset, queries, measured, today, group_rows=GROUP_ROWS, large=LARGE_ROWS,
                 budget=BUDGET, chunk=CHUNK_BYTES, sizes=None, sf=40, other_mode=None):
        self.dataset, self.queries, self.today, self.large = dataset, queries, today, large
        self.title, self.sf, self.other_mode = TITLES.get(dataset, dataset), sf, other_mode or {}
        self.sized = list(sizes or {})
        self.widths = Widths([s for q in measured for s in q.scans], group_rows, sizes)
        self.reads = Tables(self.widths, chunk)
        self.flows = {n: Flow(q) for n, q in queries.items()}
        self.plan = plan_benchmark(self.flows, self.reads, budget)

    @staticmethod
    @lru_cache(None)
    def of(dataset, budget=BUDGET, sizes_file=None):
        """The benchmark from its recorded runs, or from the trees of a sizes file of the fused
        plan's executor. Such trees have no times. The tables measured in their files hold at the
        recorded scale factor alone."""
        if sizes_file is None:
            recorded = trees.recorded_queries(dataset)
            return Benchmark(dataset, {n: recorded[n] for n in trees.planned(dataset)},
                             list(recorded.values()), trees.fused_run(dataset), budget=budget,
                             sizes=trees.measured(dataset), sf=trees.SF[dataset],
                             other_mode=trees.OTHER_MODE.get(dataset))
        sized = trees.sized_queries(sizes_file)
        sf = trees.sized_sf(sizes_file)
        planned = sorted((n for n in sized if re.fullmatch(r"q\d+", n)), key=trees.number)
        return Benchmark(dataset, {n: sized[n] for n in planned},
                         list(sized.values()), None, budget=budget,
                         sizes=trees.measured(dataset) if sf == trees.SF[dataset] else None, sf=sf)

    def plan_at(self, budget, chunk):
        """The plan under another budget and chunk size."""
        return plan_benchmark(self.flows, Tables(self.widths, chunk), budget)

    @property
    def load_us(self):
        return sum(self.queries[n].load_us for n in self._timed)

    @property
    def load_share(self):
        """The part of the time of the separate runs that their loads take, or None for trees
        with no time."""
        device_us = sum(self.queries[n].device_us for n in self._timed)
        return self.load_us / device_us if device_us else None

    @property
    def _timed(self):
        return [n for n in self.running if n not in self.other_mode]

    @cached_property
    def running(self):
        """The queries of the clusters: those that do not fit alone are left out."""
        return [n for n in self.queries if n not in self.plan.unfit]

    @cached_property
    def scans(self):
        return [s for n in self.running for s in self.flows[n].scans]

    @cached_property
    def passes(self):
        return [p for c in self.plan.clusters for p in c.passes]

    @cached_property
    def masks(self):
        return {n: m for c in self.plan.clusters for n, m in c.masks.items()}

    def alone(self, name):
        """One query with no sharing and no masks: each scan has a pass of its own."""
        loaded = sum(self.reads.read([s.source]).bytes for s in self.flows[name].scans)
        return Alone(loaded, processing(self.queries[name], {}))

    @cached_property
    def loaded(self):
        return self.plan.loaded

    @cached_property
    def separate_loaded(self):
        return sum(self.alone(n).loaded for n in self.running)

    @cached_property
    def separate_calls(self):
        """The read calls of the separate runs under the chunk limit of the plan."""
        return sum(len(self.reads.read([s.source]).chunks) for s in self.scans)

    def _needed_groups(self):
        """Per table and column, the row groups that some scan needs."""
        groups = {}
        for s in self.scans:
            for c in s.source.columns:
                groups.setdefault(s.source.table, {}).setdefault(c, set()).update(s.source.row_groups)
        return groups

    @cached_property
    def lower_bound(self):
        """Each needed column of a row group once: the lowest and the highest of the fit."""
        ranges = [self.widths.range(t, groups) for t, groups in self._needed_groups().items()]
        return round(sum(low for low, _ in ranges)), round(sum(high for _, high in ranges))

    @cached_property
    def calls(self):
        return sum(len(p.read.chunks) for p in self.passes)

    @cached_property
    def drops(self):
        """The early drops that are legal, as `(table, drop)`. A query with no sharing has none."""
        return [(p.table, p.drop) for p in self.passes if p.drop]

    @cached_property
    def processing(self):
        """With masks, the copies of the early drops are in it. They weigh as a filter's do."""
        copies = sum(d.bytes for _, d in self.drops if d.applied) * weights()["GpuFilter"]
        return Pair(sum(processing(self.queries[n], {}) for n in self.running),
                    sum(processing(self.queries[n], self.masks[n]) for n in self.running) + round(copies))

    @cached_property
    def saved_by_query(self):
        """The processing that masks remove, per query, the most first."""
        saved = {n: processing(self.queries[n], {}) - processing(self.queries[n], self.masks[n])
                 for n in self.running}
        return sorted(((n, b) for n, b in saved.items() if b), key=lambda p: -p[1])

    @cached_property
    def rows(self):
        return Pair(sum(rows_handed(self.queries[n], {}) for n in self.running),
                    sum(rows_handed(self.queries[n], self.masks[n]) for n in self.running))

    @cached_property
    def filters(self):
        """Every filter by what decides its form."""
        out = dict.fromkeys(("mask", "held", "build side", "other reader", "more bytes"), 0)
        for name in self.running:
            free = choose_masks(self.flows[name], {})
            for node in self.queries[name].nodes:
                if node.kind != "GpuFilter":
                    continue
                above = node
                while above.parent.kind == "GpuProject":
                    above = above.parent
                at_build = (above.parent.kind == "GpuCoalesceAllBatches"
                            or above.parent.is_join and above.parent.children[0] is above)
                out["mask" if node.index in self.masks[name] else "held" if node.index in free
                    else "more bytes" if reader_takes_mask(node)
                    else "build side" if at_build else "other reader"] += 1
        return out

    def loaded_without(self, name):
        """The bytes that one pass per table loads when the query `name` is not there."""
        left = [s.source for s in self.scans if s.source.query != name]
        return sum(self.reads.read([s for s in left if s.table == table]).bytes
                   for table in {s.table for s in left})

    @cached_property
    def repeated_states(self):
        """The most bytes that the aggregate states of the pass with the peak can take above the
        recorded ones. A recorded state has each group once, and here each chunk can bring it
        again."""
        one, cluster = self.peak
        chunks, extra = len(one.read.chunks), 0
        for name, n in one.fed:
            stream = cluster.flows[name].scans[n]
            sink = stream.sink
            if sink.kind != "state":
                continue
            most, varies = self._unfolded(stream)
            if not varies or sink.node.kind != "GpuAggregate":
                most = min(most, chunks * sink.bytes)
            extra += max(0, most - sink.bytes)
        return extra

    def _unfolded(self, stream):
        """The bytes of a state with a group per input row, and if a group can take other bytes in
        each chunk. A key, a `min` and a `max` are values of the input, and any other result has 8
        bytes and a bit."""
        node, source = stream.sink.node, stream.source
        below, aggs = node.children[0], node.items("aggs")
        values = [a for a in aggs if a.startswith(("min(", "max("))]
        most = below.bytes + 8.125 * below.rows * (len(aggs) - len(values))
        uses = Counter(int(re.search(r"@(\d+)", item)[1]) for item in node.items("group_by") + values)
        columns = output_columns(below)
        for place, times in uses.items():
            # The input has the column once. A join can repeat its rows, so there its own size is open.
            base = None if stream.builds else columns[place].base
            copy = (self.widths.bytes(source.table, [base], source.row_groups) if base else below.bytes)
            most += (times - 1) * min(copy, below.bytes)
        return most, bool(values)

    @cached_property
    def peak(self):
        """The pass with the highest peak, and its cluster."""
        return max(((p, c) for c in self.plan.clusters for p in c.passes), key=lambda p: p[0].peak)

    @cached_property
    def _passes_without_holds(self):
        return [p for c in self.plan.clusters for p in passes_without_holds(c.cluster)]

    @property
    def without_holds(self):
        """Passes per table of plans that hold no rows, and the bytes that they load."""
        passes = self._passes_without_holds
        return Counter(p.table for p in passes), sum(p.read.bytes for p in passes)

    @property
    def peak_without_holds(self):
        return max(self._passes_without_holds, key=lambda p: p.peak)

    @cached_property
    def tables(self):
        """The tables by the bytes that the separate runs load from them, the most first."""
        out = []
        for table in {s.source.table: None for s in self.scans}:
            scans = [s for s in self.scans if s.source.table == table]
            mine = [p for p in self.passes if p.table == table]
            read = {g for p in mine for _, groups in p.read.runs for g in groups}
            rows = self.widths.table_rows(table)
            out.append(TableFigures(
                table, rows, rows >= self.large, len(mine), len(scans),
                sum(len(p.held) for p in mine), self.today.passes.get(table, 0) if self.today else None,
                self.without_holds[0][table], sum(p.read.bytes for p in mine),
                sum(s.source.bytes for s in scans), dict(Counter(s.side for s in scans)),
                self.widths.group_count(table) - len(read), self.widths.group_count(table)))
        return {t.name: t for t in sorted(out, key=lambda t: (-t.separate, t.name))}

    @property
    def large_tables(self):
        return [t for t in self.tables.values() if t.is_large]
