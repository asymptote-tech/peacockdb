"""The decoded bytes of each row group of a table, as `measure_sizes.py` read them from the file.

A fit over the recorded scans needs row groups of one size, with strings of one mean length. The
files of ClickBench have neither. A line of the input has a column, the bytes of a row, and 1 if the
column can be null. A string column also has the length of its strings in each row group.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Column:
    """`width` is the bytes of a row: of the value, or of the offset of a string. `text` has the
    length of the strings per row group."""
    width: int
    nullable: bool
    text: tuple = ()


class MeasuredTable:
    """What `widths.py` asks of a table, with the sizes of the file in place of a fit."""

    def __init__(self, group_rows, columns):
        self.group_rows, self.columns = group_rows, columns
        self.groups, self.rows = len(group_rows), sum(group_rows)
        self._known = {}

    def rows_in(self, groups):
        return sum(self.group_rows[g] for g in groups)

    def _column(self, name):
        if name not in self._known:
            c = self.columns[name]
            width = c.width + c.nullable / 8
            self._known[name] = [n * width + t for n, t in
                                 zip(self.group_rows, c.text or [0] * self.groups)]
        return self._known[name]

    def measure(self, columns):
        """The bytes per row group, and the factor 1. See `Widths.measure`."""
        key = frozenset(columns)
        if key not in self._known:
            self._known[key] = [sum(sizes) for sizes in
                                zip([0] * self.groups, *(self._column(c) for c in sorted(key)))]
        return self._known[key], 1

    def bytes(self, columns, groups):
        sizes, _ = self.measure(columns)
        return sum(sizes[g] for g in groups)

    def range(self, groups_per_column):
        """The lowest and the highest bytes are the same: nothing is open."""
        total = sum(self.bytes([c], groups) for c, groups in groups_per_column.items())
        return total, total


def render(group_rows, columns, comment):
    lines = [f"rows\t{' '.join(map(str, group_rows))}"]
    for name, c in columns.items():
        lines.append("\t".join([name, str(c.width), str(int(c.nullable)),
                                *([" ".join(map(str, c.text))] if c.text else [])]))
    return comment + "\n".join(lines) + "\n"


def parse(text):
    (_, rows), *lines = [line.split("\t") for line in text.splitlines() if not line.startswith("#")]
    return MeasuredTable([int(n) for n in rows.split()], {
        name: Column(int(width), nullable == "1", tuple(int(n) for n in " ".join(text).split()))
        for name, width, nullable, *text in lines})
