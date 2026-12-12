"""C_out in bytes: a row's width (`row_width`), which `join_order.SetEstimates.cost` multiplies by a
set's rows for DPhyp, and a whole plan's cost (`plan_cost`), the bytes its joins emit, summed.

A join emits the rows `cardinality.estimate` gives it, each as wide as the columns it passes on
(its projection: what the plan needs above). A column is sized as `common.rs::
type_structural_size` sizes an Arrow column, plus a string's content — its mean length from the
sidecar, on its non-null rows; a string the plan computed has no length to go by and counts its
offset alone. Every term is a join's output, so weights per kind of call would cancel between
two orders: this cost needs no calibration, only estimates.
"""

from __future__ import annotations

import math

from .cardinality import Column, estimator
from ..plans.engine_plan import EngineNode, preorder
from .samples import Samples
from .stats import Statistics

JOINS = ("GpuHashJoin", "GpuNestedLoopJoin", "GpuCrossJoin")
#: bytes per value by Arrow type, as `type_structural_size` has them; a string's is its offset
_FIXED = {
    "Boolean": 1 / 8, "Int8": 1, "UInt8": 1, "Int16": 2, "UInt16": 2, "Int32": 4, "UInt32": 4,
    "Float32": 4, "Date32": 4, "Int64": 8, "UInt64": 8, "Float64": 8, "Date64": 8, "Timestamp": 8,
    "Utf8": 4, "Binary": 4, "LargeUtf8": 8, "LargeBinary": 8, "Decimal128": 16, "Decimal256": 32,
}


def whole(x: float) -> float:
    """`x` to a whole number, a half away from zero, as Rust's `f64::round`; an infinity as it is,
    which `round` would raise on."""
    if math.isinf(x):
        return x
    magnitude = abs(x)
    floor = math.floor(magnitude)
    return math.copysign(floor + (magnitude - floor >= 0.5), x)


def row_width(schema, columns: tuple[Column, ...]) -> float:
    """Bytes per row of a node whose output is `schema`, its columns as `cardinality` sees them."""
    width = 0.0
    for (_, type_text), column in zip(schema, columns):
        width += 1 / 8 + _FIXED[type_text.split("(")[0]]
        if column.stats is not None and column.stats.avg_bytes is not None:
            width += column.stats.avg_bytes * (1 - column.null_share)
    return width


def join_bytes(plan: EngineNode, stats: Statistics, samples: Samples | None = None,
               rounded: bool = False) -> dict[int, float]:
    """Each join's estimated output bytes, by `id(node)`; `rounded`, as the engine rounds: its whole
    rows times its row's width, to whole bytes."""
    estimates = estimator(plan, stats, samples=samples).estimates
    found = {}
    for node in preorder(plan):
        if node.kind in JOINS:
            here = estimates[id(node)]
            width = row_width(node.schema, here.columns)
            found[id(node)] = int(whole(whole(here.rows) * width)) if rounded else here.rows * width
    return found


def plan_cost(plan: EngineNode, stats: Statistics, samples: Samples | None = None, rounded: bool = False) -> float:
    """C_out in bytes: what the plan's joins emit, together."""
    return sum(join_bytes(plan, stats, samples, rounded).values())
