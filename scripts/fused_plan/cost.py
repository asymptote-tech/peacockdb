"""Processing, and the rows handed to joins and aggregates, of one query under a set of masks.

Processing is `peacockdb_cost` without the loads: the bytes that each node gives, times the weight
of its kind in `testdata/cost_model.conf`.
"""

import sys
from functools import lru_cache

from masks import reader_of
from trees import REPO, SCAN

sys.path.insert(0, str(REPO / "scripts" / "exec_model" / "plans"))

import cost_model  # noqa: E402


@lru_cache(None)
def weights():
    return {kind: c.multiplier for c in cost_model.load().categories for kind in c.nodes}


def node_bytes(query, masks):
    """What each node of `query` gives, by its index: recorded, or under the masks."""
    out = {n.index: n.bytes for n in query.nodes}
    for mask in masks.values():
        out[mask.filter] = mask.bytes
        out.update(mask.projections)
    return out


def processing(query, masks):
    given = node_bytes(query, masks)
    return round(sum(weights()[n.kind] * given[n.index] for n in query.nodes if n.kind != SCAN))


def rows_handed(query, masks):
    """Rows that joins and aggregates are given, the rows that a mask hides included."""
    hidden = {}
    for mask in masks.values():
        reader = reader_of(query.nodes[mask.filter]).index
        hidden[reader] = hidden.get(reader, 0) + mask.hidden_rows
    return sum(sum(c.rows for c in n.children) + hidden.get(n.index, 0) for n in query.nodes
               if n.is_join or n.kind in ("GpuAggregate", "GpuAggregateBatches"))
