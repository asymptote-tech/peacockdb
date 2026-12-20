"""The HTML page: a summary of all benchmarks side by side, and a section for each one. A section has
the clusters, the passes in order, and what memory holds."""

import pathlib
from collections import Counter
from html import escape
from itertools import groupby

from memory import COLUMNS, until

GIB = 1 << 30
SIDES = ("probe", "aggregate", "build", "other")
#: Passes that load less than this fold into one line when several follow each other.
SMALL = 100 * 10**6
PARTS = (("stored", "builds and states"), ("held", "held rows"), ("chunk", "one chunk of the table"),
         ("made", "outputs of one query"))


def _short(n, units, digits=1):
    for unit, name in units:
        if n >= unit:
            return f"{n / unit:.{digits}f}{name}"
    return f"{n}{units[-1][1].replace('K', '')}"


def size(n):
    """Bytes, in powers of 1000."""
    return _short(n, ((10**9, " GB"), (10**6, " MB"), (1000, " KB"))) if n >= 1000 else f"{n} B"


def count(n):
    return _short(n, ((10**9, "B"), (10**6, "M"), (1000, "K"))) if n >= 1000 else str(n)


def row_count(n):
    return "1 row" if n == 1 else f"{count(n)} rows"


def change(pair):
    if pair.masked == pair.without:
        return "0.0%"
    return f"{pair.change:+.1%}".replace("-", "\N{MINUS SIGN}")


def gib(n):
    return "under 0.1 GiB" if 0 < n < GIB / 20 else f"{n / GIB:.1f} GiB"


def plural(n, word):
    many = {"query": "queries", "pass": "passes"}.get(word, word + "s")
    return f"{n} {word if n == 1 else many}"


def _tag(name, text, cls=None):
    return f"<{name}{f' class="{cls}"' if cls else ''}>{text}</{name}>"


def _tables_under(node):
    """The tables that a build side is made of, for a reader who knows the queries."""
    names, todo = {}, [node]
    while todo:
        n = todo.pop(0)
        todo = n.children + todo
        if n.is_scan:
            names[n.table] = None
    return " + ".join(names)


