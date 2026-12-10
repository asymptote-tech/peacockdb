"""The loader, and the row-group → (partition, batch) policy it executes.

`partition_row_groups` is a prototype of the planner's row-group mapping
(`planner/translator/scan_mapping/partition.rs`): one pure function, computed once at plan time,
whose output everything else consumes verbatim. Its row groups stand in for parquet's — the
shape of the mapping is what matters, not where the rows came from. An engine plan brings the
real ones instead: its mapping numbers a file's own row groups, whose sizes `row_group_ranges`
turns into rows.
"""

from __future__ import annotations

import random

import pandas as pd

from ..engine.executors import SourceExecutor
from .frame import PandasBatch, no_scratch


def split_row_groups(total_rows: int, rows_per_group: int) -> list[tuple[int, int]]:
    """Cut a table into row groups: (start, length) pairs, file order."""
    if rows_per_group <= 0:
        raise ValueError("rows_per_group must be positive")
    return [
        (start, min(rows_per_group, total_rows - start))
        for start in range(0, total_rows, rows_per_group)
    ]


def row_group_ranges(row_counts: list[int]) -> list[tuple[int, int]]:
    """A file's row groups as (start, length) pairs over its rows, file order."""
    ranges, start = [], 0
    for count in row_counts:
        ranges.append((start, count))
        start += count
    return ranges


def partition_row_groups(
    row_groups: list[tuple[int, int]],
    n_partitions: int,
    target_batch_rows: int | None,
) -> list[list[list[int]]]:
    """survivors → partitions → batches → row-group indices.

    Policy, matching the spec: survivors split into `n_partitions` contiguous chunks
    balanced by row count; within a chunk, consecutive row groups are packed greedily
    while the running row count stays under target. A single row group over target still
    becomes its own batch — one row group is the minimum granularity, and the planner
    always produces a plan (the accountant owns the runtime consequence, #142).
    `target_batch_rows=None` is batching off: one batch per chunk.
    """
    if not row_groups:
        raise ValueError("empty survivor set: the caller must decide what an empty scan means")
    if n_partitions < 1:
        raise ValueError("n_partitions must be at least 1")

    total = sum(length for _, length in row_groups)
    chunks: list[list[int]] = []
    taken = 0
    index = 0
    for part in range(n_partitions):
        # Balance by rows, not by group count: the remaining rows split over the
        # remaining partitions.
        remaining_parts = n_partitions - part
        want = (total - taken + remaining_parts - 1) // remaining_parts
        chunk: list[int] = []
        got = 0
        while index < len(row_groups) and (got < want or not chunk):
            chunk.append(index)
            got += row_groups[index][1]
            index += 1
            if got >= want:
                break
        chunks.append(chunk)
        taken += got
    # Any tail from integer division lands in the last non-empty chunk.
    while index < len(row_groups):
        chunks[-1].append(index)
        index += 1

    partitions: list[list[list[int]]] = []
    for chunk in chunks:
        if target_batch_rows is None:
            partitions.append([list(chunk)] if chunk else [])
            continue
        batches: list[list[int]] = []
        current: list[int] = []
        rows = 0
        for group in chunk:
            if current and rows + row_groups[group][1] > target_batch_rows:
                batches.append(current)
                current, rows = [], 0
            current.append(group)
            rows += row_groups[group][1]
        if current:
            batches.append(current)
        partitions.append(batches)
    return partitions


def drain_lanes(
    mapping: list[list[list[int]]], lanes: "tuple[int, ...] | set[int]"
) -> list[list[list[int]]]:
    """Move the named lanes' batches elsewhere, leaving those lanes with nothing to emit.

    A lane can end up empty for reasons the planner does not control — a filter that keeps
    nothing, a hash that lands no key there, a table with fewer row groups than lanes — so
    an empty lane is an ordinary shape, not an error. This makes one on demand: the rows
    still come out, they just all come out somewhere else.
    """
    named = {lane for lane in lanes if 0 <= lane < len(mapping)}
    kept = [lane for lane in range(len(mapping)) if lane not in named]
    if not kept:
        raise ValueError("every lane cannot be empty: the rows have to go somewhere")
    out = [list(batches) for batches in mapping]
    for lane in sorted(named):
        out[kept[0]].extend(out[lane])
        out[lane] = []
    return out


