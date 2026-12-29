"""What the tests share: the import paths, and the CSV text of a run made up for a test."""

import pathlib
import sys

SCRIPTS = pathlib.Path(__file__).resolve().parents[2]
for path in (SCRIPTS / "exec_model" / "tests", SCRIPTS / "mask_join"):
    if str(path) not in sys.path:
        sys.path.insert(0, str(path))

from points import HEADER, Grid  # noqa: E402

#: A small grid: two build sizes, both string settings, three selectivities.
SMALL = Grid(1000, (100, 10), ("off", "on"), (0.1, 0.5, 0.9))


def copy_ms(build, strings, s):
    """A copy that costs in proportion to the kept rows."""
    return 1.0 + 10 * s


def mask_ms(build, strings, s):
    """A mask with a fixed cost, so that it is faster from a selectivity of 0.5 on."""
    return 6.0 + 0 * s


def csv_text(grid=SMALL, times=None, rows=None, skip=()):
    """The CSV of a run over `grid`. `times(variant, build, strings, s)` gives the median and
    `rows(variant, s)` the out rows; by default, `copy_ms`, `mask_ms` and s times the probe rows.
    A `(build, strings, s, variant)` in `skip` has no line."""
    times = times or (lambda v, b, st, s: (copy_ms if v == "copy" else mask_ms)(b, st, s))
    rows = rows or (lambda v, s: round(s * grid.probe_rows))
    lines = [HEADER]
    for b in grid.build_rows:
        for st in grid.strings:
            for s in grid.selectivities:
                for v in ("copy", "mask"):
                    if (b, st, s, v) in skip:
                        continue
                    ms = times(v, b, st, s)
                    lines.append(f"{grid.probe_rows},{b},{st},{s:g},{v},{rows(v, s)},{ms:.3f},"
                                 f"{ms - 0.01:.3f},0.5,{2000 if v == 'copy' else 1000},4096")
    return "\n".join(lines) + "\n"
