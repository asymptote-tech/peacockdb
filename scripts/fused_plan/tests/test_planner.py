"""`planner.py`: the order of the passes, the choice to hold or to read again, and the clusters.

Bytes of the small queries: a scan is 8 bytes a column and a row, 100 rows a row group. A build of
the 100 rows of a dimension is 800 bytes and 1600 of hash table."""

import small_trees  # noqa: F401
import trees
from cluster import Cluster
from flow import Flow
from harness import main
from passes import Tables
from planner import Plan, bring_back, plan_benchmark, plan_cluster
from small_trees import GROUP, query, scan
from test_cluster import counting, raw
from widths import Widths

ROOMY = 10**9


def planned(texts, budget=ROOMY, chunk=10**9):
    queries = {name: query(name, text) for name, text in texts.items()}
    alone = query("alone", scan("f", "b", 4))
    widths = Widths([s for q in (*queries.values(), alone) for s in q.scans], GROUP)
    return plan_benchmark({n: Flow(q) for n, q in queries.items()}, Tables(widths, chunk), budget)


def order(cluster):
    return [(p.table, len(p.fed), len(p.held)) for p in cluster.passes]


def test_a_build_is_read_before_its_probe_so_the_table_has_one_pass():
    plan = planned({"q1": counting("f", "a"), "q2": raw("f", "ab", "d")})
    assert [order(c) for c in plan.clusters] == [[("d", 1, 0), ("f", 2, 0)]]


def self_join(groups=4, kept=40):
    """A query that filters `f` to `kept` rows as a build side for a second scan of `f`."""
    rows = groups * GROUP
    return ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            "    GpuHashJoin: join_type=Inner, on=[(a@0, a@0)], lanes=1 | 10 80\n"
            f"      GpuCoalesceAllBatches: lanes=1 | {kept} {kept * 8}\n"
            f"        GpuFilter: predicate=x, lanes=1 | {kept} {kept * 8}\n"
            + scan("f", "a", groups, depth=5) + "\n"
            f"      GpuFilter: predicate=y, lanes=1 | {rows // 2} {rows * 4}\n"
            + scan("f", "a", groups, depth=4))


def test_a_table_that_waits_for_itself_is_held_when_the_rows_fit():
    """The second scan holds 1600 bytes, and the second pass of 3200 bytes is saved."""
    plan = planned({"q1": self_join()})
    assert [order(c) for c in plan.clusters] == [[("f", 1, 1)]]


def test_the_table_is_read_again_when_the_held_rows_do_not_fit():
    """The held plan needs the chunk 3200, the filter of both scans 320 + 1600, the build
    320 + 640, and the held 1600: 7680. The other plan needs 3200 + 1600 + 960 + 8 = 5768 plus 80
    of the join."""
    held = planned({"q1": self_join()}, budget=7680)
    assert order(held.clusters[0]) == [("f", 1, 1)] and held.clusters[0].peak == 7680
    again = planned({"q1": self_join()}, budget=7679)
    assert order(again.clusters[0]) == [("f", 1, 0), ("f", 1, 0)]
    assert again.clusters[0].peak == 3200 + 1600 + 80 + 960 + 8


def test_a_query_that_does_not_fit_alone_does_not_run():
    plan = planned({"q1": self_join(), "q2": counting("g", "a", groups=1)}, budget=5000)
    assert plan.unfit == ["q1"]
    assert [c.names for c in plan.clusters] == [["q2"]]


def big_state(size, first="x", last="z"):
    """A query whose state takes `size` bytes from the pass over `first` to the pass over `last`. A
    pass feeds every ready scan. The states of all queries over one pair are thus there at one time."""
    return ("GpuUnload | 1 8\n"
            "  GpuHashJoin: join_type=Inner, on=[(k@0, a@0)], lanes=1 | 1 8\n"
            f"    GpuAggregate: group_by=[], aggs=[], lanes=1 | 0 {size}\n"
            + scan(first, "a", 1, depth=3) + "\n"
            + scan(last, "a", 1, depth=2))


