"""The pandas join backend — the build side set once, the probe side streamed.

Three executors, one per plan node: `HashJoin` (`GpuHashJoin`, nine join types, with an
optional residual), `CrossJoin` (`GpuCrossJoin`) and `NestedLoopJoin` (`GpuNestedLoopJoin`,
nine join types over a predicate). On the wire all three are one `CudfJoin` answered by the
device's join session, and each executor here answers its calls as the session does: one
answer per probe batch, then a finish for the five types `join_types.needs_finish` names.

Per call and at finish, by family:

| type | per probe call | at finish |
|---|---|---|
| INNER | matches | nothing |
| RIGHT (build is left) | matches + this batch's unmatched probe rows | nothing |
| RIGHT_SEMI / RIGHT_ANTI | this batch's probe rows with / without a match | nothing |
| LEFT / FULL | matches (+ unmatched probe rows for FULL) | unmatched build rows, null-padded |
| LEFT_SEMI / LEFT_ANTI / LEFT_MARK | nothing | build rows with / without a match, or all plus `mark` |
| CROSS | build × probe batch | nothing |

A residual is part of each pair's match, never a filter after it: a pair it rejects is no
match, so an outer type pads that row and a semi or anti type counts it unmatched.

The probe-local half of that table is not a convention: with the build side complete, a
probe row that matched nothing in this batch matched nothing anywhere, so its emission is
decided locally. The build-preserving half is the opposite claim, which is why it needs a
finish pass. "Which build rows matched across every probe batch" is a boolean array over the
build frame, as the session's `matched` column is.

**Null key equality is explicit**, because pandas and SQL disagree: `merge` matches NaN
keys to each other. With `null_equals_null=False` a row with any null key matches nothing,
implemented by holding those rows out of the merge and treating them as unmatched. The flag
is one rule for every type, anti and mark included.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np
import pandas as pd

from ..engine.batch import CallStats
from ..engine.executors import JoinExecutor
from . import join_types as J
from .frame import PandasBatch, concatenate, empty_frame, no_scratch, scratch_of, normalize
from .join_types import JoinType, joined_names, joined_projection

#: suffix the probe side wears inside a merge, so a shared column name cannot collapse two
#: columns into one. The wire keeps both and lets `projection` choose; so does this.
_PROBE_TAG = "__p"
#: output rows / probe rows — the ratio `CardinalityEstimator` returns in gpu_rule.rs.
#: 1.0 is what the constant estimator gives today (#19).
TRIVIAL_FANOUT = 1.0
#: the two row-id marker columns the merged frame carries, int64 each
_MARKER_BYTES_PER_ROW = 16

_BUILD_KEY = "__build_row__"
_PROBE_KEY = "__probe_row__"


#: cuDF's hash table per build row, charged resident; it covers the per-call hash RightSemi and
#: RightAnti make under a crossing residual (`HASH_TABLE_BYTES_PER_ROW` in
#: `peacockdb-core/src/plan/join.rs`, join-rewrite-design.md §4.3)
HASH_TABLE_BYTES_PER_ROW = 16


def output_scratch(build_bytes: int, build_rows: int, fanout: float, n_rows: int, n_bytes: int,
                   distinct_key_width: int) -> int:
    """The frame a probe call makes: `n_rows × fanout` rows of a probe row, a build row and a
    marker, and the batch's keys taken distinct at `distinct_key_width` bytes a row. The build is
    resident and the probe batch in flight, so neither is counted here.

    The merged frame is sized by the *output* cardinality, which the signature cannot
    derive — but it does not have to. `fanout` is a node property the optimizer supplies at
    plan time and the executor is constructed with, so the estimate is already in `&self`
    by the time this is called. That is what keeps the trait unchanged while the model
    stays correct.
    """
    if n_rows == 0:
        return 0
    per_row = n_bytes / n_rows + build_bytes / max(1, build_rows) + _MARKER_BYTES_PER_ROW
    return int(n_rows * fanout * per_row) + n_rows * distinct_key_width


class _PandasJoin(JoinExecutor):
    """What the three share: the build frame, the residency it is, and the call protocol.

    Every probe streams, so the protocol is one answer per `probe_and_fetch` and the
    family's own rows at `finish_and_fetch`. Residency is the build and what the session holds
    beside it (`plan::session_bytes`); a call's scratch is the output it makes and its own
    transients (join-rewrite-design.md §4.3).
    """

    #: the column a LEFT_MARK finish appends to the build rows
    MARK = "mark"

    def __init__(self, name: str, fanout: float):
        self.name = name
        self.fanout = fanout
        self.build: pd.DataFrame | None = None
        self.probe_calls = 0
        self._probe_columns: list[str] | None = None

    def _build_bytes(self) -> int:
        return 0 if self.build is None else int(self.build.memory_usage(index=False, deep=True).sum())

    def resident_bytes(self) -> int:
        if self.build is None:
            return 0
        return self._build_bytes() + self._session_bytes(len(self.build))

    def _session_bytes(self, rows: int) -> int:
        """What the session holds beside a build of `rows` rows: nothing, for a cross join."""
        return 0

    def _per_call_key_width(self) -> int:
        """The bytes a probe row's keys take distinct per call: none, unless a type says so."""
        return 0

    def scratch_bytes(self, n_rows: int, n_bytes: int) -> int:
        build_rows = len(self.build) if self.build is not None else 0
        return output_scratch(self._build_bytes(), build_rows, self.fanout, n_rows, n_bytes,
                              self._per_call_key_width())

    def set_build(self, batch: PandasBatch | None) -> CallStats:
        """`None` where the build lane received no batch, which only `Fidelity.ENGINE`'s
        accumulators leave: an empty build side, typed by `_empty_build`."""
        if self.build is not None:
            raise AssertionError(f"{self.name}: set_build called twice")
        self.build = self._take_build(self._empty_build() if batch is None else batch.consume())
        return no_scratch()   # the build frame becomes residency, not scratch

    def _empty_build(self) -> pd.DataFrame:
        raise AssertionError(f"{self.name}: no batch to build from, and no build schema to type an empty one")

    def owes_nothing(self) -> bool:
        """The build side holds no row and the type answers nothing over one."""
        return len(self.build) == 0 and self.join_type in J.EMPTY_BUILD_OWES_NOTHING

    def _take_build(self, frame: pd.DataFrame) -> pd.DataFrame:
        return frame.copy()

    def _take_probe(self, frame: pd.DataFrame) -> pd.DataFrame:
        return frame

    def probe_and_fetch(self, batch: PandasBatch):
        if self.build is None:
            raise AssertionError(f"{self.name}: probed before set_build")
        self.probe_calls += 1
        probe = self._take_probe(batch.consume())
        self._probe_columns = list(probe.columns)
        self._transients = []
        frames = self._probe(probe)
        return (
            [PandasBatch(self._emit(f), f"({self.name}#{self.probe_calls}⋈{batch.tag})")
             for f in frames],
            scratch_of(*self._transients),
        )

    def finish_and_fetch(self):
        outputs = self._finish()
        # Nothing stays resident after the finish, so the accountant can drop this executor.
        self.build = None
        return [PandasBatch(self._emit(f), f"({self.name}⋈finish)") for f in outputs], no_scratch()

    def _emit(self, frame: pd.DataFrame) -> pd.DataFrame:
        """An output frame as the node hands it on."""
        return frame

    def _probe(self, probe: pd.DataFrame) -> list[pd.DataFrame]:
        raise NotImplementedError

    def _finish(self) -> list[pd.DataFrame]:
        return []


