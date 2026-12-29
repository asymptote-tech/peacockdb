#!/usr/bin/env python3
"""The report `llm-wiki/reports/mask-join.md`, from `report.md.in`, the committed run's CSV and the
masks of the fused plans. Run it as `scripts/build-test.sh -- python3 scripts/mask_join/mask_report.py`.
"""

import pathlib
import re
import sys
import textwrap

from plan_masks import masks as plan_masks
from points import GRID, blocks, problems, read_rows

REPO = pathlib.Path(__file__).resolve().parents[2]
RUN = REPO / "llm-wiki" / "artifacts" / "mask-join" / "h100-cudf-25.02.csv"
REPORT = REPO / "llm-wiki" / "reports" / "mask-join.md"
TEMPLATE = pathlib.Path(__file__).parent / "report.md.in"
PLANS = REPO / "llm-wiki" / "artifacts" / "fused-plan"
RUNS = REPO / "llm-wiki" / "artifacts" / "fused-exec"
BENCHMARKS = {"tpch": "TPC-H", "tpcds": "TPC-DS", "clickbench": "ClickBench"}
STRINGS = {"off": "Without strings", "on": "With strings"}
GIB = 1 << 30
#: A variant is faster at a selectivity only by this part of the copy's time or more. The bound is
#: chosen, not measured. The grid ran once, in one session, so the spread between runs is not
#: measured, and copy always ran first.
BAND = 0.05


class Unfit(Exception):
    """The run does not fit a sentence of the template."""


def committed_masks():
    """The mask filters of each benchmark's fused plan, by its title."""
    return {title: plan_masks((PLANS / f"{ds}.txt").read_text(), (RUNS / f"{ds}.txt").read_text())
            for ds, title in BENCHMARKS.items()}


def _table(heads, rows, text_columns=1):
    """A markdown table. Every column after the first `text_columns` is numeric."""
    lines = [heads, ["---"] * text_columns + ["---:"] * (len(heads) - text_columns), *rows]
    return "\n".join(f"| {' | '.join(map(str, line))} |" for line in lines)


def _listed(words):
    words = list(words)
    return words[0] if len(words) == 1 else f"{', '.join(words[:-1])} and {words[-1]}"


def _size(rows):
    return f"{rows / 1e6:g}M"


def _range(values):
    lo, hi = f"{min(values):.2f}", f"{max(values):.2f}"
    return f"at {lo}" if lo == hi else f"from {lo} to {hi}"


class Run:
    """The blocks of a run without problems, and the figures that the report reads from them."""

    def __init__(self, rows, grid):
        found = problems(rows, grid)
        if found:
            raise Unfit("the run breaks the checks: " + "; ".join(found))
        self.grid, self.blocks = grid, blocks(rows)
        self.lowest, self.highest = grid.selectivities[0], grid.selectivities[-1]
        self.largest = [b for b in self.blocks if b.build_rows == max(grid.build_rows)]
        if any(p.ratio < 1 + BAND for b in self.blocks for p in b.points[:1]):
            raise Unfit(f"the copy is not faster in every block at {self.lowest:g}")
        for b in self.blocks:
            if len(b.crossings()) != 1:
                raise Unfit(f"build {b.build_rows} strings {b.strings} has {len(b.crossings())} "
                            f"crossings, and the report needs one")

    def at(self, s):
        return [p for b in self.blocks for p in b.points if p.selectivity == s]

    def copy_faster_up_to(self):
        """The highest selectivity of the grid up to which the copy is faster in every block."""
        out = None
        for s in self.grid.selectivities:
            if any(p.ratio < 1 + BAND for p in self.at(s)):
                break
            out = s
        return out

    def crossings(self, strings):
        return [b.crossings()[0] for b in self.blocks if b.strings == strings]

    def margins(self, s):
        """Per block, the median of mask less that of copy at selectivity `s`, over that of copy."""
        return [(b.median_at(s, "mask") - b.median_at(s, "copy")) / b.median_at(s, "copy")
                for b in self.blocks]

    def faster(self, s):
        """`mask`, `copy` or `depends`: the variant that is faster at selectivity `s` by `BAND` or
        more in every block."""
        margins = self.margins(s)
        if all(m <= -BAND for m in margins):
            return "mask"
        if all(m >= BAND for m in margins):
            return "copy"
        return "depends"

    def decided_by_strings(self, s):
        """True when the strings decide at selectivity `s`. With strings on, the mask is faster in
        every block, and with strings off the copy, both by `BAND` or more."""
        return all(m <= -BAND if b.strings == "on" else m >= BAND
                   for b, m in zip(self.blocks, self.margins(s)))


def _ratios(run):
    heads = ["selectivity"] + [f"{_size(b.build_rows)} {b.strings}" for b in run.blocks]
    rows = [[f"{s:g}"] + [f"{p.ratio:.2f}" for p in run.at(s)] for s in run.grid.selectivities]
    return _table(heads, rows)


