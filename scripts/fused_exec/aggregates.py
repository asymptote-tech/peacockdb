"""The aggregates: `GpuAggregate`, which reads rows, and `GpuAggregateBatches`, which merges states.

Each batch gives a partial state per group, and the end merges the states of all batches. The rows
that the node gives are thus those of one batch of its whole input. A sum keeps the count of its
values, so that a group with no value sums to null. `mean` and `m2` keep the count, the mean and the
sum of squares of the deviations, which merge by Chan's rule, as `merge_m2` does.
"""

import polars as pl

from engine_types import decimal_type, parse_type
from exprs import MASK, Scope, compile_expr, frame_name
from measure import Tally
from scripts.exec_model.plans import engine_expr as E

INT64 = parse_type("Int64")
UINT64 = parse_type("UInt64")
FLOAT64 = parse_type("Float64")
GROUPING_ID = parse_type("UInt8")


def _sum_type(t, merging):
    """A sum of rows widens its type as DataFusion's `sum` does; a sum of states keeps it."""
    if merging:
        return t
    if t.kind == "decimal":
        return decimal_type(t.precision + 10, t.scale)
    if t.kind == "float":
        return FLOAT64
    return UINT64 if t.text.startswith("U") else INT64


class _Call:
    """One aggregate call: its arguments, its outputs with their types, and the columns of its
    state, named `a<i>_<part>`."""

    def __init__(self, at, call, scope, merging):
        self.func, self.at = call.func, at
        self.counts_rows = call.func == "count" and isinstance(call.args[0], E.Literal)
        self.args = [] if self.counts_rows else [compile_expr(a, scope) for a in call.args]
        t = self.args[0].type if self.args else INT64
        types = {"sum": [_sum_type(t, merging)], "count": [INT64], "min": [t], "max": [t],
                 "mean": [FLOAT64], "m2": [FLOAT64], "merge_m2": [INT64, FLOAT64, FLOAT64]}
        if self.func not in types:
            raise ValueError(f"the executor has no aggregate `{self.func}`")
        self.outputs = list(zip(call.outputs, types[self.func]))

    def part(self, name):
        return f"a{self.at}_{name}"

    def partial(self):
        """The state of one batch, per group."""
        if self.counts_rows:
            return [pl.len().cast(pl.Int64).alias(self.part("n"))]
        x = self.args[0].expr
        if self.func == "sum":
            t = self.outputs[0][1]
            return [x.cast(t.polars).sum().alias(self.part("v")), x.count().alias(self.part("n"))]
        if self.func == "count":
            return [x.count().cast(pl.Int64).alias(self.part("n"))]
        if self.func in ("min", "max"):
            return [getattr(x, self.func)().alias(self.part("v"))]
        if self.func in ("mean", "m2"):
            value = self.args[0]
            f = (value.expr.cast(pl.Float64) / float(10 ** value.type.scale)
                 if value.type.kind == "decimal" else value.expr.cast(pl.Float64))
            return [f.count().cast(pl.Int64).alias(self.part("n")), f.mean().alias(self.part("mean")),
                    (f.var(ddof=0) * f.count()).alias(self.part("m2"))]
        n, mean, m2 = (a.expr for a in self.args)
        return _chan(n, mean, m2, self.part)

    def merge(self):
        """The state of all batches, from the states of each."""
        c = pl.col
        if self.func == "sum":
            return [c(self.part("v")).sum().alias(self.part("v")), c(self.part("n")).sum().alias(self.part("n"))]
        if self.func == "count":
            return [c(self.part("n")).sum().alias(self.part("n"))]
        if self.func in ("min", "max"):
            return [getattr(c(self.part("v")), self.func)().alias(self.part("v"))]
        return _chan(c(self.part("n")), c(self.part("mean")), c(self.part("m2")), self.part)

    def final(self):
        """The outputs, from the merged state."""
        c = pl.col
        if self.func == "sum":
            return [pl.when(c(self.part("n")) > 0).then(c(self.part("v")))]
        if self.func == "count":
            return [c(self.part("n"))]
        if self.func in ("min", "max"):
            return [c(self.part("v"))]
        if self.func == "mean":
            return [c(self.part("mean"))]
        if self.func == "m2":
            return [c(self.part("m2"))]
        return [c(self.part("n")), c(self.part("mean")), c(self.part("m2"))]


def _chan(n, mean, m2, part):
    """Count, mean and m2 of a group from those of its pieces."""
    n = n.fill_null(0)
    weighted = (n * mean.fill_null(0.0)).sum()
    total = n.sum()
    middle = weighted / total
    spread = m2.fill_null(0.0).sum() + (n * (mean.fill_null(0.0) - middle) ** 2).sum()
    return [total.cast(pl.Int64).alias(part("n")),
            pl.when(total > 0).then(middle).alias(part("mean")),
            pl.when(total > 0).then(spread).alias(part("m2"))]


