"""`columns.py`: which table column a node's column is, and if it can be null."""

import re

import small_trees  # noqa: F401
import trees
from columns import joined_columns, output_columns
from harness import main
from small_trees import query, scan


def of(text, index=0):
    """`(name, base, nullable)` per column of one node."""
    node = query("q1", text).nodes[index]
    return [(c.name, c.base, c.nullable) for c in output_columns(node)]


def test_a_column_the_specification_declares_not_null():
    assert of(scan("item", ["i_item_sk", "i_brand"])) == [
        ("i_item_sk", "i_item_sk", False), ("i_brand", "i_brand", True)]


def test_a_column_keeps_its_base_through_a_filter_and_an_alias():
    text = ("GpuProject: exprs=[l_suppkey@1 as s, l_tax@0 * 2 as `x, y`], lanes=1 | 1 8\n"
            "  GpuFilter: predicate=l_tax@0 > 1, projection=[l_tax@2, l_suppkey@1], lanes=1 | 1 8\n"
            + scan("lineitem", ["l_orderkey", "l_suppkey", "l_tax"], depth=2))
    assert of(text) == [("s", "l_suppkey", False), ("x, y", None, True)]


def join(kind, projection=""):
    return (f"GpuHashJoin: join_type={kind}, on=[(p_partkey@0, l_partkey@0)]{projection}, lanes=1 | 1 8\n"
            + scan("part", ["p_partkey"], depth=1) + "\n"
            + scan("lineitem", ["l_partkey", "l_tax"], depth=1))


def test_each_join_gives_the_columns_of_its_type():
    both = [("p_partkey", "p_partkey"), ("l_partkey", "l_partkey"), ("l_tax", "l_tax")]
    nulls = {"Inner": (False, False), "Left": (False, True), "Right": (True, False),
             "Full": (True, True)}
    for kind, (build, probe) in nulls.items():
        assert of(join(kind)) == [(*c, n) for c, n in zip(both, (build, probe, probe))], kind
    for kind in ("LeftSemi", "LeftAnti"):
        assert of(join(kind)) == [(*both[0], False)], kind
    for kind in ("RightSemi", "RightAnti"):
        assert of(join(kind)) == [(*c, False) for c in both[1:]], kind
    assert of(join("LeftMark")) == [(*both[0], False), ("mark", None, False)]


def test_a_join_projection_picks_by_place():
    assert of(join("Inner", ", projection=[l_tax@2]")) == [("l_tax", "l_tax", False)]


def test_a_grouping_set_puts_nulls_in_the_keys():
    text = ("GpuAggregate: group_by=[l_tax@1], {}aggs=[count(1) as `count(*)`], lanes=1 | 1 8\n"
            + scan("lineitem", ["l_orderkey", "l_tax"], depth=1))
    assert of(text.format("")) == [("l_tax", "l_tax", False), ("count(*)", None, True)]
    assert of(text.format("grouping_sets=[[], [l_tax@1]], ")) == [
        ("l_tax", "l_tax", True), ("__grouping_id", None, False), ("count(*)", None, True)]


def test_every_reference_in_the_recorded_trees_names_the_column_at_its_place():
    """A plan names each column beside its place, so the places found here can be checked."""
    plain, seen = re.compile(r"(`[^`]*`|\w+)@(\d+)( as .*)?"), 0
    for dataset in trees.DATASETS:
        for q in map(trees.recorded_queries(dataset).get, trees.planned(dataset)):
            for node in q.nodes:
                refs = [r for key in ("group_by", "projection", "exprs") for r in node.items(key)]
                if not refs:
                    continue
                given = joined_columns(node) if node.is_join else output_columns(node.children[0])
                for found in filter(None, map(plain.fullmatch, refs)):
                    name, place = found[1].strip("`"), int(found[2])
                    renamed = re.fullmatch(r"__distinct_arg|alias\d", name)
                    assert given[place].name == name or renamed, (dataset, q.name, node.index)
                    seen += 1
    assert seen > 5000, seen


if __name__ == "__main__":
    raise SystemExit(main(globals()))
