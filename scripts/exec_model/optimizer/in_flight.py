"""Dynamic filters in flight: one pass, inside the run, as the engine has them (`design.md`,
"Filters in flight"). `InFlight` is an `AdaptiveDriver` observer: at each `BuildDone` it reduces
the build's keys to a `KeySummary` for every candidate of that join (builds admitted as
`Builds.FILTERED_OR_JOINED`), keeps the row groups of each candidate's scan the keys can meet and
swaps the scan's mapping where that drops a group. A scan several builds reach keeps the
intersection of their survivors, laid out by the mode's batch rule (`dynamic_filters.remap`). A
scan the driver will not swap — started, or outside the join's probe region — keeps its mapping
with the reason recorded; every scan of the region is recorded, as `.survivors.txt` prints it.
"""

from __future__ import annotations

import json
from dataclasses import dataclass

import pandas as pd

from ..plans import engine_ir
from ..plans.engine_expr import parse_join_keys
from ..plans.engine_plan import EngineNode, preorder
from .dynamic_filters import Batching, Builds, KeySummary, candidates, remap, row_group_survives, summarize
from .cost import whole
from .multijoin import loader_ordinal


@dataclass(frozen=True)
class ScanFate:
    """A scan of a join's probe region at its `BuildDone`: its loader's ordinal, whether it had
    started, and — where the build's keys reached it — the row groups it reads after, or why it
    could not be swapped."""

    ordinal: int
    started: bool
    survivors: tuple[int, ...] | None = None
    skipped: str | None = None


@dataclass(frozen=True)
class BuildRecord:
    """One `BuildDone`: the build by its loaders' ordinals, its key columns, its estimated and true
    rows, whether a node outside the builds and their joins had started anywhere in the plan (the
    test a stop reads, `AdaptiveDriver.extraction`), and every scan of its probe region."""

    build: tuple[int, ...]
    keys: tuple[str, ...]
    estimated: int
    rows: int
    outside_started: bool
    scans: tuple[ScanFate, ...]


class InFlight:
    """The observer over `plan`, the tree the driver runs: `estimates` are its estimator's, by `id`
    of the node, `batching` the mode's. Without `filtering` it records each build and swaps nothing,
    as stage O does."""

    def __init__(self, plan: EngineNode, tables, batching: Batching, estimates: dict, filtering: bool = True):
        self.tables, self.batching, self.estimates = tables, batching, estimates
        self._candidates: dict[int, list] = {}
        for candidate in candidates(plan, tables, Builds.FILTERED_OR_JOINED) if filtering else ():
            self._candidates.setdefault(id(candidate.join), []).append(candidate)
        #: each scan's mapping as it now stands, by `id` of the scan
        self._mappings: dict[int, list] = {}
        self.records: list[BuildRecord] = []
        #: candidates whose keys were applied to their scan, and scans whose mapping a swap narrowed
        self.filters = self.pruned = 0

    def __call__(self, driver, event, lanes: list[pd.DataFrame | None]) -> None:
        join, side = event.join, event.join.children[0]
        frames = [frame for frame in lanes if frame is not None]
        kept: dict[int, set[int]] = {}
        scans: dict[int, EngineNode] = {}
        for candidate in self._candidates.get(id(join), []):
            column = engine_ir.frame_names([name for name, _ in side.schema])[candidate.build_key.index]
            summary = summarize(pd.concat([frame[column] for frame in frames]) if frames else pd.Series([]))
            mapping = self._mappings.get(id(candidate.scan), _planned(candidate.scan))
            held = {g for lane in mapping for batch in lane for g in batch}
            kept[id(candidate.scan)] = kept.get(id(candidate.scan), held) & self._surviving(candidate, summary, held)
            scans[id(candidate.scan)] = candidate.scan
            self.filters += 1
        fates = {}
        for key, scan in scans.items():
            mapping = self._mappings.get(key, _planned(scan))
            held = sorted({g for lane in mapping for batch in lane for g in batch})
            survivors = sorted(kept[key])
            reason = None
            if len(survivors) < len(held):
                groups = remap(mapping, survivors, self.tables.row_counts(scan.fields["table"]), self.batching)
                reason = driver.swap(join, scan, groups)
                if reason is None:
                    self._mappings[key] = groups
                    self.pruned += 1
            fates[key] = (tuple(survivors) if reason is None else None, reason)
        region = [node for node in preorder(join.children[1]) if node.kind == "GpuLoadParquet"]
        self.records.append(BuildRecord(
            tuple(sorted(node.ordinal for node in preorder(side) if node.kind == "GpuLoadParquet")),
            _keys(join), int(whole(self.estimates[id(side)].rows)), event.rows, driver.extraction() is None,
            tuple(ScanFate(loader_ordinal(scan), driver.engine_ids[id(scan)] in driver.started, *fates.get(id(scan), ()))
                  for scan in region)))

    def _surviving(self, candidate, summary: KeySummary, held: set[int]) -> set[int]:
        if summary.null and candidate.join.fields.get("null_equals_null") == "true":
            # A NULL build key matches the NULL probe keys any row group may hold.
            return held
        ranges = self.tables.column_ranges(candidate.scan.fields["table"], candidate.column)
        return {g for g in held if row_group_survives(ranges[g], summary)}


def _planned(scan: EngineNode) -> list:
    return json.loads(scan.fields["partition_groups"])


def _keys(join: EngineNode) -> tuple[str, ...]:
    """The build side's key columns, by name; none for a join without keys."""
    if join.kind != "GpuHashJoin":
        return ()
    names = [name for name, _ in join.children[0].schema]
    return tuple(names[build.index] for build, _ in parse_join_keys(join.fields["on"]))