def _ratio_text(run):
    low, high = [p.ratio for p in run.at(run.lowest)], [p.ratio for p in run.at(run.highest)]
    return (f"At a selectivity of {run.lowest:g}, the mask took {min(low):.1f} to {max(low):.1f} times "
            f"as long as the copy. Up to {run.copy_faster_up_to():g}, the copy was faster in every "
            f"block. At {run.highest:g}, the ratio was from {min(high):.2f} to {max(high):.2f}.")


def _crossings(run):
    sizes = sorted(run.grid.build_rows, reverse=True)
    cell = {(b.build_rows, b.strings): f"{b.crossings()[0]:.2f}" for b in run.blocks}
    return _table(["build"] + [f"strings {st}" for st in run.grid.strings],
                  [[_size(n)] + [cell[(n, st)] for st in run.grid.strings] for n in sizes])


def _crossing_sentence(run, strings):
    values = run.crossings(strings)
    word = "crossing was" if len(values) == 1 or _range(values).startswith("at ") else "crossings were"
    return f"{STRINGS[strings]}, the {word} {_range(values)}."


def _verdict_crossings(run):
    off, on = (_range(run.crossings(st)) for st in ("off", "on"))
    return (f"Without strings, the crossing was {off}, and with strings {on} (interpolated from "
            f"measured).")


def _largest_by(run, variant_of):
    """A table at the largest build size: a row per selectivity, `variant_of(row)` per variant and
    string setting."""
    heads = ["selectivity"] + [f"{v} {b.strings}" for b in run.largest for v in ("copy", "mask")]
    rows = [[f"{p.selectivity:g}"] + [variant_of(r) for p in points for r in (p.copy, p.mask)]
            for points in zip(*(b.points for b in run.largest))
            for p in points[:1]]
    return _table(heads, rows)


def _time_text(run):
    first = run.largest[0].points[0]
    return (f"The time of the copy grows with the kept rows. The mask joins all rows at every "
            f"selectivity. So at {first.selectivity:g} {STRINGS[run.largest[0].strings].lower()}, "
            f"the mask took {first.mask.median_ms:.1f} ms and the copy {first.copy.median_ms:.1f} ms.")


def _peak_spread(run):
    by = {}
    for b in run.blocks:
        for p in b.points:
            for r in (p.copy, p.mask):
                by.setdefault((b.strings, p.selectivity, r.variant), []).append(r.step_peak_bytes)
    most = max(max(v) - min(v) for v in by.values())
    if not most:
        return "The other build sizes have the same peaks, to the byte."
    return f"The peaks of the other build sizes differ from these by at most {most / GIB:.2f} GiB."


def _peak_text(run):
    points = [p for b in run.blocks for p in b.points]
    lower = sum(p.mask.step_peak_bytes < p.copy.step_peak_bytes for p in points)
    where = "every point" if lower == len(points) else f"{lower} of {len(points)} points"
    return f"The mask had the lower step peak at {where}."


def _spread(run):
    gap = max((r.median_ms - r.min_ms) / r.median_ms for b in run.blocks for p in b.points
              for r in (p.copy, p.mask))
    return (f"The times were stable: at every point and variant, the fastest of the five was within "
            f"{100 * gap:.1f}% of the median.")


def _counts(run, masks):
    """The mask filters, those that a join reads, and the count of each class of these. Mask
    faster and copy faster also have their least margin, over the class's filters and blocks."""
    joins = [m for m in masks if m.reader == "join"]
    by_class = {"mask": [], "copy": [], "depends": []}
    for m in joins:
        by_class[run.faster(m.selectivity)].append(min(abs(x) for x in run.margins(m.selectivity)))

    def least(margins):
        return f"{100 * min(margins):.1f}%" if margins else "-"
    return (len(masks), len(joins), len(by_class["mask"]), least(by_class["mask"]),
            len(by_class["copy"]), least(by_class["copy"]), len(by_class["depends"]))


def _masks(run, by_title):
    return _table(["benchmark", "mask filters", "read by a join", "mask faster", "least margin",
                   "copy faster", "least margin", "depends"],
                  [[title, *_counts(run, masks)] for title, masks in by_title.items()])


def _readers(by_title):
    titles = list(by_title)
    have = [f"{len(by_title[titles[0]])} mask filters on {titles[0]}"]
    have += [f"{len(by_title[t])} on {t}" for t in titles[1:]]
    aggregates = [str(sum(m.reader == "aggregate" for m in by_title[t])) for t in titles]
    return (f"The plans have {_listed(have)}. An aggregate reads {_listed(aggregates)} of them, and a "
            f"join the others.")