class HashJoin(_PandasJoin):
    """`GpuHashJoin`: equi-join on key pairs, with an optional residual filter."""

    def __init__(
        self,
        join_type: JoinType,
        build_keys: list[str],
        probe_keys: list[str],
        null_equals_null: bool = False,
        name: str = "join",
        fanout: float = TRIVIAL_FANOUT,
        probe_schema: list[str] | None = None,
        residual=None,
        residual_crosses: bool = False,
        distinct_key_width: int = 0,
    ):
        super().__init__(name, fanout)
        if len(build_keys) != len(probe_keys):
            raise ValueError("join key lists must have equal length")
        self.join_type = join_type
        self.build_keys = build_keys
        self.probe_keys = probe_keys
        self.null_equals_null = null_equals_null
        #: the probe side's declared columns — consulted only when an outer finish must
        #: null-pad columns no probe batch ever showed it
        self.probe_schema = probe_schema
        #: a residual (non-equi) predicate over the joined row, as `CudfJoin.filter`
        self.residual = residual
        #: whether a conjunct of the residual reads both sides or neither (`engine_ir.residual_crosses`)
        self.residual_crosses = residual_crosses
        #: `engine_ir.distinct_key_width`: the keys a semi or anti session takes distinct, a row
        self.distinct_key_width = distinct_key_width
        self.matched: np.ndarray | None = None

    def _take_build(self, frame: pd.DataFrame) -> pd.DataFrame:
        build = frame.copy()
        build[_BUILD_KEY] = np.arange(len(frame))
        self.matched = np.zeros(len(frame), dtype=bool)
        return build

    def _session_bytes(self, rows: int) -> int:
        """`plan::session_bytes` for a keyed join: the hash table; RightSemi and RightAnti's
        distinct build keys where no residual conjunct reads both sides; a byte a row of `matched`
        for the five types that finish."""
        distinct = 0
        if self.join_type in (JoinType.RIGHT_SEMI, JoinType.RIGHT_ANTI) and not self.residual_crosses:
            distinct = int(self.build[self.build_keys].memory_usage(index=False, deep=True).sum())
        return HASH_TABLE_BYTES_PER_ROW * rows + distinct + (rows if J.needs_finish(self.join_type) else 0)

    def _per_call_key_width(self) -> int:
        """`call_bytes`: a type that finishes takes each probe batch's keys distinct, the left
        semi family's alone with a width."""
        return self.distinct_key_width if J.needs_finish(self.join_type) else 0

    # -- probe -------------------------------------------------------------------

    def _probe(self, probe: pd.DataFrame) -> list[pd.DataFrame]:
        pairs = self._matching_pairs(probe)
        self._transients = [pairs]
        if len(pairs):
            self.matched[pairs[_BUILD_KEY].to_numpy()] = True

        if self.join_type in J.FINISH_ONLY:
            return []       # the call exists to update `matched`, nothing else
        if self.join_type in (JoinType.RIGHT_SEMI, JoinType.RIGHT_ANTI):
            hit = probe.index.isin(pairs[_PROBE_KEY].to_numpy())
            keep = hit if self.join_type is JoinType.RIGHT_SEMI else ~hit
            return [normalize(probe[keep])]

        matches = self._joined(pairs, probe.columns)
        if self.join_type in (JoinType.INNER, JoinType.LEFT):
            return [matches]
        # RIGHT / FULL: this batch's unmatched probe rows, build columns null-padded.
        # Batch-local, because the build side is complete before the first probe call.
        unmatched = probe[~probe.index.isin(pairs[_PROBE_KEY].to_numpy())]
        if not len(unmatched):
            return [matches]
        padded = pd.DataFrame(
            {column: np.nan for column in self._build_columns().columns}, index=unmatched.index
        )
        for column in probe.columns:
            padded[f"{column}{_PROBE_TAG}"] = unmatched[column]
        return [normalize(concatenate([matches, self._joined(padded, probe.columns)]))]

    def _matching_pairs(self, probe: pd.DataFrame) -> pd.DataFrame:
        """Every (build row, probe row) the join matches — keys, then the residual.

        The probe side is renamed before the merge so that both sides' columns survive
        even when they share a name. That is what the wire does — a join's output is
        `[left_cols…, right_cols…]` and `TableResult` allows two columns called `k` — and
        it is the join's `projection` that decides which of them the query sees.
        """
        probe = probe.rename(columns={c: f"{c}{_PROBE_TAG}" for c in probe.columns})
        probe[_PROBE_KEY] = np.arange(len(probe))
        probe_keys = [f"{k}{_PROBE_TAG}" for k in self.probe_keys]
        # Rows whose key is null are held OUT of the merge rather than dropped, so an
        # outer type can still emit them as unmatched. That is the whole difference
        # between null_equals_null false and true.
        if self.null_equals_null:
            build_live, probe_live = self.build, probe
        else:
            build_live = self.build[self.build[self.build_keys].notna().all(axis=1)]
            probe_live = probe[probe[probe_keys].notna().all(axis=1)]
        pairs = build_live.merge(
            probe_live, how="inner", left_on=self.build_keys, right_on=probe_keys
        )
        if self.residual is not None and len(pairs):
            keep = self.residual.evaluate(self._untagged(pairs, probe.columns))
            pairs = pairs[keep.fillna(False).astype(bool).to_numpy()]
        return pairs

    def _untagged(self, frame: pd.DataFrame, tagged_probe_columns) -> pd.DataFrame:
        """The joined row under its own column names — what a residual filter reads.

        On the wire the filter's `ColumnRef`s index a private intermediate schema and
        `filter_columns` maps each back to a (side, ordinal); here the same mapping is by
        name, per the prototype's expression IR (`expressions.py`).
        """
        renamed = {c: c[: -len(_PROBE_TAG)] for c in tagged_probe_columns if c.endswith(_PROBE_TAG)}
        return frame.rename(columns=renamed)

    def _joined(self, pairs: pd.DataFrame, probe_columns) -> pd.DataFrame:
        """`[build…, probe…]` cut down by the join's `projection`, named as the query sees it.

        The same rule the wire states as `CudfJoin.projection`, by name rather than ordinal.
        """
        build_names = list(self._build_columns().columns)
        probe_names = list(probe_columns)
        keys = [
            (build_names.index(b), probe_names.index(p))
            for b, p in zip(self.build_keys, self.probe_keys)
        ]
        columns = build_names + [f"{c}{_PROBE_TAG}" for c in probe_names]
        wanted = joined_projection(build_names, probe_names, keys, self.join_type)
        out = pairs[[columns[i] for i in wanted]]
        out.columns = joined_names(build_names, probe_names, keys, self.join_type)
        return normalize(out)

    # -- finish ------------------------------------------------------------------

    def _finish(self) -> list[pd.DataFrame]:
        """The build rows by whether any probe batch matched them."""
        if not J.needs_finish(self.join_type):
            return []
        build = self._build_columns()
        if self.join_type is JoinType.LEFT_SEMI:
            return [normalize(build[self.matched])]
        if self.join_type is JoinType.LEFT_ANTI:
            return [normalize(build[~self.matched])]
        if self.join_type is JoinType.LEFT_MARK:
            return [normalize(build.assign(**{self.MARK: self.matched}))]
        # LEFT / FULL: unmatched build rows, probe columns null-padded.
        out = build[~self.matched]
        for column in self._pad_columns(build):
            out = out.assign(**{column: np.nan})
        return [normalize(out)]

    def _build_columns(self) -> pd.DataFrame:
        return normalize(self.build.drop(columns=[_BUILD_KEY]))

    def _pad_columns(self, build: pd.DataFrame) -> list[str]:
        """The probe columns an outer finish must null-pad.

        Learned from the first probe batch; a probe lane that never produced one falls back
        to the declared `probe_schema`. Without either the output's shape would silently
        depend on whether a probe batch happened to arrive, so the miss is loud.
        """
        probe_columns = self._probe_columns
        if probe_columns is None:
            if self.probe_schema is None:
                raise ValueError(
                    f"{self.name}: a {self.join_type.name} finish saw no probe batch and "
                    "has no probe_schema — the probe columns to null-pad are unknown"
                )
            probe_columns = list(self.probe_schema)
        keys = [
            (list(build.columns).index(b), probe_columns.index(p))
            for b, p in zip(self.build_keys, self.probe_keys)
        ]
        names = joined_names(list(build.columns), probe_columns, keys, self.join_type)
        return [c for c in names if c not in list(build.columns)]


