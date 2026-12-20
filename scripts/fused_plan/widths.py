"""The decoded bytes of columns, and the rows of a row group.

`sizes.py` has them for a table whose file was measured. For any other table they are fitted over
every recorded scan.

A tree gives bytes per scan. The fit takes one equation per set of columns: the widths of the set
add up to the bytes per row of its scans. Where the equations leave a width open, `range` gives the
lowest and the highest total. `width` then gives one set of widths per table, the one whose needed
columns take the fewest bytes. Columns that every scan reads together share their width equally.
"""

import itertools
from collections import defaultdict

import numpy as np

#: The rows of a full row group in the sf40 files of TPC-H and TPC-DS. Each file's last row group
#: holds the rest.
GROUP_ROWS = 122_880


def nnls(a, y):
    """Lawson and Hanson's non-negative least squares: the `x >= 0` with the least `|a x - y|`."""
    a, y = np.asarray(a, float), np.asarray(y, float)
    n = a.shape[1]
    x, free = np.zeros(n), np.zeros(n, bool)
    for _ in range(3 * n + 10):
        gradient = a.T @ (y - a @ x)
        if free.all() or gradient[~free].max() <= 1e-10 * max(1.0, np.abs(gradient).max()):
            break
        free[np.argmax(np.where(free, -np.inf, gradient))] = True
        while True:
            z = np.zeros(n)
            z[free] = np.linalg.lstsq(a[:, free], y, rcond=None)[0]
            if (z[free] > 0).all():
                x = z
                break
            negative = free & (z <= 0)
            x = x + np.min(x[negative] / (x[negative] - z[negative])) * (z - x)
            free &= x > 1e-12
    return x


def vertices(a, y):
    """Every corner of the set `x >= 0, a x = a x0`, with `x0` the fit of `y`. A total over the
    widths has its lowest and highest values at corners."""
    x0 = nnls(a, y)
    _, singular, vt = np.linalg.svd(a)
    null = vt[int((singular > 1e-9 * singular.max()).sum()):].T
    out = [x0]
    for bound in itertools.combinations(range(len(x0)), null.shape[1]):
        rows = list(bound)
        if not rows or abs(np.linalg.det(null[rows])) < 1e-12:
            continue
        x = x0 + null @ np.linalg.solve(null[rows], -x0[rows])
        if x.min() >= -1e-9 * max(1.0, x0.max()):
            out.append(np.maximum(x, 0))
    return out


class _Table:
    def __init__(self, scans, group_rows):
        self.groups = 1 + max(max(s.row_groups) for s in scans)
        self.rows = max(s.rows for s in scans)
        #: The rows of each row group, by its number.
        self.group_rows = [group_rows] * (self.groups - 1)
        self.group_rows.append(self.rows - sum(self.group_rows))
        equations = defaultdict(list)
        for s in scans:
            if s.columns:
                equations[frozenset(s.columns)].append(s.bytes / s.rows)
        sets = list(equations)
        together = defaultdict(list)
        for c in sorted(set().union(*sets)):
            together[tuple(c in one for one in sets)].append(c)
        #: Columns that every scan reads together are one unknown, and share its width equally.
        self.unknown = {c: (i, len(cs)) for i, cs in enumerate(together.values()) for c in cs}
        a = np.array(list(together), float).T
        self.corners = vertices(a, [np.mean(equations[one]) for one in sets])
        needed = defaultdict(set)
        for s in scans:
            for c in s.columns:
                needed[c].update(s.row_groups)
        weights = self.weights({c: self.rows_in(gs) for c, gs in needed.items()})
        self.low = min(self.corners, key=lambda x: float(weights @ x))

    def rows_in(self, groups):
        return sum(self.group_rows[g] for g in groups)

    def measure(self, columns):
        return self.group_rows, sum(self.width(c) for c in columns)

    def bytes(self, columns, groups):
        return self.rows_in(groups) * sum(self.width(c) for c in columns)

    def range(self, groups_per_column):
        weights = self.weights({c: self.rows_in(gs) for c, gs in groups_per_column.items()})
        totals = [float(weights @ x) for x in self.corners]
        return min(totals), max(totals)

    def weights(self, per_column):
        out = np.zeros(1 + max(i for i, _ in self.unknown.values()))
        for c, weight in per_column.items():
            i, sharers = self.unknown[c]
            out[i] += weight / sharers
        return out

    def width(self, column):
        i, sharers = self.unknown[column]
        return float(self.low[i]) / sharers


class Widths:
    """Rows and bytes of every table that `scans` read. `measured` has the tables whose sizes come
    from a file."""

    def __init__(self, scans, group_rows=GROUP_ROWS, measured=None):
        by_table = defaultdict(list)
        for s in scans:
            by_table[s.table].append(s)
        self._scans = [s for s in scans if s.columns]
        measured = measured or {}
        self._tables = {t: measured[t] if t in measured else _Table(ss, group_rows)
                        for t, ss in by_table.items()}
        for s in scans:
            if self.rows(s.table, s.row_groups) != s.rows:
                raise ValueError(f"{s.query}: the row groups of {s.table} do not hold its rows")

    def table_rows(self, table):
        return self._tables[table].rows

    def group_count(self, table):
        return self._tables[table].groups

    def group_rows(self, table):
        """The rows of each row group of `table`, by its number."""
        return self._tables[table].group_rows

    def rows(self, table, groups):
        return self._tables[table].rows_in(groups)

    def measure(self, table, columns):
        """A number per row group, and a factor. The bytes of `columns` in some row groups are the sum
        of their numbers, times the factor."""
        return self._tables[table].measure(columns)

    def bytes(self, table, columns, groups):
        return self._tables[table].bytes(columns, groups)

    def range(self, table, groups_per_column):
        """The lowest and the highest bytes of the row groups of each column."""
        return self._tables[table].range(groups_per_column)

    def largest_error(self):
        """`(error, query, table)`: the largest gap between a scan and its size here, as a share."""
        return max((abs(self.bytes(s.table, s.columns, s.row_groups) / s.bytes - 1), s.query, s.table)
                   for s in self._scans)
