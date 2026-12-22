"""The joins: hash, nested loop and cross, of every join type.

The first child is the build side, as DataFusion's left. A frame of the join holds the build
columns and then the probe columns, `c0`, `c1`, …. A pair matches when its keys are equal and the
residual `filter=` holds. A null key matches only under `null_equals_null=true`. A Left, Full,
LeftSemi, LeftAnti or LeftMark join gives build rows at its end, from the matches of all probe rows.
"""

import polars as pl

from engine_types import parse_type
from exprs import BOOLEAN, MASK, Scope, compile_expr, frame_name
from scripts.exec_model.plans import engine_expr as E

#: Join types whose own output is the build side alone, or the probe side alone.
BUILD_ONLY = frozenset({"LeftSemi", "LeftAnti", "LeftMark"})
PROBE_ONLY = frozenset({"RightSemi", "RightAnti"})
#: Join types that give the unmatched build rows at their end.
BUILD_AT_END = frozenset({"Left", "Full"})
#: Join types that give the unmatched probe rows with each batch.
PROBE_KEPT = frozenset({"Right", "Full"})
MARK = parse_type("Boolean")


def own_output(join_type, build, probe):
    """The columns that a join gives before its projection."""
    if join_type in ("LeftSemi", "LeftAnti"):
        return list(build)
    if join_type == "LeftMark":
        return list(build) + [("mark", MARK)]
    if join_type in PROBE_ONLY:
        return list(probe)
    return list(build) + list(probe)


class Join:
    """A join node. `set_build` takes the whole build side. `probe` takes one batch of the probe
    side, and gives its output. `finish` gives what the join keeps to its end."""

    def __init__(self, node, inputs):
        self.node = node
        self.kind = node.kind
        self.join_type = node.fields.get("join_type", "Inner")
        self.build_schema, self.probe_schema = inputs
        self.width = len(self.build_schema)
        joined = list(self.build_schema) + list(self.probe_schema)
        self.keys = []
        if "on" in node.fields:
            scope = Scope(joined, build=self.width)
            for b, p in E.parse_join_keys(node.fields["on"]):
                self.keys.append((scope.column(_side(b, "build")).expr.meta.output_name(),
                                  scope.column(_side(p, "probe")).expr.meta.output_name()))
        self.filter = None
        text = node.fields.get("filter")
        if text is not None and text != "true":
            self.filter = compile_expr(E.parse_expr(text), Scope(joined, build=self.width), BOOLEAN).expr
        self.null_equal = node.fields.get("null_equals_null") == "true"
        own = own_output(self.join_type, self.build_schema, self.probe_schema)
        self.own = own
        if "projection" in node.fields:
            picks = []
            for ref in E.parse_columns(node.fields["projection"]):
                have = own[ref.index][0] if ref.index < len(own) else "past the end"
                if have != ref.name:
                    raise ValueError(f"{self.kind} projection `{ref.name}@{ref.index}` is "
                                     f"`{have}` of {[n for n, _ in own]}")
                picks.append(ref.index)
        else:
            picks = list(range(len(own)))
        self.picks = picks
        self.schema = [own[at] for at in picks]
        self.build = None
        self.matched = None

    def set_build(self, frame):
        self.build = frame.with_row_index("__b")
        self.matched = pl.Series("__b", [], dtype=pl.UInt32)

    def _renamed(self, probe):
        return probe.rename({frame_name(at): frame_name(self.width + at)
                             for at in range(len(self.probe_schema))})

    def _pairs(self, probe):
        """The matched pairs of a probe batch, with the row numbers `__p` and `__b`."""
        if self.kind == "GpuHashJoin":
            pairs = probe.join(self.build, left_on=[p for _, p in self.keys],
                               right_on=[b for b, _ in self.keys], how="inner",
                               nulls_equal=self.null_equal, coalesce=False)
        else:
            pairs = probe.join(self.build, how="cross")
        if self.filter is not None:
            pairs = pairs.filter(self.filter)
        return pairs

    def probe(self, frame):
        if MASK in frame.columns:
            frame = frame.filter(pl.col(MASK)).drop(MASK)
        probe = self._renamed(frame).with_row_index("__p")
        pairs = self._pairs(probe)
        if self.join_type in BUILD_ONLY or self.join_type in BUILD_AT_END:
            self.matched = pl.concat([self.matched, pairs["__b"].unique()]).unique()
        if self.join_type in BUILD_ONLY:
            return None
        if self.join_type in PROBE_ONLY:
            hit = probe["__p"].is_in(pairs["__p"].implode())
            kept = probe.filter(hit if self.join_type == "RightSemi" else ~hit)
            return self._out(kept.drop("__p"), probe_only=True)
        out = pairs.drop("__p", "__b")
        if self.join_type in PROBE_KEPT:
            lone = probe.filter(~probe["__p"].is_in(pairs["__p"].implode())).drop("__p")
            out = pl.concat([out, self._padded(lone, self.build_schema, 0)], how="diagonal_relaxed")
        return self._out(out)

    def finish(self):
        """The build rows that the join gives after its last probe row, or None."""
        if self.join_type not in BUILD_ONLY and self.join_type not in BUILD_AT_END:
            return None
        hit = self.build["__b"].is_in(self.matched.implode())
        if self.join_type == "LeftMark":
            return self._out(self.build.with_columns(hit.alias(frame_name(self.width))).drop("__b"))
        if self.join_type == "LeftSemi":
            return self._out(self.build.filter(hit).drop("__b"))
        lone = self.build.filter(~hit).drop("__b")
        if self.join_type == "LeftAnti":
            return self._out(lone)
        return self._out(self._padded(lone, self.probe_schema, self.width))

    def release(self):
        """The build side goes, after the join's last probe row and its end rows."""
        self.build = self.matched = None

    def _padded(self, frame, missing, offset):
        """`frame` with the columns of the other side, all null."""
        nulls = [pl.lit(None, dtype=t.polars).alias(frame_name(offset + at))
                 for at, (_, t) in enumerate(missing)]
        return frame.with_columns(nulls)

    def _out(self, frame, probe_only=False):
        """The projection, from the join's own output to `c0`, `c1`, …."""
        if probe_only:
            sources = [frame_name(self.width + at) for at in range(len(self.probe_schema))]
        else:
            sources = [frame_name(at) for at in range(len(self.own))]
        return frame.select([pl.col(sources[at]).alias(frame_name(i))
                             for i, at in enumerate(self.picks)])


def _side(ref, side):
    return E.ColumnRef(ref.name, ref.index, side)


def join_operator(node, inputs):
    return Join(node, inputs)
