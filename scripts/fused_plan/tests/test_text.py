"""`text.py`: the plan as text, written and read back."""

import small_trees  # noqa: F401
from harness import main
from flow import Flow
from passes import Tables
from planner import plan_benchmark
from small_trees import GROUP, query, scan
from test_cluster import counting, raw
from test_memory import UNION
from test_planner import self_join
from text import groups_text, parse, parse_groups, render
from widths import Widths

TEXTS = {"q1": self_join(), "q2": raw("f", "ab", "d"), "q3": counting("f", "b")}


def rendered(texts, budget=10**9, chunk=1600):
    """`(plan, text, queries, widths)` of the small queries `texts`."""
    queries = {name: query(name, text) for name, text in texts.items()}
    alone = query("alone", scan("f", "b", 4))
    widths = Widths([s for q in (*queries.values(), alone) for s in q.scans], GROUP)
    plan = plan_benchmark({n: Flow(q) for n, q in queries.items()}, Tables(widths, chunk), budget)
    return plan, render("small", queries, plan, chunk), queries, widths


def test_row_groups_are_written_as_ranges():
    assert groups_text([0, 1, 2, 5, 7, 8]) == "[0-2,5,7-8]"
    assert parse_groups("[0-2,5,7-8]") == [0, 1, 2, 5, 7, 8]


def test_the_text_gives_back_the_passes_the_feeds_and_the_holds():
    plan, text, _, _ = rendered(TEXTS)
    got = parse(text)
    assert (got.dataset, got.budget, got.chunk, got.unfit) == ("small", 10**9, 1600, [])
    cluster, parsed = plan.clusters[0], got.clusters[0]
    assert (parsed.queries, parsed.loaded, parsed.peak) == (cluster.names, cluster.loaded, cluster.peak)
    assert [p.table for p in parsed.passes] == [p.table for p in cluster.passes]
    for p, q in zip(parsed.passes, cluster.passes):
        assert {(s.query, s.scan) for s in p.scans if not s.held} == set(q.fed)
        assert {(s.query, s.scan) for s in p.scans if s.held} == set(q.held)
        assert p.peak["total"] == q.peak


def test_a_masked_filter_gives_its_bits_and_the_rows_that_it_hides():
    _, text, _, _ = rendered({"q3": counting("f", "b")})
    node = next(n for s in parse(text).clusters[0].passes[0].scans for n in s.nodes
                if n.kind == "GpuFilter")
    assert (node.hides, node.bytes) == (200, 50)


def test_a_query_that_does_not_run_is_named():
    _, text, _, _ = rendered(TEXTS | {"q4": self_join(groups=40, kept=4000)}, budget=20000)
    assert parse(text).unfit == ["q4"]


def test_a_node_above_a_union_has_the_share_of_the_branch():
    lines = rendered({"q1": UNION})[1].splitlines()
    joins = [line.split("share=")[1] for line in lines if "GpuHashJoin" in line]
    assert joins == ["0.2500", "0.7500"]
    assert not any("share=" in line for line in lines if "GpuProject" in line)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