def _depends(run, by_title):
    sentences, every = [], []
    for title, masks in by_title.items():
        found = {}
        for m in masks:
            if m.reader == "join" and run.faster(m.selectivity) == "depends":
                found.setdefault(f"{m.selectivity:.4f}", []).append(m)
        if found:
            items = [f"{s} ({len(of)} filter{'s' if len(of) > 1 else ''})"
                     for s, of in sorted(found.items())]
            sentences.append(f"On {title}, the mask filters that depend on the block pass "
                             f"{_listed(items)} of their rows.")
            every += [m for of in found.values() for m in of]
    if not sentences:
        return "No mask filter depends on the block."
    if all(run.decided_by_strings(m.selectivity) for m in every):
        sentences.append("At each, the mask is faster with strings on and the copy with strings off, "
                         f"by a margin of {BAND:.0%} or more.")
    return " ".join(sentences)


def _verdict(run, by_title):
    high = max(p.ratio for p in run.at(run.lowest))
    first = (f"On an H100 with cuDF 25.02, the mask was faster only where the filter passes most "
             f"of its rows. {_verdict_crossings(run)} Up to {run.copy_faster_up_to():g}, "
             f"the copy was faster in every block, by up to {high:.1f} times at {run.lowest:g}. "
             f"{_peak_text(run)}")
    counted = [(title, _counts(run, masks)) for title, masks in by_title.items()]
    counted = [(title, c) for title, c in counted if c[1]]
    if not counted:
        return first
    joins = [f"{counted[0][1][1]} mask filters of {counted[0][0]}"]
    joins += [f"{c[1]} of {title}" for title, c in counted[1:]]
    mask, copy = _listed(str(c[2]) for _, c in counted), _listed(str(c[4]) for _, c in counted)
    return (f"{first}\n\nA join reads {_listed(joins)}. The mask was faster for {mask} of them, and "
            f"the copy for {copy} (interpolated from measured).")


def _points(run):
    rows = [[_size(b.build_rows), b.strings, f"{p.selectivity:g}", f"{p.copy.median_ms:.1f}",
             f"{p.mask.median_ms:.1f}", f"{p.ratio:.2f}", f"{p.copy.step_peak_bytes / GIB:.2f}",
             f"{p.mask.step_peak_bytes / GIB:.2f}"]
            for b in run.blocks for p in b.points]
    return _table(["build", "strings", "selectivity", "copy ms", "mask ms", "ratio", "copy GiB",
                   "mask GiB"], rows, text_columns=2)


def _hash_build(run):
    first = run.largest[0].points[0]
    return (f"The CSV gives one build of each variant's hash table. Copy's table is built first in "
            f"each block. At {_size(run.largest[0].build_rows)} rows, it took "
            f"{first.copy.hash_build_ms:.3f} ms, and mask's {first.mask.hash_build_ms:.3f} ms.")


def _wrapped(block):
    """A paragraph or a list in lines of 100 characters. A term in bold stays on one line, so that
    a search finds it."""
    if block.startswith(("#", "|", "<")):
        return block
    block = re.sub(r"\*\*.*?\*\*", lambda m: m[0].replace(" ", "\0"), block)
    return "\n".join(textwrap.fill(" ".join(item.split()), 100, break_on_hyphens=False,
                                   subsequent_indent="  " if item.startswith("- ") else "")
                     for item in re.split(r"\n(?=- )", block.strip())).replace("\0", " ")


def render_report(rows, by_title, grid=GRID):
    run = Run(rows, grid)
    sizes = sorted(grid.build_rows, reverse=True)
    text = TEMPLATE.read_text().format(
        band=f"{BAND:.0%}", probe=f"{grid.probe_rows:,}", builds=_listed(_size(n) for n in sizes),
        selectivities=_listed(f"{s:g}" for s in grid.selectivities), spread=_spread(run),
        largest=_size(sizes[0]), ratios=_ratios(run), ratio_text=_ratio_text(run),
        crossings=_crossings(run),
        crossing_text=" ".join(_crossing_sentence(run, st) for st in grid.strings),
        times=_largest_by(run, lambda r: f"{r.median_ms:.1f}"), time_text=_time_text(run),
        peaks=_largest_by(run, lambda r: f"{r.step_peak_bytes / GIB:.2f}"),
        peak_spread=_peak_spread(run), peak_text=_peak_text(run), readers=_readers(by_title),
        masks=_masks(run, by_title), depends=_depends(run, by_title),
        verdict=_verdict(run, by_title), points=_points(run), hash_build=_hash_build(run))
    return "\n\n".join(map(_wrapped, text.split("\n\n"))) + "\n"


def main():
    REPORT.write_text(render_report(read_rows(RUN.read_text()), committed_masks()))
    print(f"wrote {REPORT}")


if __name__ == "__main__":
    try:
        main()
    except Unfit as why:
        sys.exit(f"mask_report.py: {why}")
