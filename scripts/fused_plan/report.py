"""The report: `report.md.in` with the figures of both benchmarks filled in."""

import pathlib
import re
import textwrap
from types import SimpleNamespace

from page import SIDES, change, count, gib, size

TEMPLATE = pathlib.Path(__file__).parent / "report.md.in"
GIB = 1 << 30
#: The smaller budgets of TPC-DS and their chunks, in GiB. At the last one each table has one pass.
SMALLER = ((48, 4), (40, 4), (40, 2))
#: In GiB, where TPC-H still has one pass per table.
TPCH_LEAST = 40


class Unfit(Exception):
    """The plan does not fit a sentence of the template."""


def _joined(names):
    *first, last = names
    return f"{', '.join(first)} and {last}" if first else last


def _table(heads, rows):
    """A markdown table. Every column but the first is numeric."""
    lines = [heads, ["---"] + ["---:"] * (len(heads) - 1), *rows]
    return "\n".join(f"| {' | '.join(map(str, line))} |" for line in lines)


def _m_n(table):
    return f"{table.passes}/{table.scans}"


def _percent(share):
    return f"{100 * share:.0f}%"


def _check_prose(b):
    """The sentences of the template that no number carries. They need new words when these fail."""
    again = [t.name for t in b.tables.values() if t.passes > 1]
    if again:
        raise Unfit(f"{b.title}: the report needs the reason for more than one pass over {again}")
    if len(b.plan.clusters) != 1 or b.plan.unfit:
        raise Unfit(f"{b.title}: the report says that one cluster has every query")
    if b.loaded != b.lower_bound[0]:
        raise Unfit(f"{b.title}: the report says that the plan loads the lower bound")
    if any(t.unread_groups for t in b.tables.values()):
        raise Unfit(f"{b.title}: the report says that every row group is read")
    if not b.drops or any(d.applied for _, d in b.drops):
        raise Unfit(f"{b.title}: the report says that an early drop is legal, and applied nowhere")
    table = b.large_tables[0]
    reasons = [why for name, why in b.today.re_reads if name == table.name]
    if table.today != 1 + len(reasons) or not {*reasons} <= {"too large", "over budget"}:
        raise Unfit(f"{b.title}: the report gives other reasons for today's passes over {table.name}")


def _figures(b):
    _check_prose(b)
    peak, cluster = b.peak
    stored = cluster.stored_at_peak(peak)
    most = sorted(stored, key=lambda n: -stored[n])[:3]
    saver, saved = b.saved_by_query[0]
    largest, without = b.large_tables[0], b.without_holds[1]
    return SimpleNamespace(
        queries=len(b.running), calls=b.calls, separate_calls=b.separate_calls, loaded=size(b.loaded),
        load_share=_percent(b.load_share), today_fewer=_percent(1 - b.today.loaded / b.separate_loaded),
        today_faster=_percent(1 - b.today.load_us / b.load_us),
        error=f"{100 * b.widths.largest_error()[0]:.4f}%", bound_high=size(b.lower_bound[1]),
        saves=size(b.today.loaded - b.loaded), order_saves=size(b.today.loaded - without),
        holds_save=size(without - b.loaded), holds_cost=gib(peak.peak - b.peak_without_holds.peak),
        largest=f"{largest.name} {_m_n(largest)}",
        today=largest.today, again=largest.today - 1,
        large_scans=sum(t.scans for t in b.large_tables),
        streamed=sum(t.sides.get(side, 0) for t in b.large_tables for side in ("probe", "aggregate")),
        droppable=_joined([f"`{table}`" for table, _ in b.drops]),
        droppable_most=_joined([f"{d.most:,} of {d.rows:,}" for _, d in b.drops]),
        room=gib(b.plan.budget - peak.peak),
        deciders=_joined([f"{n} ({gib(stored[n])})" for n in most]),
        masks=b.filters["mask"], at_build=b.filters["build side"], filters=sum(b.filters.values()),
        first_saver=saver, first_saved=_percent(saved / (b.processing.without - b.processing.masked)),
        processing_masked=size(b.processing.masked),
        processing_change=change(b.processing), rows_change=change(b.rows),
        small=", ".join(f"{t.name} {_m_n(t)} ({t.today})" for t in b.tables.values() if not t.is_large))