class CrossJoin(_PandasJoin):
    """`GpuCrossJoin` — build × probe batch, one output per call, nothing at finish. Inner
    only: a predicate-free join of any other type is a nested loop over the literal true."""

    join_type = JoinType.INNER

    def __init__(self, name: str = "cross_join", fanout: float = TRIVIAL_FANOUT):
        super().__init__(name, fanout)

    def _probe(self, probe: pd.DataFrame) -> list[pd.DataFrame]:
        return [normalize(self.build.merge(probe, how="cross"))]


class NestedLoopJoin(_PandasJoin):
    """`GpuNestedLoopJoin` — every pair of build row and probe row, kept where the
    predicate holds. `predicate=None` is the literal `true` a predicate-free join of any
    type but Inner carries, which is what makes a Left over an empty probe pad every row.

    Every type streams, as the hash join's do: a batch's pairs are decided by (the whole
    build, this batch), and the five types that finish read the `matched` flags the batches
    set. Columns are named as `merge(how="cross")` names them, pads included.
    """

    def __init__(
        self,
        join_type: JoinType,
        predicate,
        name: str = "nlj",
        fanout: float = TRIVIAL_FANOUT,
    ):
        super().__init__(name, fanout)
        self.join_type = join_type
        self.predicate = predicate
        self.matched: np.ndarray | None = None
        #: the crossed frame's column names, learned from the first probe batch
        self._names: list[str] | None = None

    def _take_build(self, frame: pd.DataFrame) -> pd.DataFrame:
        self.matched = np.zeros(len(frame), dtype=bool)
        return normalize(frame.copy())

    def _session_bytes(self, rows: int) -> int:
        """`plan::session_bytes` for a nested loop: no hash table, `matched` where the type finishes."""
        return rows if J.needs_finish(self.join_type) else 0

    def _probe(self, probe: pd.DataFrame) -> list[pd.DataFrame]:
        probe = normalize(probe)
        crossed = self.build.merge(probe, how="cross")
        self._transients = [crossed]
        self._names = list(crossed.columns)
        if self.predicate is None:
            keep = np.ones(len(crossed), dtype=bool)
        else:
            keep = self.predicate.evaluate(crossed).fillna(False).astype(bool).to_numpy()
        # A cross merge is build-row-major: pair i is (i // len(probe), i % len(probe)).
        self.matched[np.repeat(np.arange(len(self.build)), len(probe))[keep]] = True
        hit = np.isin(np.arange(len(probe)), np.tile(np.arange(len(probe)), len(self.build))[keep])

        if self.join_type in J.FINISH_ONLY:
            return []
        if self.join_type is JoinType.RIGHT_SEMI:
            return [normalize(probe[hit])]
        if self.join_type is JoinType.RIGHT_ANTI:
            return [normalize(probe[~hit])]
        matches = normalize(crossed[keep])
        if self.join_type in (JoinType.INNER, JoinType.LEFT) or hit.all():
            return [matches]
        # RIGHT / FULL: this batch's unmatched probe rows, build columns null-padded.
        width = len(self.build.columns)
        padded = pd.DataFrame({c: np.nan for c in self._names[:width]}, index=range((~hit).sum()))
        for name, column in zip(self._names[width:], probe.columns):
            padded[name] = probe[column][~hit].to_numpy()
        return [concatenate([matches, padded])]

    def _finish(self) -> list[pd.DataFrame]:
        """The build rows by whether any probe batch's pair matched them."""
        if not J.needs_finish(self.join_type):
            return []
        if self.join_type is JoinType.LEFT_SEMI:
            return [normalize(self.build[self.matched])]
        if self.join_type is JoinType.LEFT_ANTI:
            return [normalize(self.build[~self.matched])]
        if self.join_type is JoinType.LEFT_MARK:
            return [normalize(self.build.assign(**{self.MARK: self.matched}))]
        # LEFT / FULL: unmatched build rows, probe columns null-padded.
        if self._names is None:
            raise ValueError(
                f"{self.name}: a {self.join_type.name} finish saw no probe batch, so the "
                "probe columns to null-pad are unknown"
            )
        width = len(self.build.columns)
        out = normalize(self.build[~self.matched])
        out.columns = self._names[:width]
        return [out.assign(**{c: np.nan for c in self._names[width:]})]


