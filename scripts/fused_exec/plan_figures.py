"""The loaded bytes, the processing and the peak of a committed plan over a set of trees. The trees
are the recorded ones, or those with the sizes that the executor measured.

Each pass of the plan runs again over the trees, as the planner's search runs one
(`scripts/fused_plan/cluster.py`). The masks are those that the holds of the plan allow.
"""

from dataclasses import dataclass

from cluster import Cluster
from cost import processing
from flow import Flow
from masks import choose_masks
from passes import Tables
from text import parse


@dataclass(frozen=True)
class PlanFigures:
    loaded: int
    processing: int
    peak: int


def plan_figures(text, queries, widths):
    """`queries` has a `trees.Query` per query of the plan `text`; `widths` sizes their tables."""
    plan = parse(text)
    for one in (one for c in plan.clusters for one in c.passes):
        if one.drop.get("applied") == "yes":
            # An applied drop changes the masks (`planner._finished`), which this replay leaves out.
            raise ValueError(f"pass over {one.table}: the figures take no applied drop")
    tables = Tables(widths, plan.chunk)
    loaded = processed = peak = 0
    for parsed in plan.clusters:
        flows = {name: Flow(queries[name]) for name in parsed.queries}
        cluster, held = Cluster(flows, tables), {name: {} for name in flows}
        state = cluster.start
        for one in parsed.passes:
            hold = frozenset((s.query, s.scan) for s in one.scans if s.held)
            done = cluster.run(state, one.table, hold)
            fed = {(s.query, s.scan) for s in one.scans if not s.held}
            if set(done.fed) != fed:
                raise ValueError(f"pass over {one.table}: the trees feed {sorted(done.fed)}, and "
                                 f"the plan {sorted(fed)}")
            state, loaded, peak = done.state, loaded + done.read.bytes, max(peak, done.peak)
            for (name, number), point in done.points.items():
                held[name][number] = point.passed
        processed += sum(processing(flow.query, choose_masks(flow, held[name]))
                         for name, flow in flows.items())
    return PlanFigures(loaded, processed, peak)
