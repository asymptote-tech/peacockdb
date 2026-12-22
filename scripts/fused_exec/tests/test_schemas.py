"""`schemas.py`: each node's type, copied from the sf1 plan where the trees match, else derived by
DataFusion's rules. The derived types are those of every node of the sf1 plans."""

import support
import trees
from harness import main, raises
from schemas import catalog, derived_schemas, matches, sf1_plans

TREE = """
GpuUnload
  GpuFilter: predicate=k@0 > 1, lanes=1, batches=multiple, schema=[k:Int64]
    GpuLoadParquet: table=t, projections=[k@0], partition_groups=[[[0,1]]], lanes=1, batches=multiple, schema=[k:Int64]
"""


UNION = """
GpuUnion: lanes=2, batches=multiple
  GpuMergePartitions: lanes=1, batches=multiple
    GpuProject: exprs=[x@0 as v], lanes=1, batches=multiple
      GpuLoadParquet: table=t, projections=[x@0], partition_groups=[[[0]]], lanes=1, batches=multiple
  GpuMergePartitions: lanes=1, batches=multiple
    GpuProject: exprs=[1 as v], lanes=1, batches=multiple
      GpuLoadParquet: table=t, projections=[x@0], partition_groups=[[[0]]], lanes=1, batches=multiple
"""


def test_a_literal_under_a_decimal_union_keeps_its_value():
    tables = {"t": dict(support.schema("x:Decimal128(15,2)"))}
    ops = derived_schemas(support.plan(UNION), tables)
    union, merge, project = ops[0], ops[4], ops[5]
    assert [t.text for _, t in union.schema] == ["Decimal128(22,2)"]
    branch = merge.push(project.push(support.frame(support.schema("x:Decimal128(15,2)"), [("5.00",)])))
    assert support.rows(union.push(branch, 1), union.schema) == [(support.decimal.Decimal("1.00"),)]


def test_trees_match_apart_from_schemas_row_groups_lanes_and_batches():
    a = support.plan(TREE)
    b = support.plan(TREE.replace("[[[0,1]]], lanes=1", "[[[0]]], lanes=4").replace(", schema=[k:Int64]", ""))
    assert matches(a, b)
    assert not matches(a, support.plan(TREE.replace("k@0 > 1", "k@0 > 2")))


def test_a_derived_schema_that_differs_from_the_copy_is_refused():
    tree = support.plan(TREE.replace("schema=[k:Int64]\n", "schema=[k:Int32]\n", 1))
    with raises(ValueError, match="Int32"):
        derived_schemas(tree, {"t": {"k": support.schema("k:Int64")[0][1]}}, check=True)


def test_every_node_of_every_sf1_plan_of_a_planned_query_has_its_derived_type():
    wrong = []
    for dataset, mode, only in (("tpch", "tp1-single", None), ("tpcds", "tp1-single", None),
                                ("clickbench", "tp1-single", None), ("clickbench", "tp4-sized", "q24")):
        tables = catalog(dataset)
        planned = set(trees.planned(dataset))
        for name, root in sf1_plans(dataset, mode).items():
            if name not in planned or only is not None and name != only:
                continue
            try:
                derived_schemas(root, tables, check=True)
            except ValueError as error:
                wrong.append(f"{dataset}/{name}: {error}")
    assert not wrong, "\n".join(wrong[:20]) + f"\n{len(wrong)} plans"


if __name__ == "__main__":
    raise SystemExit(main(globals()))
