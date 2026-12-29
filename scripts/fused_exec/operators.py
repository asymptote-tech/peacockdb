"""One operator per plan node, and the type of each node's output.

A **streaming** node takes one batch at a time with `push` and gives its output for it. A **keeper**
takes batches with `keep` and gives its output once, with `drain`. A join takes its whole build side
and then batches of its probe side (`joins.py`); an aggregate is a keeper (`aggregates.py`).

A batch under a mask filter holds all the rows that the filter read, and a column `__mask`. A
projection computes every row and carries the mask. A join or an aggregate drops the hidden rows.
"""

import polars as pl

from aggregates import Aggregate
from engine_types import parse_type
from exprs import MASK, Scope, Typed, common_type, compile_expr, convert, frame_name
from joins import Join
from scripts.exec_model.plans import engine_expr as E

KEEPERS = frozenset({"GpuCoalesceAllBatches", "GpuAccumulateBatchesAndSort",
                     "GpuMergeSortedPartitions", "GpuUnload", "GpuAggregate", "GpuAggregateBatches"})


class Scan:
    def __init__(self, node, tables):
        self.node = node
        self.table = node.fields["table"]
        types = tables[self.table]
        self.columns = [ref.name for ref in E.parse_columns(node.fields["projections"])]
        missing = [c for c in self.columns if c not in types]
        if missing:
            raise ValueError(f"{self.table} has no column {missing} of a type that the executor reads")
        self.schema = [(c, types[c]) for c in self.columns]

    def read(self, chunk):
        """The scan's columns of `chunk`, a frame whose columns are named as in the file."""
        out = []
        for at, (c, t) in enumerate(self.schema):
            column = pl.col(c)
            if isinstance(chunk.schema[c], pl.Decimal):
                if chunk.schema[c].scale != t.scale:
                    raise ValueError(f"{self.table}.{c} is {chunk.schema[c]} in the file, and "
                                     f"{t.text} in the plan")
                column = column.to_physical()
            out.append(column.cast(t.polars).alias(frame_name(at)))
        return chunk.select(out)


class Filter:
    def __init__(self, node, inputs):
        scope = Scope(inputs[0])
        self.predicate = compile_expr(E.parse_expr(node.fields["predicate"]), scope).expr
        if "projection" in node.fields:
            refs = E.parse_columns(node.fields["projection"])
            for ref in refs:
                scope.column(ref)
            self.picks = [ref.index for ref in refs]
        else:
            self.picks = list(range(len(inputs[0])))
        self.schema = [inputs[0][at] for at in self.picks]
        #: set by the plan for a mask filter
        self.mask = False

    def push(self, frame):
        keep = self.predicate.fill_null(False)
        out = [pl.col(frame_name(at)).alias(frame_name(i)) for i, at in enumerate(self.picks)]
        if not self.mask:
            return frame.filter(keep).select(out)
        if MASK in frame.columns:
            keep = keep & pl.col(MASK)
        return frame.select(out + [keep.alias(MASK)])


#: DataFusion's rewrite of INTERSECT and EXCEPT marks rows with this literal, typed Int8.
ROW_MARKER = "__rowmarker__"


class Project:
    """`wants` types a literal output, as a union types what its children give."""

    def __init__(self, node, inputs, wants=None):
        scope = Scope(inputs[0])
        self.exprs, self.schema = [], []
        for at, (expr, alias) in enumerate(E.parse_named_exprs(node.fields["exprs"])):
            want = wants[at] if wants else None
            if alias == ROW_MARKER:
                want = parse_type("Int8")
            typed = compile_expr(expr, scope, want)
            self.exprs.append(typed.expr)
            self.schema.append((alias if alias is not None else expr.name, typed.type))

    def push(self, frame):
        # `with_columns` gives a literal a value per row, and `select` of literals alone one row.
        names = [frame_name(at) for at in range(len(self.exprs))]
        out = frame.with_columns(e.alias(n) for n, e in zip(names, self.exprs))
        return out.select(names + ([MASK] if MASK in frame.columns else []))


def _orders(node, schema):
    scope = Scope(schema)
    keys = [(scope.column(o.column).expr.meta.output_name(), o.ascending, o.nulls_first)
            for o in E.parse_column_orders(node.fields["by"])]
    return keys