class TableSource(SourceExecutor):
    """Reads one lane's batches out of a frame, per the partitioner's mapping.

    `empty_probability` makes the lane emit zero-row batches between its real ones. Those
    are not a test artefact: a filter that keeps nothing produces exactly this, and it is
    the input every downstream operator is least likely to have been written for. The
    injections are bounded (one per real batch plus one tail) so the lane still terminates,
    and driven by a seeded generator so a failure reproduces.
    """

    def __init__(
        self,
        frame: pd.DataFrame,
        row_groups: list[tuple[int, int]],
        batches: list[list[int]],
        name: str,
        lane: int,
        empty_probability: float = 0.0,
        seed: int = 0,
        exact_groups: bool = False,
    ):
        self.frame = frame
        self.exact_groups = exact_groups
        self.row_groups = row_groups
        self.batches = list(batches)
        self.name = name
        self.lane = lane
        self.emitted = 0
        self.empty_probability = empty_probability
        self.injected = 0
        self._budget = len(self.batches) + 1
        self._rng = random.Random(seed) if empty_probability > 0 else None
        #: the next batch's rows, fetched ahead of its decode
        self._fetched: pd.DataFrame | None = None
        #: how many times a batch's row groups were read — once each, fetched ahead or not
        self.reads = 0

    def resident_bytes(self) -> int:
        return 0  # the source holds no state between calls; the table is the input

    def scratch_bytes(self, n_rows: int, n_bytes: int) -> int:
        if self.emitted >= len(self.batches):
            return 0
        rows = sum(self.row_groups[g][1] for g in self.batches[self.emitted])
        return rows * max(1, len(self.frame.columns)) * 8

    def next_batch(self):
        if self._inject_empty():
            self.injected += 1
            tag = f"{self.name}.p{self.lane}.empty{self.injected}"
            return PandasBatch(self.frame.iloc[0:0], tag), no_scratch()
        if not self._remains():
            return None
        piece = self._fetched if self._fetched is not None else self._piece()
        self._fetched = None
        tag = f"{self.name}.p{self.lane}.b{self.emitted}"
        self.emitted += 1
        return PandasBatch(piece, tag), no_scratch()   # the slice is the output

    def max_batches(self) -> int:
        """Its batches, and the empty ones it may inject between and after them."""
        return len(self.batches) + (self._budget if self._rng is not None else 0)

    def can_prefetch(self) -> bool:
        return self._fetched is None and self._remains()

    def prefetch(self) -> int:
        self._fetched = self._piece()
        return int(self._fetched.memory_usage(index=False, deep=True).sum())

    def _remains(self) -> bool:
        return self.emitted < len(self.batches)

    def _piece(self) -> pd.DataFrame:
        self.reads += 1
        groups = self.batches[self.emitted]
        if self.exact_groups and groups != list(range(groups[0], groups[-1] + 1)):
            # A pruned mapping's batch can skip a group, and cuDF's reader takes the list as is.
            return pd.concat([self.frame.iloc[self.row_groups[g][0]:sum(self.row_groups[g])] for g in groups])
        # The planner's batches hold contiguous groups, so one slice suffices. A pruned one read
        # this way also reads what it skipped, as FULL's goldens have it.
        start = self.row_groups[groups[0]][0]
        stop = self.row_groups[groups[-1]][0] + self.row_groups[groups[-1]][1]
        return self.frame.iloc[start:stop]

    def _inject_empty(self) -> bool:
        """Bounded, so the lane still terminates however the generator falls."""
        if self._rng is None or self.injected >= self._budget:
            return False
        return self._rng.random() < self.empty_probability


class MemorySource(SourceExecutor):
    """One lane of a materialization kept from a stopped run: its one batch, emitted once, or
    none for a lane held as None, which got nothing under `Fidelity.ENGINE`. It holds the batch
    until then — on the device that is the handle the replan was handed."""

    def __init__(self, frame: pd.DataFrame | None, name: str, lane: int):
        self.frame, self.name, self.lane = frame, name, lane
        self.emitted = frame is None

    def resident_bytes(self) -> int:
        return 0 if self.emitted else int(self.frame.memory_usage(index=False, deep=True).sum())

    def scratch_bytes(self, n_rows: int, n_bytes: int) -> int:
        return 0

    def next_batch(self):
        if self.emitted:
            return None
        self.emitted = True
        return PandasBatch(self.frame, f"{self.name}.p{self.lane}"), no_scratch()

    def max_batches(self) -> int:
        return 1
