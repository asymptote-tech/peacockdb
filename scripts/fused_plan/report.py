"""The report: `report.md.in` with the figures of the three benchmarks filled in."""

import pathlib
import re
import textwrap
from types import SimpleNamespace

import trees
from masks import reader_of, reader_takes_mask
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


def _error(share):
    return f"{100 * share:.4f}%" if share >= 1e-6 else "0.0001%"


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
    if any(d.applied for _, d in b.drops):
        raise Unfit(f"{b.title}: the report says that an early drop is applied nowhere")


def _check_tpc(b):
    if not b.drops:
        raise Unfit(f"{b.title}: the report says that an early drop is legal")
    table = b.large_tables[0]
    reasons = [why for name, why in b.today.re_reads if name == table.name]
    if table.today != 1 + len(reasons) or not {*reasons} <= {"too large", "over budget"}:
        raise Unfit(f"{b.title}: the report gives other reasons for today's passes over {table.name}")


def _check_clickbench(b):
    if len(b.tables) != 1 or any(n.is_join for q in b.queries.values() for n in q.nodes):
        raise Unfit(f"{b.title}: the report says that it has one table and no join")
    if b.today or b.drops or b.filters["mask"]:
        raise Unfit(f"{b.title}: the report says that it has no fused run, early drop or mask")
    if b.peak[0].peak + b.repeated_states > b.plan.budget:
        raise Unfit(f"{b.title}: the report says that repeated groups fit the budget")


def _figures(b):
    _check_prose(b)
    peak, cluster = b.peak
    stored = cluster.stored_at_peak(peak)
    most = sorted(stored, key=lambda n: -stored[n])[:3]
    return dict(
        queries=len(b.running), calls=b.calls, separate_calls=b.separate_calls, loaded=size(b.loaded),
        load_share=_percent(b.load_share), error=_error(b.widths.largest_error()[0]),
        largest=" ".join((b.large_tables[0].name, _m_n(b.large_tables[0]))),
        room=gib(b.plan.budget - peak.peak),
        deciders=_joined([f"{n} ({gib(stored[n])})" for n in most]),
        masks=b.filters["mask"], at_build=b.filters["build side"], filters=sum(b.filters.values()),
        processing_masked=size(b.processing.masked),
        processing_change=change(b.processing), rows_change=change(b.rows),
        small=", ".join(f"{t.name} {_m_n(t)} ({t.today})" for t in b.tables.values() if not t.is_large))


def _tpc_figures(b):
    common = _figures(b)
    _check_tpc(b)
    largest, without = b.large_tables[0], b.without_holds[1]
    saver, saved = b.saved_by_query[0]
    return SimpleNamespace(
        **common, today_fewer=_percent(1 - b.today.loaded / b.separate_loaded),
        today_faster=_percent(1 - b.today.load_us / b.load_us), bound_high=size(b.lower_bound[1]),
        saves=size(b.today.loaded - b.loaded), order_saves=size(b.today.loaded - without),
        holds_save=size(without - b.loaded), holds_cost=gib(b.peak[0].peak - b.peak_without_holds.peak),
        today=largest.today, again=largest.today - 1,
        large_scans=sum(t.scans for t in b.large_tables),
        streamed=sum(t.sides.get(side, 0) for t in b.large_tables for side in ("probe", "aggregate")),
        droppable=_joined([f"`{table}`" for table, _ in b.drops]),
        droppable_most=_joined([f"{d.most:,} of {d.rows:,}" for _, d in b.drops]),
        first_saver=saver, first_saved=_percent(saved / (b.processing.without - b.processing.masked)))


def _clickbench_figures(b):
    common = _figures(b)
    _check_clickbench(b)
    (other, mode), = trees.OTHER_MODE[b.dataset].items()
    nullable = sum(reader_of(n).kind == "GpuAggregate" and not reader_takes_mask(n)
                   for q in b.queries.values() for n in q.nodes if n.kind == "GpuFilter")
    return SimpleNamespace(
        **common, separate=size(b.separate_loaded), other=other, mode=mode,
        columns=len(b.queries[other].scans[0].columns), without_other=size(b.loaded_without(other)),
        repeated=gib(b.repeated_states), repeated_peak=gib(b.peak[0].peak + b.repeated_states),
        nullable=nullable, copied=b.filters["other reader"] - nullable,
        dearer=b.filters["more bytes"])


def _runs(benchmarks):
    def row(name, figures):
        return [name, *(" / ".join(map(str, figures(b))) for b in benchmarks)]

    def gb(n):
        return f"{n / 1e9:.1f}"

    def today(b):
        return (sum(b.today.passes.values()), gb(b.today.loaded), "\N{EN DASH}") if b.today else ()
    return _table(
        ["", *(b.title for b in benchmarks)],
        [row("separate runs", lambda b: (len(b.scans), gb(b.separate_loaded), "\N{EN DASH}")),
         row("today's\N{NO-BREAK SPACE}fused\N{NO-BREAK SPACE}run", today),
         row("no held rows", lambda b: (sum(b.without_holds[0].values()), gb(b.without_holds[1]),
                                        f"{b.peak_without_holds.peak / GIB:.1f}")),
         row("new plan", lambda b: (len(b.passes), gb(b.loaded), f"{b.peak[0].peak / GIB:.1f}"))])


def _sides(benchmarks):
    return _table(["table", "M/N", "today's passes", "no held rows", *SIDES, "held"],
                  [[f"{b.title} {t.name}", _m_n(t), "" if t.today is None else t.today, t.without_holds,
                    *(t.sides.get(side, 0) for side in SIDES), t.held]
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
        plans = [("new plan", b.peak[0]), ("no held rows", b.peak_without_holds)]
        # Without a join, no plan holds rows.
        for what, one in plans if any(p.held for p in b.passes) else plans[:1]:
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


def render_report(tpch, tpcds, clickbench):
    every = (tpch, tpcds, clickbench)
    for b in every:
        # A benchmark planned from a sizes file has no time and no fused run to compare with.
        if b.load_share is None:
            raise Unfit(f"{b.title}: the report needs the recorded runs and their times")
    chunk = tpch.reads.chunk_bytes
    text = TEMPLATE.read_text().format(
        h=_tpc_figures(tpch), d=_tpc_figures(tpcds), c=_clickbench_figures(clickbench),
        budget=gib(tpch.plan.budget), chunk=f"{chunk // GIB} GiB", runs=_runs(every),
        sides=_sides(every), smaller=_smaller(tpcds), tpch_least=_fits_once(tpch, TPCH_LEAST),
        tpcds_least=f"{SMALLER[-1][0]} GiB", tpcds_chunk=f"{SMALLER[-1][1]} GiB",
        peaks=_peaks(every), masks=_masks(every))
    return "\n\n".join(map(_wrapped, text.split("\n\n"))) + "\n"
