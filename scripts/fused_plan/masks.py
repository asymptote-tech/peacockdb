"""Which filters write a mask in place of a copy of their rows, and what that costs and saves."""

from dataclasses import dataclass

from columns import NOT_NULL, output_columns
from flow import is_build
from memory import COLUMNS

#: Hash joins that drop a probe row with a null key when nulls compare unequal.
DROPS_HIDDEN = frozenset({"Inner", "LeftSemi", "LeftAnti", "Left", "LeftMark", "RightSemi"})


@dataclass(frozen=True)
class Mask:
    """`projections` has the bytes that each projection above the filter gives when it computes
    every row. `saved` is the processed bytes that the mask removes."""
    filter: int
    bytes: int
    projections: tuple
    hidden_rows: int
    saved: int


def reader_takes_mask(node):
    """The mask table: true when the reader of `node` drops the rows that a mask hides."""
    reader = node.parent
    if reader is None or is_build(node):
        return False
    if reader.kind == "GpuHashJoin":
        return (reader.fields["join_type"] in DROPS_HIDDEN
                and reader.fields.get("null_equals_null") != "true")
    if reader.kind in ("GpuAggregate", "GpuAggregateBatches"):
        # A grouping set puts nulls in the keys itself, and a group-by that skips them loses it.
        return "grouping_sets" not in reader.fields and all(map(_never_null, _keys(reader, node)))
    if reader.kind == "GpuProject":
        return reader_takes_mask(reader)
    return False


def _keys(aggregate, below):
    columns = output_columns(below)
    return [columns[int(item.rpartition("@")[2])] for item in aggregate.items("group_by")]


def _never_null(column):
    return column.base in NOT_NULL and not column.nullable


def _projections(node):
    out = []
    while node.parent.kind == "GpuProject":
        node = node.parent
        out.append(node)
    return out


def reader_of(node):
    """The node that uses the mask of the filter `node`: the first one above its projections."""
    return (_projections(node) or [node])[-1].parent


def _mask(node, rows):
    """The mask of the filter `node` over `rows` rows, or None when it does not cost fewer bytes."""
    above = _projections(node)
    if above and not node.rows:
        return None  # no row was recorded, so the width of the projected rows is not known
    wide = tuple((p.index, round(p.bytes * rows / node.rows)) for p in above)
    size = -(-rows // 8)
    saved = node.bytes - size - sum(b for _, b in wide) + sum(p.bytes for p in above)
    return Mask(node.index, size, wide, rows - node.rows, saved) if saved > 0 else None


def choose_masks(flow, held, given=None):
    """The masks of a query, by the index of the filter. `held` has, per scan whose rows are held,
    the number of joins that they pass before they stop, or `COLUMNS`. `given` has, per scan of a
    pass with an early drop, the rows that the scan gets."""
    rows = {flow.scans[n].source.index: got for n, got in (given or {}).items()}
    stopped = {flow.scans[n].builds[passed].node.parent.index
               for n, passed in held.items() if passed != COLUMNS}
    out = {}
    for node in flow.query.nodes:
        if node.kind != "GpuFilter" or not reader_takes_mask(node):
            continue
        if reader_of(node).index in stopped:
            continue
        below = node.children[0]
        mask = _mask(node, rows.get(below.index, below.rows))
        if mask:
            out[node.index] = mask
    return out
