"""The early drop: a pass throws away the rows that no query needs, before any query gets them.

It is legal when every scan of the pass, the held ones included, has a filter directly on its rows.
It is a property of the pass and not of the table. One scan alone does not need it, because its own
filter does the same. No tree records the union of the filters, so the kept rows have two bounds.
The plan uses the upper one, so no figure is better than the bounds allow.
"""

from dataclasses import dataclass
from fractions import Fraction

#: The drop is applied when at most less than this share of the rows stays. It tests each filter on
#: each row, and copies the kept rows of every column. Below a half, that copy is less than half of
#: the chunk, and each query is given fewer than half of the rows. The value is a choice, not a
#: measurement.
DROP_BELOW = Fraction(1, 2)


@dataclass(frozen=True)
class Drop:
    """`least` are the rows of the largest filter, and `most` those of all filters, or all rows if
    that is fewer. `bytes` is the copy of `most` rows."""
    rows: int
    least: int
    most: int
    bytes: int

    @property
    def applied(self):
        return self.most < DROP_BELOW * self.rows

    def given(self, scan):
        """The most rows that `scan` gets after the drop."""
        return min(self.most, scan.rows)


def copied(scans, chunk):
    """The bytes of `chunk` that an applied drop copies. A filter keeps its rows evenly over the row
    groups that its scan reads, and the chunk has some of those groups."""
    kept = sum(Fraction(s.parent.rows * rows, s.rows) for s, rows in zip(scans, chunk.scan_rows) if rows)
    return round(min(kept, chunk.rows) * chunk.bytes / chunk.rows)


def early_drop(scans, read):
    """The drop that a pass over `scans` could make, or None where a query needs every row."""
    if len(scans) < 2 or any(s.parent.kind != "GpuFilter" for s in scans):
        return None
    kept = [s.parent.rows for s in scans]
    rows = sum(c.rows for c in read.chunks)
    most = min(rows, sum(kept))
    # Where row groups have different columns, the kept rows can all be among the widest ones.
    widest = max(Fraction(c.bytes, c.rows) for c in read.chunks if c.rows)
    return Drop(rows, max(kept), most, min(read.bytes, round(most * widest)))