def own_output(join_type: JoinType, build_width: int, probe_width: int) -> tuple[int | None, ...]:
    """What a join emits before its projection, as positions in `[build…, probe…]`: build
    alone for a left semi or anti join, build and the mark (`None`) for a mark join, probe
    alone for a right semi or anti join, both sides otherwise."""
    build = tuple(range(build_width))
    probe = tuple(range(build_width, build_width + probe_width))
    if join_type in (JoinType.LEFT_SEMI, JoinType.LEFT_ANTI):
        return build
    if join_type is JoinType.LEFT_MARK:
        return build + (None,)
    if join_type in (JoinType.RIGHT_SEMI, JoinType.RIGHT_ANTI):
        return probe
    return build + probe


@dataclass(frozen=True)
class Positional:
    """An engine join's columns, which it addresses by position.

    `joined` names the build columns and then the probe columns — unique across both sides,
    which is what lets a residual read two columns both called `k` — and the join renames
    its inputs to them on arrival. `projection` picks, by ordinal, from the join type's own
    output — `[build…, probe…]`, or build alone for LEFT_SEMI/ANTI, build and the mark for
    LEFT_MARK, probe alone for RIGHT_SEMI/ANTI — and `output` names what it picked.
    """

    joined: tuple[str, ...]
    build_width: int
    projection: tuple[int, ...] | None
    output: tuple[str, ...]
    #: the build columns' dtypes, which type an empty build side where its lane got no batch
    build_dtypes: tuple[str, ...] | None = None