class Aggregate:
    """A keeper: `keep` takes a batch, `drain` gives the result of all batches."""

    def __init__(self, node, inputs):
        self.node, self.kind = node, node.kind
        self.input = inputs[0]
        scope = Scope(self.input)
        merging = node.kind == "GpuAggregateBatches"
        key_exprs = E.parse_exprs(node.fields["group_by"])
        self.keys = [compile_expr(k, scope) for k in key_exprs]
        names = [k.name if isinstance(k, E.ColumnRef) else E.expr_text(k) for k in key_exprs]
        self.sets = None
        if "grouping_sets" in node.fields:
            texts = [E.expr_text(k) for k in key_exprs]
            self.sets = [[texts.index(E.expr_text(k)) for k in one]
                         for one in E.parse_grouping_sets(node.fields["grouping_sets"])]
        self.calls = [_Call(at, call, scope, merging)
                      for at, call in enumerate(E.parse_agg_calls(node.fields["aggs"]))]
        prefix = [(name, key.type) for name, key in zip(names, self.keys)]
        if self.sets is not None:
            prefix.append(("__grouping_id", GROUPING_ID))
        self.state = prefix + [out for call in self.calls for out in call.outputs]
        self.prefix = len(prefix)
        self.finals = None
        if "final" in node.fields:
            state_scope = Scope(self.state)
            self.finals = []
            for expr, alias in E.parse_named_exprs(node.fields["final"]):
                name = alias if alias is not None else expr.name
                self.finals.append((name, compile_expr(expr, state_scope)))
            self.schema = prefix + [(name, typed.type) for name, typed in self.finals]
        else:
            self.schema = self.state
        self.parts = []
        #: The partial states that `keep` holds until the merge, in the layout of the node's state.
        self.states = Tally(self.state)

    def _group_names(self):
        return [f"k{at}" for at in range(len(self.keys))] + (["__gid"] if self.sets is not None else [])

    def keep(self, frame, batch=None):
        """`batch` names the device batch that `frame` is a part of."""
        if MASK in frame.columns:
            frame = frame.filter(pl.col(MASK)).drop(MASK)
        part = self._partial(frame)
        self.states.add(self._state(part))
        self.parts.append((batch, part))

    def _partial(self, frame):
        partial = [e for call in self.calls for e in call.partial()]
        keys = [key.expr.alias(f"k{at}") for at, key in enumerate(self.keys)]
        if self.sets is None:
            return _grouped(frame, keys, partial)
        pieces = []
        for one in self.sets:
            absent = sum(1 << (len(self.keys) - 1 - at) for at in range(len(self.keys)) if at not in one)
            piece = _grouped(frame, [keys[at] for at in one], partial)
            fill = [pl.lit(None, dtype=self.keys[at].type.polars).alias(f"k{at}")
                    for at in range(len(self.keys)) if at not in one]
            pieces.append(piece.with_columns(*fill, pl.lit(absent, dtype=pl.UInt8).alias("__gid")))
        return pl.concat([p.select(self._group_names() + [c for c in p.columns
                                                          if c.startswith("a")]) for p in pieces])

    def per_batch(self, count):
        """With more than one batch, `count(batch, frame)` takes the result of each batch alone,
        and is true. Each batch then keeps its merged state in place of its parts."""
        batches = {}
        for batch, part in self.parts:
            batches.setdefault(batch, []).append(part)
        if len(batches) < 2:
            return False
        self.parts = []
        while batches:
            batch = next(iter(batches))
            merged = self._merged(batches.pop(batch))
            count(batch, self._finished(merged))
            self.parts.append((batch, merged))
        return True

    def drain(self):
        parts = [part for _, part in self.parts] or [self._partial(_empty(self.input))]
        self.parts = []
        return self._finished(self._merged(parts))

    def _merged(self, parts):
        """One state per group, from the states of `parts`, in the form of a part."""
        return _grouped(pl.concat(parts), [pl.col(n) for n in self._group_names()],
                        [e for call in self.calls for e in call.merge()])

    def _state(self, merged):
        """The state of a part or of a merge, as the node's columns."""
        outputs = [e for call in self.calls for e in call.final()]
        state = merged.select([pl.col(n) for n in self._group_names()] + outputs)
        return state.select([pl.col(c).cast(t.polars).alias(frame_name(at))
                             for at, (c, (_, t)) in enumerate(zip(state.columns, self.state))])

    def _finished(self, merged):
        state = self._state(merged)
        if self.finals is None:
            return state
        prefix = [pl.col(frame_name(at)) for at in range(self.prefix)]
        finals = [typed.expr.alias(frame_name(self.prefix + at))
                  for at, (_, typed) in enumerate(self.finals)]
        return state.select(prefix + finals)


def _grouped(frame, keys, aggs):
    """`aggs` per group of `keys`; with no key, one row over the whole frame."""
    if keys:
        return frame.group_by(keys).agg(aggs)
    return frame.select(aggs)


def _empty(schema):
    return pl.DataFrame(schema={frame_name(at): t.polars for at, (_, t) in enumerate(schema)})


def aggregate_operator(node, inputs):
    return Aggregate(node, inputs)