def test_the_query_whose_removal_lowers_the_peak_most_leaves():
    """The states of 1000, 5000 and 2000 bytes and a chunk of 800 are more than 6000. Without the
    second query they are 3800. The second query alone needs 5808 with its join."""
    texts = {"q1": big_state(1000), "q2": big_state(5000), "q3": big_state(2000)}
    plan = planned(texts, budget=6000)
    assert [c.names for c in plan.clusters] == [["q1", "q3"], ["q2"]]
    assert [c.peak for c in plan.clusters] == [3808, 5808]
    assert planned(texts, budget=5000).unfit == ["q2"]


def test_on_a_tie_the_query_with_the_higher_number_leaves():
    texts = {f"q{i}": big_state(3000) for i in (2, 9, 10)}
    plan = planned(texts, budget=7000)
    assert [c.names for c in plan.clusters] == [["q2", "q9"], ["q10"]]


def test_the_loaded_bytes_of_two_clusters_count_a_shared_table_twice():
    texts = {"q1": big_state(5000), "q2": big_state(5000)}
    assert planned(texts, budget=6000).loaded == 2 * 2 * 800
    assert planned(texts).loaded == 2 * 800


def test_a_query_that_left_goes_back_where_it_fits_and_loads_fall():
    """A cluster made by hand, as a later one that shares `x` and `z` with the first."""
    queries = {n: Flow(query(n, big_state(size))) for n, size in (("q1", 1000), ("q2", 2000))}
    tables = Tables(Widths([s for f in queries.values() for s in f.query.scans], GROUP), ROOMY)
    everyone = Cluster(queries, tables)
    parts = [plan_cluster(everyone.only([n]), 9000) for n in queries]
    for budget, names in ((9000, [["q1", "q2"]]), (3000, [["q1"], ["q2"]])):
        plan = Plan(list(parts), [], budget)
        bring_back(everyone, plan)
        assert [c.names for c in plan.clusters] == names, budget


def test_the_planner_brings_back_a_query_that_left():
    """In the order w, y, x, z the peak of 6308 falls to 4808 without q1 or without q3. So q3 leaves
    on the tie. Alone, q1 takes 4808, and never fits. With q1 gone, q3 fits beside q2 again."""
    texts = {"q1": big_state(4000, "w", "y"), "q2": big_state(2500, "x", "z"),
             "q3": big_state(1500, "y", "x")}
    plan = planned(texts, budget=4500)
    assert ([c.names for c in plan.clusters], plan.unfit) == ([["q2", "q3"]], ["q1"])
    assert (plan.loaded, plan.clusters[0].peak) == (3 * 800, 4108)


def test_of_two_plans_with_the_same_loads_the_one_with_more_masks_is_taken():
    """`f` before `d` would hold the filtered rows of q1, and its mask would be lost. Both orders
    read each table once."""
    text = ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            "    GpuHashJoin: join_type=Inner, on=[(k@0, a@0)], lanes=1 | 1 8\n"
            "      GpuCoalesceAllBatches: lanes=1 | 400 3200\n"
            + scan("d", ["k"], 4, depth=4) + "\n"
            "      GpuFilter: predicate=x, lanes=1 | 200 1600\n"
            + scan("f", "a", 4, depth=4))
    cluster = planned({"q1": text}).clusters[0]
    assert order(cluster) == [("d", 1, 0), ("f", 1, 0)]
    assert list(cluster.masks["q1"]) == [5]


def test_the_benchmarks_read_no_table_twice_without_need():
    """Every pass after the first of its table feeds a scan that waited at each pass before."""
    for dataset in trees.DATASETS:
        recorded = trees.recorded_queries(dataset)
        tables = Tables(Widths([s for q in recorded.values() for s in q.scans],
                               measured=trees.measured(dataset)))
        plan = plan_benchmark({n: Flow(recorded[n]) for n in trees.planned(dataset)}, tables)
        fed = [m for c in plan.clusters for p in c.passes for m in (*p.fed, *p.held)]
        assert len(fed) == len(set(fed)) == sum(len(recorded[n].scans) for n in trees.planned(dataset))
        assert all(c.peak <= plan.budget for c in plan.clusters)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