class _Section:
    def __init__(self, benchmark, small):
        self.b, self.budget, self.small = benchmark, benchmark.plan.budget, small

    # The head of the section.

    def head(self):
        b, plan = self.b, self.b.plan
        tables, scans = len(b.tables), len(b.scans)
        again = [t for t in b.tables.values() if t.passes > 1]
        reads = ("Each table is read once." if not again else
                 "Read more than once: " + ", ".join(f"{t.name} ({t.passes})" for t in again) + ".")
        unfit = "".join(f" {escape(n)} does not fit alone, and does not run." for n in plan.unfit)
        yield _tag("h2", f"{b.title} at sf{b.sf} as one fused batch")
        yield _tag("p", f"{plural(len(b.running), 'query')} with {plural(scans, 'scan')} of {plural(tables, 'table')} run in "
                        f"{plural(len(plan.clusters), 'cluster')}. {reads}{unfit}")
        yield _tag("p", "A pass reads a table once from its first row to its last, and feeds many "
                        f"queries. {self._sources()} No device has run this plan, and masks are a "
                        "model.", "muted")
        mine = len(b.passes)
        today = (f"today's fused run makes {sum(b.today.passes.values())}" if b.today else
                 "no fused run is recorded")
        peak = max(c.peak for c in plan.clusters)
        tiles = [(f"{mine} / {scans}", f"passes for the scans; {today}"),
                 (size(b.loaded), f"loaded; separate runs {size(b.separate_loaded)}, lower bound "
                                  f"{size(b.lower_bound[0])}"),
                 (gib(peak), f"highest peak, of a budget of {gib(self.budget)}"),
                 (change(b.processing),
                  f"processed bytes with masks; {size(b.processing.without)} without"),
                 (change(b.rows),
                  f"rows handed to joins and aggregates with masks; {count(b.rows.without)} without")]
        yield _tag("div", "".join(_tag("div", _tag("b", v) + _tag("span", t), "tile")
                                  for v, t in tiles), "tiles")

    def _sources(self):
        b, runs = self.b, f"from the recorded runs at sf{self.b.sf}."
        sizes = (f"The loads of {', '.join(b.sized)} are sized from its file, and all else {runs}" if b.sized
                 else f"All sizes are {runs}")
        return " ".join([sizes, *(f"The recorded run of {name} is in the mode <code>{mode}</code>."
                                  for name, mode in b.other_mode.items())])

    # The passes.

    def clusters(self):
        for number, cluster in enumerate(self.b.plan.clusters, 1):
            self.cluster = cluster
            self.ends = self._ends()
            yield _tag("h3", f"Cluster {number}: {plural(len(cluster.names), 'query')}, "
                             f"{plural(len(cluster.passes), 'pass')}, peak {gib(cluster.peak)}")
            yield _tag("p", "From top to bottom in the order of the plan. Queries are grouped by where "
                            "their rows arrive: at the probe side of a join, at an aggregate, or as a "
                            "build side. <b>×2</b> is two scans of one query. Held rows wait in memory "
                            "for a build side, until the pass that the arrow names. After \"Kept after\", "
                            "brackets name the queries with the most builds and states, in GiB.", "muted")
            keys = "".join(_tag("span", f'<i class="key {cls}"></i>{text}') for cls, text in PARTS)
            yield _tag("div", keys + _tag("span", f"dashed end: the budget, {gib(self.budget)}"), "legend")
            for is_small, run in groupby(enumerate(cluster.passes, 1),
                                         lambda p: p[1].read.bytes < self.small):
                run = list(run)
                cards = "\n".join(self._pass(at, one) for at, one in run)
                yield self._folded(run, cards) if is_small and len(run) > 1 else cards

    def _folded(self, run, cards):
        (first, _), (last, end) = run[0], run[-1]
        loaded = sum(one.read.bytes for _, one in run)
        names = ", ".join(one.table for _, one in run)
        line = (f"<b>Passes {first} to {last} read small tables: {names}</b> "
                f"({size(loaded)} in all). {self._kept(end)}")
        return _tag("details", _tag("summary", line) + "\n" + cards, "small")

    def _kept(self, one):
        kept = self.cluster.kept(one.state)
        held = sum(h.bytes for h in one.state.holds)
        most = ", ".join(f"{n} {kept[n] / GIB:.1f}" for n in sorted(kept, key=lambda n: -kept[n])[:3]
                         if kept[n] >= GIB / 20)
        what = f"builds and states{f' ({most})' if most else ''}"
        parts = [f"{gib(n)} of {what}" for n, what in ((sum(kept.values()), what), (held, "held rows"))
                 if n]
        return f"Kept after: {', '.join(parts) or 'nothing'}"

    def _ends(self):
        """The pass after which each held scan goes on."""
        out = {}
        for at, one in enumerate(self.cluster.passes, 1):
            out |= {(name, n): at for name, step in one.steps.items() for n in step.released}
        return out

    def _pass(self, at, one):
        sides = {side: Counter() for side in SIDES}
        for name, n in one.fed:
            sides[self.cluster.flows[name].scans[n].side][name] += 1
        rows = "".join(self._side(side.capitalize(), queries) for side, queries in sides.items()
                       if queries)
        if one.held:
            waits = Counter((m[0], self.ends[m]) for m in one.members if m in one.held)
            chips = "".join(_tag("span", f"{name}{f' ×{n}' if n > 1 else ''} → pass {end}", "chip wait")
                            for (name, end), n in waits.items())
            rows += _tag("div", _tag("span", "Held") + _tag("div", chips), "side")
        calls = len(one.read.chunks)
        name = (_tag("b", f"{at}. {one.table}")
                + _tag("small", f"{size(one.read.bytes)} in {plural(calls, 'read call')}")
                + _tag("small", f"{plural(len(one.members), 'scan')} of "
                                f"{plural(len({m[0] for m in one.members}), 'query')}"))
        if one.drop:
            name += _tag("small", self._dropped(one.drop), "drop" if one.drop.applied else None)
        return _tag("div", _tag("div", name, "name") + _tag("div", rows)
                    + _tag("div", self._memory(one), "memory") + self._paths(one), "pass")

    @staticmethod
    def _dropped(drop):
        most, rows = count(drop.most), row_count(drop.rows)
        return (f"Early drop: at most {most} of {rows} stay" if drop.applied else
                f"No early drop: up to {most} of {rows} could stay")

    @staticmethod
    def _side(label, queries):
        chips = "".join(_tag("span", name + (f" ×{n}" if n > 1 else ""), "chip")
                        for name, n in queries.items())
        return _tag("div", _tag("span", label) + _tag("div", chips), "side")

    def _memory(self, one):
        p = one.parts
        bar = "".join(
            f'<i class="{cls}" style="width:{100 * n / self.budget:.2f}%" title="{text}: {gib(n)}"></i>'
            for (cls, text), n in zip(PARTS, (p.stored, p.held, p.chunk, p.outputs)) if n)
        when = "after the pass, " if p.after_pass else ""
        return (_tag("div", bar, "bar")
                + _tag("small", f"Peak {gib(p.total)}, {when}with the outputs of {p.query}")
                + _tag("small", self._kept(one)))

    # The path of each scan.

    def _paths(self, one):
        lines = [self._path(one, m) for m in one.members]
        for name, step in one.steps.items():
            for event in step.events:
                if event.kind == "replay":
                    stream = event.stream
                    lines.append(f"<b>{name}</b> held {stream.source.table} goes on"
                                 + self._nodes(name, event.nodes, stream) + self._end(stream))
        return _tag("details", _tag("summary", "The path of each scan, with rows and sizes")
                    + _tag("ol", "".join(_tag("li", line) for line in lines)))

    def _path(self, one, member):
        name, n = member
        stream = self.cluster.flows[name].scans[n]
        head = f"<b>{name}</b> {stream.source.table}: {self._sizes(stream.source)}"
        if member not in one.held:
            return head + self._nodes(name, stream.nodes, stream) + self._end(stream)
        point = one.points[member]
        waits = next(b for b in stream.builds
                     if not b.scans <= dict(zip(self.cluster.names, one.before.queries))[name].ended)
        what = "its columns are held" if point.passed == COLUMNS else "its rows are held"
        return (head + self._nodes(name, until(stream, point.passed), stream)
                + f" → <b>{what}</b>: {row_count(point.rows)}, {size(point.bytes)}; it waits for the build "
                  f"of {_tables_under(waits.node)}, and goes on in pass {self.ends[member]}")

    @staticmethod
    def _sizes(node, share=1):
        return f"{row_count(round(node.rows * share))}, {size(round(node.bytes * share))}"

    def _nodes(self, name, nodes, stream):
        masks, out = self.cluster.masks[name], ""
        for n in nodes:
            share = stream.shares[n.index]
            if n.index in masks:
                mask = masks[n.index]
                out += (f" → <b>mask</b> of {row_count(n.rows + mask.hidden_rows)}, {size(mask.bytes)}, "
                        f"hides {count(mask.hidden_rows)}")
            elif n.is_join:
                kind = n.fields.get("join_type", "Cross")
                out += f" → {kind} join with {_tables_under(n.children[0])}: {self._sizes(n, share)}"
            elif n.kind == "GpuFilter":
                out += f" → filter: {self._sizes(n, share)}"
        return out

    def _end(self, stream):
        kept = stream.sink
        if kept.kind == "build":
            return f" → <b>build side</b>: {row_count(kept.node.rows)}, {size(kept.bytes)} with its table"
        if kept.kind == "finish":
            join = kept.node
            return (f" → {join.fields['join_type']} join with {_tables_under(join.children[0])}, "
                    f"rows at its end: {self._sizes(join)}")
        kind = {"GpuAggregate": "aggregate"}.get(kept.node.kind, "kept rows")
        return " → answer" if kept.kind == "answer" else f" → {kind}: {self._sizes(kept.node)}"

    # The tables below the passes.

    def holds(self):
        rows = []
        for cluster in self.b.plan.clusters:
            for at, one in enumerate(cluster.passes, 1):
                for hold in one.new_holds:
                    names = Counter(q for q, n in one.members if (q, n) in hold.members)
                    rows.append((hold.bytes, at, one.table, hold.shared, names))
        if not rows:
            return
        total = sum(row[0] for row in rows)
        shown = sorted(rows, key=lambda r: (-r[0], r[1]))[:12]
        yield _tag("h3", "The largest held rows")
        yield _tag("p", "Each line is kept in memory in place of one more pass over its table. One copy "
                        "of columns serves several scans, and drops a column when its last scan ends. "
                        f"The {plural(len(rows), 'hold')} of the plan take {size(total)}, not all at one "
                        "time.", "muted")
        yield _table(
            ("From pass", "What", "Size", "Queries"),
            [(f"{at}. {table}", "one copy of columns" if shared else "filtered or joined rows", size(n),
              ", ".join(q + (f" ×{k}" if k > 1 else "") for q, k in names.items()))
             for n, at, table, shared, names in shown], numeric=(2,))

    def tables(self):
        yield _tag("h3", "Passes and scans per table")
        yield _tag("p", "Probe, aggregate, build and other count the scans by where their rows "
                        "arrive, and other is a sort or the answer. Held scans are also in one of "
                        "the four. A query can scan one table several times.", "muted")
        yield _table(
            ("Table", "Rows", "Passes", "Scans", "Today's passes", "Loaded", "Separate runs",
             *(s.capitalize() for s in SIDES), "Held"),
            [(t.name, count(t.rows), t.passes, t.scans, "" if t.today is None else t.today, size(t.loaded), size(t.separate),
              *(t.sides.get(s, 0) for s in SIDES), t.held) for t in self.b.tables.values()],
            numeric=range(1, 12))

    def masks(self):
        b = self.b
        yield _tag("h3", "What masks save")
        f = b.filters
        yield _tag("p", f"{f['mask']} of {sum(f.values())} filters write a mask. {f['build side']} filter a "
                        f"build side, {f['held']} filter held rows, {f['other reader']} have another "
                        f"reader that needs the rows copied, and {f['more bytes']} cost more bytes as a "
                        "mask." + (" The queries with the largest savings:" if b.saved_by_query else ""),
                   "muted")
        if not b.saved_by_query:
            return
        given = dict(b.saved_by_query)
        yield _table(("Query", "Processing removed", "Share of the query"),
                          [(n, size(saved), f"{saved / b.alone(n).processing:.0%}")
                           for n, saved in list(given.items())[:8]], numeric=(1, 2))


