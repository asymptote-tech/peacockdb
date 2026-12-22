"""The rows and bytes of a node's output, as the engine charges them (`common.rs`,
`type_structural_size`).

Each column takes a validity bitmap of one bit per row, and its values. A value takes the width of
its type, and a boolean one bit. A string takes the bytes of its text, and an offset of 4 bytes per
row and one more. The layout is that of the node's total rows, whatever its batches. A masked batch
counts the rows that its mask passes.
"""

import polars as pl

from exprs import MASK, frame_name


def price(schema, rows):
    """The bytes of `rows` rows of `schema`, less the text of its strings."""
    return sum(_structural(t, rows) for _, t in schema)


def _structural(t, rows):
    bitmap = -(-rows // 8)
    if t.kind == "boolean":
        return bitmap * 2
    if t.kind == "string":
        return bitmap + (rows + 1) * 4
    return bitmap + rows * t.width


class Tally:
    """The batches of one node: `rows`, `hidden` (rows that a mask hides) and `bytes`."""

    def __init__(self, schema):
        self.schema = schema
        self.rows = self.hidden = self.content = 0
        self.strings = [frame_name(at) for at, (_, t) in enumerate(schema) if t.kind == "string"]

    def add(self, frame):
        if MASK in frame.columns:
            passed = frame[MASK].sum()
            self.hidden += frame.height - passed
            frame = frame.filter(pl.col(MASK))
        self.rows += frame.height
        if self.strings and frame.height:
            sums = frame.select(pl.col(c).str.len_bytes().sum() for c in self.strings).row(0)
            self.content += sum(s or 0 for s in sums)

    @property
    def bytes(self):
        return price(self.schema, self.rows) + self.content
