"""The type of each node's output.

A recorded tree prints no schema. A tree **matches** the sf1 plan of its mode when the nodes are
equal, apart from `schema`, `partition_groups`, `lanes` and `batches`. Where a tree matches, the
sf1 plan's schema is the authority. Each operator derives the types of its node from those of its
children, by DataFusion's rules. A derived type that differs from the copied one is refused. Where
no sf1 tree matches, the derived types stand.
"""

import functools

import trees
from engine_types import parse_type
from operators import build_operator
from recorded import preorder
from scripts.exec_model.plans import engine_expr as E
from scripts.exec_model.plans.engine_plan import EngineNode, read_plans

IGNORED = frozenset({"schema", "partition_groups", "lanes", "batches"})
MODES = {"tp1_single": "tp1-single", "tp4_sized": "tp4-sized"}


def matches(a, b):
    left, right = preorder(a), preorder(b)
    if len(left) != len(right):
        return False
    for x, y in zip(left, right):
        if x.kind != y.kind or len(x.children) != len(y.children):
            return False
        if {k: v for k, v in x.fields.items() if k not in IGNORED} != \
                {k: v for k, v in y.fields.items() if k not in IGNORED}:
            return False
    return True


@functools.lru_cache(None)
def sf1_plans(dataset, mode):
    """The sf1 plan golden of a mode, by query; a query the planner refused is left out."""
    path = trees.REPO / "testdata" / "goldens" / f"{dataset}.sf1" / f"{mode}.plans.txt"
    return {name: root for name, root in read_plans(path).items() if isinstance(root, EngineNode)}


def sf1_match(dataset, query, root):
    """The sf1 plan that `root` matches, or None."""
    mode = MODES[trees.OTHER_MODE.get(dataset, {}).get(query, "tp1_single")]
    found = sf1_plans(dataset, mode).get(query)
    return found if found is not None and matches(root, found) else None


@functools.lru_cache(None)
def catalog(dataset):
    """The type of each column of each table, from the scans of the sf1 plans. The tests derive
    types from it with no data file."""
    out = {}
    for mode in MODES.values():
        for root in sf1_plans(dataset, mode).values():
            for node in preorder(root):
                if node.kind == "GpuLoadParquet":
                    out.setdefault(node.fields["table"], {}).update(
                        {name: parse_type(text) for name, text in node.schema})
    return out


def derived_schemas(root, tables, check=False, copy=None):
    """The operator of each node of `root`, in pre-order. With `check`, each derived schema must
    equal the one that `copy` (or `root` itself) prints."""
    printed = preorder(copy) if copy is not None else preorder(root) if check else None
    nodes = preorder(root)
    parents = {id(c): n for n in nodes for c in n.children}
    built = {}
    for node in reversed(nodes):
        op = build_operator(node, [built[id(c)].schema for c in node.children], tables)
        if node.kind == "GpuUnion":
            for child in node.children:
                _type_literals(child, op.schema, built, tables)
            # Built again over the retyped children, so that no value is converted twice.
            op = build_operator(node, [built[id(c)].schema for c in node.children], tables)
        _name_keys(node, op, parents.get(id(node)))
        built[id(node)] = op
    ops = [built[id(n)] for n in nodes]
    if printed is not None:
        for at, (op, node) in enumerate(zip(ops, printed)):
            want = [(n, t) for n, t in node.schema]
            got = [(n, t.text) for n, t in op.schema]
            if want and got != want:
                raise ValueError(f"node {at} {node.kind}: derived {got}, printed {want}")
    return ops


def _type_literals(node, types, built, tables):
    """A projection under a union, built again with its literal outputs typed as the union's
    columns. The nodes between that pass its rows on are built again over it."""
    passing = []
    while node.kind in ("GpuMergePartitions", "GpuCoalesceAllBatches") and node.children:
        passing.append(node)
        node = node.children[0]
    if node.kind != "GpuProject":
        return
    inputs = [built[id(c)].schema for c in node.children]
    built[id(node)] = build_operator(node, inputs, tables, [t for _, t in types])
    for above in reversed(passing):
        built[id(above)] = build_operator(above, [built[id(c)].schema for c in above.children],
                                          tables)


def _name_keys(node, op, parent):
    """A partial aggregate's keys take the names that its merge reads them by. DataFusion aliases
    them, and the partial node prints the expressions."""
    if node.kind != "GpuAggregate" or "final" in node.fields or parent is None \
            or parent.kind != "GpuAggregateBatches":
        return
    refs = E.parse_exprs(parent.fields["group_by"])
    for at, ref in enumerate(refs[:len(op.keys)]):
        if isinstance(ref, E.ColumnRef) and ref.index == at:
            op.schema[at] = (ref.name, op.schema[at][1])
            op.state[at] = op.schema[at]
