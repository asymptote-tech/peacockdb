"""The CSV of a run of the mask-join program, read into blocks. Also the checks of the committed
run, which `llm-wiki/reports/mask-join.md` names in its Appendix C.

A **point** is one build size, string setting and selectivity, with its `copy` row and its `mask`
row. A **block** is the points of one build size and string setting. The columns are those of
`cpp/benchmarks/mask_join/README.md`.
"""

import csv
from dataclasses import dataclass

HEADER = ("probe_rows,build_rows,strings,selectivity,variant,out_rows,median_ms,min_ms,"
          "hash_build_ms,step_peak_bytes,resident_bytes")
VARIANTS = ("copy", "mask")
#: How far the out rows of a point may be from its selectivity times the probe rows, as a part of
#: the probe rows.
ROWS_TOLERANCE = 0.001


@dataclass(frozen=True)
class Row:
    probe_rows: int
    build_rows: int
    strings: str
    selectivity: float
    variant: str
    out_rows: int
    median_ms: float
    min_ms: float
    hash_build_ms: float
    step_peak_bytes: int
    resident_bytes: int

    @property
    def point(self):
        return self.probe_rows, self.build_rows, self.strings, self.selectivity


_TYPES = (int, int, str, float, str, int, float, float, float, int, int)


def read_rows(text):
    lines = text.splitlines()
    if not lines or lines[0] != HEADER:
        raise ValueError(f"the CSV's header is not the program's: {lines[0] if lines else 'none'}")
    rows = []
    for number, fields in enumerate(csv.reader(lines[1:]), start=2):
        if len(fields) != len(_TYPES):
            raise ValueError(f"line {number} has {len(fields)} fields, not {len(_TYPES)}")
        rows.append(Row(*(t(v) for t, v in zip(_TYPES, fields))))
    return rows


@dataclass(frozen=True)
class Grid:
    probe_rows: int
    build_rows: tuple
    strings: tuple
    selectivities: tuple

    def points(self):
        return {(self.probe_rows, b, st, s) for b in self.build_rows for st in self.strings
                for s in self.selectivities}


#: The grid of the committed run.
GRID = Grid(240_000_000, (60_000_000, 6_000_000, 1_000_000, 100_000), ("off", "on"),
            (0.01, 0.05, 0.1, 0.2, 0.35, 0.5, 0.9, 0.99))


def _name(point):
    probe, build, strings, s = point
    return f"probe {probe} build {build} strings {strings} selectivity {s:g}"


def _by_point(rows):
    out = {}
    for r in rows:
        out.setdefault(r.point, []).append(r)
    return out


def problems(rows, grid=GRID):
    """What the rows break of the spec's checks, a line each: the variants of each point, their
    out rows, and the grid."""
    out = []
    by_point = _by_point(rows)
    for point, of in by_point.items():
        variants = sorted(r.variant for r in of)
        if variants != list(VARIANTS):
            out.append(f"{_name(point)}: {', '.join(variants)} in place of one copy and one mask")
            continue
        copy, mask = sorted(of, key=lambda r: r.variant)
        if copy.out_rows != mask.out_rows:
            out.append(f"{_name(point)}: copy gives {copy.out_rows} rows and mask {mask.out_rows}")
        probe, s = point[0], point[3]
        for r in (copy, mask):
            if abs(r.out_rows - s * probe) > ROWS_TOLERANCE * probe:
                out.append(f"{_name(point)}: {r.variant} gives {r.out_rows} rows, more than "
                           f"{ROWS_TOLERANCE * probe:g} from {s * probe:g}")
    out += [f"{_name(p)}: no row, and the grid has it" for p in sorted(grid.points() - set(by_point))]
    out += [f"{_name(p)}: not a point of the grid" for p in sorted(set(by_point) - grid.points())]
    return out


@dataclass(frozen=True)
class Point:
    selectivity: float
    copy: Row
    mask: Row

    @property
    def ratio(self):
        """The median of mask over the median of copy."""
        return self.mask.median_ms / self.copy.median_ms

    @property
    def difference(self):
        """The median of mask less the median of copy, in ms."""
        return self.mask.median_ms - self.copy.median_ms


@dataclass(frozen=True)
class Block:
    build_rows: int
    strings: str
    points: tuple  # by selectivity, the lowest first

    def crossings(self):
        """The selectivities where the two variants take the same time. Each is a point with equal
        medians, or the linear interpolation between two points where `difference` changes sign."""
        out = []
        for a, b in zip(self.points, self.points[1:]):
            if a.difference == 0:
                out.append(a.selectivity)
            elif a.difference * b.difference < 0:
                out.append(a.selectivity + (b.selectivity - a.selectivity) * a.difference
                           / (a.difference - b.difference))
        if self.points[-1].difference == 0:
            out.append(self.points[-1].selectivity)
        return out

    def median_at(self, s, variant):
        """The median of `variant` at selectivity `s`, by linear interpolation between the points
        around it. Below the first point it is that point's, and above the last point the last
        one's."""
        def of(p):
            return getattr(p, variant).median_ms
        first, last = self.points[0], self.points[-1]
        if s <= first.selectivity:
            return of(first)
        for a, b in zip(self.points, self.points[1:]):
            if s <= b.selectivity:
                return of(a) + (of(b) - of(a)) * (s - a.selectivity) / (b.selectivity - a.selectivity)
        return of(last)


def blocks(rows):
    """The blocks of `rows`, from the largest build size, strings off before on. Each point must
    have one row of each variant: `problems` names those that do not."""
    by_block = {}
    for point, of in _by_point(rows).items():
        variants = {r.variant: r for r in of}
        if len(of) != len(VARIANTS) or set(variants) != set(VARIANTS):
            raise ValueError(f"{_name(point)}: the run has problems; `problems` names them")
        by_block.setdefault((point[1], point[2]), []).append(
            Point(point[3], variants["copy"], variants["mask"]))
    return [Block(build, strings, tuple(sorted(points, key=lambda p: p.selectivity)))
            for (build, strings), points in sorted(by_block.items(),
                                                   key=lambda item: (-item[0][0], item[0][1]))]