def _table(heads, rows, numeric):
    def cells(tag, row):
        return "".join(_tag(tag, cell, "n" if i in numeric else None) for i, cell in enumerate(row))
    body = "".join(_tag("tr", cells("td", row)) for row in rows)
    return _tag("div", _tag("table", _tag("thead", _tag("tr", cells("th", heads)))
                            + _tag("tbody", body)), "scroll")


#: The lines of the summary: the name, and what it shows of a benchmark.
SUMMARY = (
    ("Passes / scans", lambda b: f"{len(b.passes)} / {len(b.scans)}"),
    ("Loaded, today's fused run", lambda b: size(b.today.loaded) if b.today else ""),
    ("Loaded, new plan", lambda b: size(b.loaded)),
    ("Peak, of the budget", lambda b: f"{gib(max(c.peak for c in b.plan.clusters))} of {gib(b.plan.budget)}"),
    ("Processing, with masks", lambda b: f"{size(b.processing.masked)} ({change(b.processing)})"),
    ("Rows to joins and aggregates, with masks",
     lambda b: f"{count(b.rows.masked)} ({change(b.rows)})"))


def _menu(benchmarks, shown):
    """The links of the switch. Each changes the hash, and the style sheet shows the section that the
    hash names."""
    links = "".join(f'<a href="#{b.dataset}"{' aria-current="true"' if b is shown else ""}>{b.title}</a>'
                    for b in benchmarks)
    return f'<nav aria-label="Benchmark">{links}</nav>'


def render_page(benchmarks, small=SMALL):
    css = (pathlib.Path(__file__).parent / "page.css").read_text()
    summary = _table(("", *(f"{b.title}, sf{b.sf}" for b in benchmarks)),
                     [(name, *map(shown, benchmarks)) for name, shown in SUMMARY],
                     numeric=range(1, len(benchmarks) + 1))
    sections = []
    for b in benchmarks:
        of = _Section(b, small)
        body = "\n".join(piece for part in (of.head, of.clusters, of.holds, of.tables, of.masks)
                         for piece in part())
        sections.append(f'<section id="{b.dataset}">\n{_menu(benchmarks, b)}\n{body}\n</section>\n')
    return ('<!doctype html>\n<html lang="en">\n<head>\n<meta charset="utf-8">\n'
            '<meta name="viewport" content="width=device-width, initial-scale=1">\n'
            f"<title>One fused plan per benchmark</title>\n<style>\n{css}</style>\n</head>\n"
            f"<body>\n<main>\n<h1>One fused plan per benchmark</h1>\n{summary}\n"
            f"{''.join(sections)}</main>\n</body>\n</html>\n")
