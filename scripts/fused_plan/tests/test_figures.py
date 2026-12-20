"""`figures.py`: the figures of the page and the report, counted by hand on small queries."""

import small_trees  # noqa: F401
import trees
from figures import Benchmark
from harness import main
from small_trees import query, scan
from test_cluster import counting, raw
from test_planner import self_join


def benchmark(texts, today=None, **options):
    queries = {n: query(n, t) for n, t in texts.items()}
    extra = query("alone", scan("f", "b", 6))
    today = trees.FusedRun(today or {}, 0, 0, ())
    return Benchmark("small", queries, [*queries.values(), extra], today, group_rows=100, large=300,
                     **options)


def test_passes_and_scans_per_table_beside_the_run_of_today_and_a_plan_with_no_holds():
    b = benchmark({"q1": self_join(), "q2": raw("f", "ab", "d")}, {"f": 3, "d": 1})
    f = b.tables["f"]
    assert (f.passes, f.scans, f.held, f.today, f.without_holds) == (1, 3, 1, 3, 2)
    assert f.is_large and not b.tables["d"].is_large


def test_loaded_bytes_beside_the_separate_runs_and_the_lower_bound():
    """`f` is read as `a`, `a` and `ab`: 3200 + 3200 + 6400. The pass reads `ab` once."""
    b = benchmark({"q1": self_join(), "q2": raw("f", "ab", "d")})
    assert (b.loaded, b.separate_loaded, b.lower_bound) == (7200, 13600, (7200, 7200))


def test_read_calls_beside_those_of_the_separate_runs():
    """Chunks of 1600 bytes are two groups of `a`, or one of `ab`. The pass over `f` takes 4 calls.
    Alone, the scans of `f` take 2, 2 and 4, and `d` takes 1."""
    b = benchmark({"q1": self_join(), "q2": raw("f", "ab", "d")}, chunk=1600)
    assert (b.calls, b.separate_calls) == (1 + 4, 2 + 2 + 4 + 1)


def test_the_peak_beside_that_of_a_plan_with_no_holds():
    """Held: the chunk of 3200, two filters of 320 and 1600, the build of 960, and 1600 of rows. Not
    held: the second pass has the chunk, 1600 and 80 of outputs, the build, and the state of 8."""
    b = benchmark({"q1": self_join()})
    assert b.peak[0].peak == 3200 + 1920 + 960 + 1600
    assert b.peak_without_holds.peak == 3200 + 1680 + 960 + 8


def test_the_share_of_loads_in_the_time_of_the_separate_runs():
    b = benchmark({"q1": self_join(), "q2": raw("f", "ab", "d")})
    for q, load, device in zip(b.queries.values(), (30, 10), (50, 30)):
        q.load_us, q.device_us = load, device
    assert (b.load_us, b.load_share) == (40, 0.5)


def test_the_plan_under_a_smaller_budget():
    b = benchmark({"q1": self_join(), "q2": counting("g", "a", groups=1)}, chunk=10**9)
    assert b.plan.loaded == 3200 + 800
    again = b.plan_at(7679, 10**9)
    assert (again.loaded, len(again.clusters)) == (2 * 3200 + 800, 1)


def test_the_sides_on_which_the_scans_of_a_table_arrive():
    b = benchmark({"q1": self_join(), "q3": counting("f", "b")})
    assert b.tables["f"].sides == {"build": 1, "probe": 1, "aggregate": 1}


def test_row_groups_that_no_scan_needs():
    """Queries read groups 0 to 3 of the six that the table has."""
    b = benchmark({"q2": raw("f", "ab", "d"), "q3": counting("f", "b"), "q4": counting("g", "a")})
    assert (b.tables["f"].unread_groups, b.tables["f"].groups) == (2, 6)


def test_processing_and_rows_with_masks_and_without():
    """The filter gives 1600 bytes of rows or 50 of mask. Its aggregate gets 200 rows or 400. The
    states and the answer take 8 and 8."""
    b = benchmark({"q3": counting("f", "b")})
    assert (b.processing.without, b.processing.masked) == (1616, 66)
    assert (b.rows.without, b.rows.masked) == (200, 400)


def test_why_a_filter_has_no_mask():
    """The build filter of q1 has a forbidden reader, and its other filter is held."""
    b = benchmark({"q1": self_join(), "q3": counting("f", "b")})
    assert b.filters == {"mask": 1, "held": 1, "build side": 1, "other reader": 0, "more bytes": 0}


def test_the_separate_runs_give_exactly_the_recorded_bytes_of_every_query():
    """No sharing, no masks, one query alone: the loads, the processing and the forwarding nodes,
    which cost nothing, are all the bytes of the tree."""
    for dataset in trees.DATASETS:
        b = Benchmark.of(dataset)
        for name, q in b.queries.items():
            forwarded = sum(n.bytes for n in q.nodes if n.kind in ("GpuUnion", "GpuMergePartitions"))
            alone = b.alone(name)
            assert alone.loaded + alone.processing + forwarded == sum(n.bytes for n in q.nodes), name


if __name__ == "__main__":
    raise SystemExit(main(globals()))
