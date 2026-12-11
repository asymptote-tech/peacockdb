"""C_out in bytes: a row's width (`row_width`), which `join_order.SetEstimates.cost` multiplies by a
set's rows for DPhyp, and a whole plan's cost (`plan_cost`), the bytes its joins emit, summed. A
column is sized as `common.rs::type_structural_size` sizes an Arrow column, plus a string's mean
length from the sidecar on its non-null rows; a string the plan computed counts its offset alone.
Every term is a join's output, so weights per kind of call would cancel between two orders. A
plan's estimated cost (`estimated_cost`), which a pre-run's bound compares, is every node's bytes
weighted as `cost_model.conf` weighs a run's.
"""

from __future__ import annotations

import math

from .cardinality import Column, Estimate, estimator
from ..plans.cost_model import FREE, CostModel, RunCost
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
               rounded: bool = False, known: dict[str, Estimate] | None = None,
               overlay: dict[int, Estimate] | None = None) -> dict[int, float]:
    """Each join's estimated output bytes, by `id(node)`; `rounded`, as the engine rounds: its whole
    rows times its row's width, to whole bytes."""
    estimates = estimator(plan, stats, known, samples, overlay=overlay).estimates
    found = {}
    for node in preorder(plan):
        if node.kind in JOINS:
            here = estimates[id(node)]
            width = row_width(node.schema, here.columns)
            found[id(node)] = int(whole(whole(here.rows) * width)) if rounded else here.rows * width
    return found


def plan_cost(plan: EngineNode, stats: Statistics, samples: Samples | None = None, rounded: bool = False,
              known: dict[str, Estimate] | None = None, overlay: dict[int, Estimate] | None = None) -> float:
    """C_out in bytes: what the plan's joins emit, together."""
    return sum(join_bytes(plan, stats, samples, rounded, known, overlay).values())


def estimated_cost(plan: EngineNode, stats: Statistics, model: CostModel, samples: Samples | None = None,
                   known: dict[str, Estimate] | None = None, overlay: dict[int, Estimate] | None = None) -> int:
    """The plan's cost as `model` prices a run of it, every node at its estimate: its whole rows
    times its row's width to whole bytes, as `prototype-widths` rounds a batch, weighted by its kind's
    category. An unload's row is its input's, which it hands on."""
    estimates = estimator(plan, stats, known, samples, overlay=overlay).estimates
    counted = [0] * len(model.categories)
    for node in preorder(plan):
        if node.kind in FREE:
            continue
        here = estimates[id(node)]
        width = row_width(node.schema or node.children[0].schema, here.columns)
        counted[model.category_of(node.kind, "estimated cost")] += int(whole(whole(here.rows) * width))
    return RunCost(tuple(c.multiplier for c in model.categories), tuple(counted)).total