def _runs(benchmarks):
    def row(name, figures):
        return [name, *(cell for b in benchmarks for cell in figures(b))]

    def plan(passes, loaded, peak):
        return passes, f"{loaded / 1e9:.1f}", f"{peak / GIB:.1f}" if peak else ""
    return _table(
        ["", *(f"{b.title} {what}" for b in benchmarks for what in ("passes", "GB", "peak"))],
        [row("separate runs", lambda b: plan(len(b.scans), b.separate_loaded, None)),
         row("today's\N{NO-BREAK SPACE}fused\N{NO-BREAK SPACE}run", lambda b: plan(sum(b.today.passes.values()), b.today.loaded, None)),
         row("no held rows", lambda b: plan(
             sum(b.without_holds[0].values()), b.without_holds[1], b.peak_without_holds.peak)),
         row("new plan", lambda b: plan(len(b.passes), b.loaded, b.peak[0].peak))])


def _sides(benchmarks):
    return _table(["table", "M/N", "today's passes", "no held rows", *SIDES[:3], "held"],
                  [[f"{b.title} {t.name}", _m_n(t), t.today, t.without_holds,
                    *(t.sides.get(side, 0) for side in SIDES[:3]), t.held]
                   for b in benchmarks for t in b.large_tables])


def _smaller(b):
    rows = []
    for budget, chunk in SMALLER:
        plan = b.plan_at(budget * GIB, chunk * GIB)
        if len(plan.clusters) != 1 or plan.unfit:
            raise Unfit(f"{b.title}: the report says that {budget} GiB has one cluster")
        passes = plan.clusters[0].passes
        rows.append([budget, chunk, len(passes), f"{plan.loaded / 1e9:.1f}",
                     sum(len(p.read.chunks) for p in passes), f"{plan.clusters[0].peak / GIB:.1f}"])
    if rows[-1][2] != len(b.tables):
        raise Unfit(f"{b.title}: the report says that smaller chunks keep one pass per table")
    return _table(["budget, GiB", "chunk, GiB", "passes", "GB", "read calls", "peak, GiB"], rows)


def _fits_once(b, budget):
    if len(b.plan_at(budget * GIB, b.reads.chunk_bytes).clusters[0].passes) != len(b.tables):
        raise Unfit(f"{b.title}: the report says that {budget} GiB has one pass per table")
    return f"{budget} GiB"


def _peaks(benchmarks):
    rows = []
    for b in benchmarks:
        for what, one in (("new plan", b.peak[0]), ("no held rows", b.peak_without_holds)):
            p = one.parts
            rows.append([f"{b.title}, {what}: {one.table}",
                         *(f"{n / GIB:.1f}" for n in (p.stored, p.held, p.chunk)),
                         f"{p.outputs / GIB:.1f} ({p.query})", f"{p.total / GIB:.1f}"])
    return _table(["pass", "builds and states", "held rows", "chunk", "outputs", "peak"], rows)


def _masks(benchmarks):
    def cells(pair, shown):
        return shown(pair.without), shown(pair.masked), change(pair)
    return _table(["", "processing", "with masks", "change", "rows", "with masks", "change"],
                  [[b.title, *cells(b.processing, size), *cells(b.rows, count)] for b in benchmarks])


def _wrapped(block):
    """A paragraph or a list in lines of 100 characters, once its numbers are in. A term in bold
    stays on one line, so that a search finds it."""
    if block.startswith(("#", "|", "<")):
        return block
    block = re.sub(r"\*\*.*?\*\*", lambda m: m[0].replace(" ", "\0"), block)
    return "\n".join(textwrap.fill(" ".join(item.split()), 100, break_on_hyphens=False,
                                   subsequent_indent="  " if item.startswith("- ") else "")
                     for item in re.split(r"\n(?=- )", block.strip())).replace("\0", " ")


def render_report(tpch, tpcds):
    both = (tpch, tpcds)
    figures = {"h": _figures(tpch), "d": _figures(tpcds)}
    chunk = tpch.reads.chunk_bytes
    text = TEMPLATE.read_text().format(
        **figures, budget=gib(tpch.plan.budget), chunk=f"{chunk // GIB} GiB", runs=_runs(both),
        sides=_sides(both), smaller=_smaller(tpcds),
        tpch_least=_fits_once(tpch, TPCH_LEAST), peaks=_peaks(both), masks=_masks(both))
    return "\n\n".join(map(_wrapped, text.split("\n\n"))) + "\n"