def _sorted(frame, keys):
    return frame.sort([k for k, _, _ in keys], descending=[not a for _, a, _ in keys],
                      nulls_last=[not n for _, _, n in keys], maintain_order=True)


def _fetch(node):
    return int(node.fields["fetch"]) if "fetch" in node.fields else None


class Sort:
    """Sorts each part of a batch, and with `fetch=` cuts it. `per_batch` gives the rows that each
    device batch gives whole: its best rows over all its parts."""

    def __init__(self, node, inputs):
        self.schema = inputs[0]
        self.keys, self.fetch = _orders(node, self.schema), _fetch(node)
        self.best = {}

    def push(self, frame, batch=None):
        out = _sorted(frame, self.keys)
        if self.fetch is None:
            return out
        out = out.head(self.fetch)
        both = out if batch not in self.best else pl.concat([self.best[batch], out])
        self.best[batch] = _sorted(both, self.keys).head(self.fetch)
        return out

    def per_batch(self):
        """The best rows of each batch, by batch."""
        return dict(self.best)


class Limit:
    def __init__(self, node, inputs):
        self.schema = inputs[0]
        self.skip, self.fetch = int(node.fields.get("skip", 0)), _fetch(node)
        self.seen = 0

    def push(self, frame):
        start = max(self.skip - self.seen, 0)
        end = frame.height if self.fetch is None else max(self.skip + self.fetch - self.seen, 0)
        self.seen += frame.height
        return frame.slice(start, max(min(end, frame.height) - start, 0))


class Union:
    """The names of the first child, and per column the type that all children's values take."""

    def __init__(self, node, inputs):
        self.inputs = inputs
        self.schema = [(name, common_type([child[at][1] for child in inputs]))
                       for at, (name, _) in enumerate(inputs[0])]

    def push(self, frame, slot=0):
        out = []
        for at, ((_, t), (_, own)) in enumerate(zip(self.schema, self.inputs[slot])):
            typed = convert(Typed(pl.col(frame_name(at)), own), t)
            out.append(typed.expr.alias(frame_name(at)))
        return frame.select(out)


class Passing:
    """`GpuMergePartitions`: one lane in, the same batches out."""

    def __init__(self, node, inputs):
        self.schema = inputs[0]

    def push(self, frame):
        return frame


class Keeper:
    """`GpuCoalesceAllBatches`, `GpuAccumulateBatchesAndSort`, `GpuMergeSortedPartitions` and
    `GpuUnload`: the batches kept, then sorted and cut at the end where the node says so."""

    def __init__(self, node, inputs):
        self.schema = inputs[0]
        self.keys = _orders(node, self.schema) if "by" in node.fields else None
        self.skip, self.fetch = int(node.fields.get("skip", 0)), _fetch(node)
        self.frames = []

    def keep(self, frame, batch=None):
        self.frames.append(frame)

    def drain(self):
        frames, self.frames = self.frames, []
        out = pl.concat(frames) if frames else pl.DataFrame(
            schema={frame_name(at): t.polars for at, (_, t) in enumerate(self.schema)})
        if self.keys is not None:
            out = _sorted(out, self.keys)
        if self.skip or self.fetch is not None:
            out = out.slice(self.skip, self.fetch)
        return out


_STREAMING = {"GpuFilter": Filter, "GpuProject": Project, "GpuSort": Sort, "GpuLimit": Limit,
              "GpuUnion": Union, "GpuMergePartitions": Passing}
_KEEPING = {"GpuCoalesceAllBatches": Keeper, "GpuAccumulateBatchesAndSort": Keeper,
            "GpuMergeSortedPartitions": Keeper, "GpuUnload": Keeper,
            "GpuAggregate": Aggregate, "GpuAggregateBatches": Aggregate}
_JOINS = frozenset({"GpuHashJoin", "GpuNestedLoopJoin", "GpuCrossJoin"})


def build_operator(node, inputs, tables=None, wants=None):
    """The operator of `node` over the output types of its children, `inputs`. `wants` types the
    literal outputs of a projection."""
    if node.kind == "GpuLoadParquet":
        return Scan(node, tables)
    if node.kind == "GpuProject":
        return Project(node, inputs, wants)
    if node.kind in _JOINS:
        return Join(node, inputs)
    found = _STREAMING.get(node.kind) or _KEEPING.get(node.kind)
    if found is None:
        raise ValueError(f"the executor has no node `{node.kind}`")
    return found(node, inputs)

