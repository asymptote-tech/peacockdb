"""`simulator/`: the policies' load times must keep their order, and every group must fit its
limit. The design's first stages take these results as their target.
"""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import inputs  # noqa: E402
import read_model  # noqa: E402
from simulator import policies, run, today  # noqa: E402

sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402

CASES = [("tpch", "low", 40 * run.GIB), ("tpch", "high", 40 * run.GIB),
         ("tpch", "high", run.TODAY_BUDGET), ("tpcds", "high", 50 * run.GIB)]


def policy_times(dataset, peak, limit):
    model = read_model.Model(dataset)
    b = policies.Batch(dataset, inputs.counted(dataset), model, peak)
    groups = b.grouping(limit)
    order = [list(g) for g in b.affinity_order([tuple(g) for g in groups], b.union)]
    single = b.cached([[q] for q in b.affinity_order(b.queries, b.mask.get)], limit, "belady")
    times = {"today": run.modelled(model, today.simulate(dataset, b.queries, limit)["reads"]),
             "grouping": b.grouped(groups)["ms"],
             "belady": b.cached(order, limit, "belady")["ms"],
             "lru": b.cached(order, limit, "lru")["ms"],
             "single": single["ms"]}
    return b, groups, times, b.lower_bound()["ms"]


def test_every_group_of_two_or_more_queries_fits_its_limit():
    # One query that does not fit alone (TPC-DS q14 at 40 GiB under P high) keeps a group of its own.
    for dataset, peak, limit in CASES:
        b, groups, _, _ = policy_times(dataset, peak, limit)
        assert sorted(q for g in groups for q in g) == sorted(b.queries), (dataset, peak)
        for g in groups:
            assert len(g) == 1 or b.fits(b.union(g), g, limit), (dataset, peak, limit, g)


def test_the_lower_bound_is_below_every_policy_and_belady_below_grouping():
    for dataset, peak, limit in CASES:
        _, _, times, low = policy_times(dataset, peak, limit)
        for name, ms in times.items():
            assert low <= ms + 1e-6, (dataset, peak, limit, name, ms, low)
        assert times["belady"] <= times["grouping"] + 1e-6, (dataset, peak, limit, times)


def test_the_tpch_all_batch_is_one_group_at_the_budget():
    for peak in ("low", "high"):
        _, groups, times, low = policy_times("tpch", peak, run.TODAY_BUDGET)
        assert len(groups) == 1, (peak, groups)
        assert abs(times["grouping"] - low) < 1e-6, (peak, times["grouping"], low)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