class _PositionalMixin:
    """Renames the inputs to `Positional.joined` and shapes every output frame."""

    #: never one of `joined`, which are an engine schema's names
    MARK = "__mark__"

    def _take_build(self, frame: pd.DataFrame) -> pd.DataFrame:
        names = self.columns.joined[: self.columns.build_width]
        return super()._take_build(frame.set_axis(list(names), axis=1))

    def _empty_build(self) -> pd.DataFrame:
        if self.columns.build_dtypes is None:
            return super()._empty_build()
        names = self.columns.joined[: self.columns.build_width]
        return empty_frame(dict(zip(names, self.columns.build_dtypes)))

    def _take_probe(self, frame: pd.DataFrame) -> pd.DataFrame:
        return frame.set_axis(list(self.columns.joined[self.columns.build_width :]), axis=1)

    def _emit(self, frame: pd.DataFrame) -> pd.DataFrame:
        picked = frame if self.columns.projection is None else frame.iloc[:, list(self.columns.projection)]
        return normalize(picked.set_axis(list(self.columns.output), axis=1))


class PositionalHashJoin(_PositionalMixin, HashJoin):
    """`HashJoin` over an engine plan's positions: keys and residual in `joined` names."""

    def __init__(self, columns: Positional, *args, **kwargs):
        self.columns = columns
        super().__init__(*args, probe_schema=list(columns.joined[columns.build_width :]), **kwargs)


class PositionalNestedLoopJoin(_PositionalMixin, NestedLoopJoin):
    def __init__(self, columns: Positional, *args, **kwargs):
        self.columns = columns
        super().__init__(*args, **kwargs)


class PositionalCrossJoin(_PositionalMixin, CrossJoin):
    def __init__(self, columns: Positional, *args, **kwargs):
        self.columns = columns
        super().__init__(*args, **kwargs)
