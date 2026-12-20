"""Every figure of the report and the page, for one benchmark."""

from collections import Counter
from dataclasses import dataclass
from functools import cached_property, lru_cache

import trees
from cost import processing, rows_handed, weights
from flow import Flow
from masks import choose_masks, reader_takes_mask
from passes import CHUNK_BYTES, Tables
from planner import BUDGET, passes_without_holds, plan_benchmark
from widths import GROUP_ROWS, Widths

TITLES = {"tpch": "TPC-H", "tpcds": "TPC-DS"}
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
    today: int
    without_holds: int
    loaded: int
    separate: int
    sides: dict
    unread_groups: int
    groups: int


class Benchmark:
    """`measured` are the queries whose scans fix the widths, the planned ones included."""

    def __init__(self, dataset, queries, measured, today, group_rows=GROUP_ROWS, large=LARGE_ROWS,
                 budget=BUDGET, chunk=CHUNK_BYTES):
        self.dataset, self.queries, self.today, self.large = dataset, queries, today, large
        self.title = TITLES.get(dataset, dataset)
        self.widths = Widths([s for q in measured for s in q.scans], group_rows)
        self.reads = Tables(self.widths, chunk)
        self.flows = {n: Flow(q) for n, q in queries.items()}
        self.plan = plan_benchmark(self.flows, self.reads, budget)

    @staticmethod
    @lru_cache(None)
    def of(dataset, budget=BUDGET):
        recorded = trees.recorded_queries(dataset)
        return Benchmark(dataset, {n: recorded[n] for n in trees.planned(dataset)},
                         list(recorded.values()), trees.fused_run(dataset), budget=budget)

    def plan_at(self, budget, chunk):
        """The plan under another budget and chunk size."""
        return plan_benchmark(self.flows, Tables(self.widths, chunk), budget)

    @property
    def load_us(self):
        return sum(self.queries[n].load_us for n in self.running)

    @property
    def load_share(self):
        """The part of the time of the separate runs that their loads take."""
        return self.load_us / sum(self.queries[n].device_us for n in self.running)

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

    def _needed_rows(self):
        """Per table and column, the rows of the row groups that some scan needs."""
        groups = {}
        for s in self.scans:
            for c in s.source.columns:
                groups.setdefault(s.source.table, {}).setdefault(c, set()).update(s.source.row_groups)
        return {t: {c: self.widths.rows(t, gs) for c, gs in cs.items()} for t, cs in groups.items()}

    @cached_property
    def lower_bound(self):
        """Each needed column of a row group once: the lowest and the highest of the fit."""
        ranges = [self.widths.range(t, rows) for t, rows in self._needed_rows().items()]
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
                sum(len(p.held) for p in mine), self.today.passes.get(table, 0),
                self.without_holds[0][table], sum(p.read.bytes for p in mine),
                sum(s.source.bytes for s in scans), dict(Counter(s.side for s in scans)),
                self.widths.group_count(table) - len(read), self.widths.group_count(table)))
        return {t.name: t for t in sorted(out, key=lambda t: (-t.separate, t.name))}

    @property
    def large_tables(self):
        return [t for t in self.tables.values() if t.is_large]
