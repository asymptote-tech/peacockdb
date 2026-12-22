"""`plan_figures.py`: a committed plan run again over trees gives its own loaded bytes, processing
and peak."""

import small_batch
import trees
from figures import Benchmark
from harness import main, raises
from plan_figures import plan_figures
from test_engine import GROUPED, LEFT, SELF_JOIN, SEMI
from text import parse
from widths import GROUP_ROWS, Widths


def test_a_small_plan_run_again_over_its_trees_gives_its_figures():
    text, queries, widths = small_batch.planned({"q1": GROUPED, "q2": SELF_JOIN, "q3": SEMI,
                                                 "q4": LEFT}, 1)
    plan = parse(text)
    flows = {n: q.flow_query for n, q in queries.items()}
    got = plan_figures(text, flows, widths)
    assert (got.loaded, got.peak) == (plan.clusters[0].loaded, plan.clusters[0].peak)
    b = Benchmark("small", flows, list(flows.values()), None, group_rows=small_batch.GROUP, chunk=1)
    assert got.processing == b.processing.masked


def test_each_committed_plan_run_again_over_the_recorded_trees_gives_its_figures():
    for dataset in trees.DATASETS:
        text = (trees.REPO / "llm-wiki" / "artifacts" / "fused-plan" / f"{dataset}.txt").read_text()
        recorded = trees.recorded_queries(dataset)
        widths = Widths([s for q in recorded.values() for s in q.scans], GROUP_ROWS,
                        trees.measured(dataset))
        plan = parse(text)
        got = plan_figures(text, recorded, widths)
        assert got.loaded == sum(c.loaded for c in plan.clusters), dataset
        assert got.peak == max(c.peak for c in plan.clusters), dataset
        assert got.processing == Benchmark.of(dataset).processing.masked, dataset


def test_a_plan_whose_drop_is_applied_is_refused():
    text, queries, widths = small_batch.planned({"q1": GROUPED}, 1)
    at = text.index("  read ")
    at = text.index("\n", at) + 1
    dropped = text[:at] + "  drop applied=yes rows=12 most=6 least=3 bytes=96\n" + text[at:]
    flows = {n: q.flow_query for n, q in queries.items()}
    with raises(ValueError, "pass over lineitem: the figures take no applied drop"):
        plan_figures(dropped, flows, widths)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
