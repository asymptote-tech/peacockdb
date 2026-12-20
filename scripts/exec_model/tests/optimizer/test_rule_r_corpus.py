"""Rule R on the corpus (`rule_r.py`): the guard's revert of tpcds q54, the wall of tpch q5, and
q20's two conditions on q20 and q9. Needs the sf1 tables, so it runs in dataset-matrix, not the
cheap tier."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

from ..harness import main
from ...optimizer.rule_r import Condition, ordering
from ...optimizer.samples import Samples, samples_path
from ...optimizer.stats import Statistics
from ...plans.engine_plan import read_plans
from ...plans.goldens import ROOT


def corpus_plan(bench: str, query: str, mode: str = "tp1-single"):
    return read_plans(ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt")[query], \
        Statistics(ROOT / f"{bench}.sf1")


def test_the_guard_keeps_the_written_plan_where_the_ordered_one_prices_dearer():
    written, stats = corpus_plan("tpcds", "q54")
    found = ordering(written, stats, 1)
    assert found.guard.reverted and found.guard.ordered > found.guard.written
    assert found.plan is found.written


def test_tpch_q5_is_walled_on_lineitem_s_order_and_supplier_keys():
    written, stats = corpus_plan("tpch", "q5")
    assert [c.lack for c in ordering(written, stats, 1).clusters] == ["lineitem(l_orderkey, l_suppkey)"]


def test_q20_s_order_rests_on_its_like_default_and_the_third_condition_walls_it():
    written, stats = corpus_plan("tpch", "q20")
    free = ordering(written, stats, 1)
    assert any(c.reordered for c in free.clusters)
    walled = ordering(written, stats, 1, Condition.WALL)
    fired = [c for c in walled.clusters if c.condition == "fired"]
    assert fired and all(c.tree == c.written and not c.reordered for c in fired)


def test_q9_s_like_default_moves_its_order_too_so_the_third_condition_walls_it():
    written, stats = corpus_plan("tpch", "q9")
    found = ordering(written, stats, 1, Condition.WALL)
    assert [(c.marked, c.condition, c.walled) for c in found.clusters] == [(True, "fired", True)]


def samples():
    return Samples.load(samples_path(ROOT / "tpch.sf1"))


def test_the_first_condition_reads_q20_s_and_q9_s_like_from_the_sample():
    for query in ("q20", "q9"):
        written, stats = corpus_plan("tpch", query)
        found = ordering(written, stats, 1, Condition.SAMPLED, samples())
        assert any(c.condition == "fired" for c in found.clusters), query
        assert not any(c.walled for c in found.clusters), query


def test_a_key_set_rule_3_resolves_is_asked_through_the_stage_s_statistics():
    # The stage hands `decided` statistics already under rule 3; the set is a key, not counted.
    from ...optimizer.rule_r import RuledStatistics
    from ...optimizer.stages import CONDITION, decided
    written, stats = corpus_plan("tpch", "q7")
    ordered = decided(written, RuledStatistics(stats), 1, CONDITION, samples())[0]
    assert "orders(o_orderkey, o_custkey)" in [name for c in ordered.clusters for name in c.asked]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
