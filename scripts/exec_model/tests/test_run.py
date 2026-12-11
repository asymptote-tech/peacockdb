"""`run.py` without data: how a run's sections go into a file that has some already, the order they
go in, and that arguments naming nothing fail before any work."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

import os
import pathlib
import re
import tempfile

from .harness import main, raises
from ..optimizer.dynamic_filters import Batching
from ..optimizer.pipeline import MODES, ModeShape, mode_shape
from .optimizer.test_report_text import EVERY_RULE
from ..optimizer.report import FilterPass, OptimizerReport, fired
from ..optimizer.report_md import preamble
from ..plans import goldens
from ..plans.cost_model import parse
from ..plans.goldens import Regeneration, merged, sections
from ..run import QueryRun, Selection, Task, corpus_order, generate, preflight, priced, tasks

FILE = "== a\nold a\n== gone\nold gone\n== b\nold b\n"


def test_a_filtered_run_replaces_its_sections_and_keeps_every_other_byte():
    text = merged(FILE, ["a", "b", "c"], {"b": "new b\n"}, Regeneration.SECTIONS)
    assert text == "== a\nold a\n== b\nnew b\n== gone\nold gone\n"


def test_a_whole_run_drops_the_sections_no_query_accounts_for():
    text = merged(FILE, ["a", "b", "c"], {"b": "new b\n", "c": "new c\n"}, Regeneration.WHOLE)
    assert text == "== a\nold a\n== b\nnew b\n== c\nnew c\n"


def test_sections_are_read_whole_whatever_their_bodies_hold():
    assert sections("== a\n--- before\n+++ after\n== b\n\n") == [("a", "--- before\n+++ after\n"), ("b", "\n")]


def test_a_page_keeps_its_preamble_and_is_cut_at_its_own_headings_alone():
    page = "# tpch tp1-single\n\nintro\n## a\n\nold a\n\n### a MJ1\n\n## b\n\nold b\n\n"
    assert sections(page, "## ") == [("a", "\nold a\n\n### a MJ1\n\n"), ("b", "\nold b\n\n")]
    text = merged(page, ["a", "b"], {"b": "\nnew b\n\n"}, Regeneration.SECTIONS, "## ", "# tpch tp1-single\n\nnew\n")
    assert text == "# tpch tp1-single\n\nnew\n## a\n\nold a\n\n### a MJ1\n\n## b\n\nnew b\n\n", text


def test_the_corpus_order_is_the_engine_s_with_its_missing_queries_where_they_sort():
    engine = ["q1", "q2", "q10", "a-named"]
    assert corpus_order(engine, ["a-named", "q10", "q1", "q2", "q3", "q11"]) == \
        ["q1", "q2", "q3", "q10", "q11", "a-named"]


def test_the_work_is_every_planned_query_and_each_refusal_a_section_of_its_own():
    selection = tasks(["tpcds"], ["tp4-single"], ["q3", "q12"])
    assert [(t.bench, t.mode, t.query) for t in selection.work] == [("tpcds", "tp4-single", "q3")]
    assert list(selection.skipped[("tpcds", "tp4-single")]) == ["q12"]
    assert selection.skipped[("tpcds", "tp4-single")]["q12"].startswith("skipped: refused")
    # The refusal's first line: q27's goes on to print DataFusion's whole plan.
    refused = tasks(["tpcds"], ["tp4-single"], ["q27"]).skipped[("tpcds", "tp4-single")]["q27"]
    assert refused == "skipped: refused by datafusion: SanityCheckPlan\n", refused[:200]
    # q12 has no section in the engine's cpu golden: the planner refused it. It sorts after q11.
    order = selection.order[("tpcds", "tp4-single")]
    assert order[:13] == [f"q{n}" for n in range(1, 14)] and len(order) == 99


def test_a_query_no_bench_plans_is_refused_before_any_work():
    with raises(ValueError, match="q999"):
        tasks(["tpch", "tpcds"], ["tp4-single"], ["q3", "q999"])
    with raises(ValueError, match="q64"):
        tasks(["tpch"], ["tp4-single"], ["q64"])
    # One bench of two naming it is enough.
    assert [t.bench for t in tasks(["tpch", "tpcds"], ["tp4-single"], ["join-int"]).work] == ["tpch"]


def test_a_mode_name_is_its_lanes_and_batching_and_an_unknown_one_is_refused():
    assert mode_shape("tp4-rowgroup") == ModeShape(4, Batching.ONE_PER_ROW_GROUP)
    assert mode_shape("tp1-single") == ModeShape(1, Batching.ONE_PER_LANE)
    assert mode_shape("tp4-sized") == ModeShape(4, Batching.KEEP_BATCHES)
    assert tuple(MODES) == goldens.MODES
    with raises(ValueError, match="tp1-single, tp1-rowgroup, tp4-single, tp4-rowgroup, tp4-sized"):
        mode_shape("tp8-standard")


def test_a_query_that_raises_is_a_failed_section_in_every_file_and_the_run_exits_1():
    # A query the plan golden lacks raises KeyError in the worker before any data is read.
    key = ("tpcds", "tp4-single")
    selection = Selection([Task(*key, "nope")], {key: ["q27", "nope"]},
                          {key: {"q27": "skipped: refused\n"}})
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        assert generate(selection, 1, out, Regeneration.WHOLE) == 1
        for kind in ("cpu", "optimizer", "costs", "plandiff"):
            text = (out / "tpcds" / f"tp4-single.{kind}.txt").read_text()
            assert text == "== q27\nskipped: refused\n== nope\nfailed: KeyError: 'nope'\n", text
        page = (out / "tpcds" / "tp4-single.optimizer.md").read_text()
        assert page == preamble("tpcds", "tp4-single") + "## q27\n\nskipped: refused\n\n## nope\n\nfailed: KeyError: 'nope'\n\n", page
        page = (out / "cost_report.html").read_text()
        assert "skipped: refused" in page and "failed: KeyError: &#x27;nope&#x27;" in page


def unrenderable(task: Task) -> QueryRun:
    """A worker whose run went through and whose report no renderer can write: its plan text is
    missing."""
    report = OptimizerReport(FilterPass(), (), FilterPass(), (), (), None, "GpuUnload\n")
    return QueryRun(task, (0.0, 0.0), "", "", (), (), report)


def test_a_report_a_renderer_cannot_write_is_a_failed_section_and_the_run_exits_1():
    key = ("tpch", "tp4-single")
    selection = Selection([Task(*key, "q1")], {key: ["q1"]}, {key: {}})
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        assert generate(selection, 1, out, Regeneration.WHOLE, worker=unrenderable) == 1
        for kind in ("cpu", "optimizer", "costs", "plandiff"):
            text = (out / "tpch" / f"tp4-single.{kind}.txt").read_text()
            assert text.startswith("== q1\nfailed: AttributeError: "), text


def test_the_optimized_cost_is_the_final_run_s_and_every_probe_plan_s_and_stopped_run_s():
    model = parse("scan_bytes 1.0 GpuLoadParquet\nram_to_vram_bytes 0.0\n")
    scan = "early_exit=none\nGpuLoadParquet: table=t, output_rows=1, output_bytes={}\n".format
    done = QueryRun(Task("tpch", "tp4-single", "q"), (1.0, 2.0), scan(100), scan(30) + "  GpuMemorySource: output_bytes=9\n",
                    (scan(5), scan(6)), (scan(20),), EVERY_RULE)
    cost = priced(done, model)
    assert (cost.planned.total, cost.optimized.total, cost.probes.total, cost.stopped.total) == (100, 61, 11, 20)
    # The memory source reads back a build already priced: nothing.
    assert cost.optimized.bytes == (61, 0)
    assert cost.fired == fired(EVERY_RULE)


def test_a_missing_dataset_or_dphyp_library_is_refused_before_any_work():
    with tempfile.TemporaryDirectory() as scratch:
        root = pathlib.Path(scratch)
        with raises(ValueError, match="tpch.sf1"):
            preflight(["tpch"], root)
        (root / "tpch.sf1").mkdir()
        was = os.environ.get("PEACOCK_DPHYP_LIB")
        os.environ["PEACOCK_DPHYP_LIB"] = str(root / "absent.so")
        try:
            # The refusal names the image's build and the library it leaves, as the README does.
            with raises(RuntimeError, match=re.escape(
                    "scripts/build-test.sh -- cargo build --release -p peacockdb-dphyp")):
                preflight(["tpch"], root)
            with raises(RuntimeError, match=re.escape(
                    "PEACOCK_DPHYP_LIB=$PWD/target-img-25.02/release/libpeacockdb_dphyp.so")):
                preflight(["tpch"], root)
        finally:
            if was is None:
                del os.environ["PEACOCK_DPHYP_LIB"]
            else:
                os.environ["PEACOCK_DPHYP_LIB"] = was


if __name__ == "__main__":
    raise SystemExit(main(globals()))
