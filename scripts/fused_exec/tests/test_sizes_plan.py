"""The planner plans from a sizes file of the executor, which has no time, as from the recording
with the same sizes. The executor runs the trees of its own sizes file."""

import pathlib
import tempfile
from types import SimpleNamespace

import support  # noqa: F401  (the import paths first)
import trees
from execute import execute
from figures import Benchmark
from harness import main, raises
from report import Unfit, render_report
from outputs import sizes_text
from recorded import read_recorded, recorded
from test_execute import BUDGET, TREES, outputs, run
from text import render

import small_batch

RUN = {"seconds": "0.0", "threads": "1", "cores": "1", "ram": "1", "polars": "-", "pyarrow": "-",
       "base_rss": "0"}


def test_a_sizes_file_with_the_recorded_sizes_plans_as_the_recording():
    queries = recorded("tpch")
    results = {name: SimpleNamespace(
        tallies=[SimpleNamespace(rows=r, bytes=b, hidden=0) for r, b in zip(q.rows, q.bytes)],
        brought={}, states={}) for name, q in queries.items()}
    path = pathlib.Path(tempfile.mkdtemp()) / "tpch.sizes.txt"
    path.write_text(sizes_text("tpch", 40, {n: (queries[n], results[n]) for n in queries}, [], RUN))
    sized, timed = Benchmark.of("tpch", sizes_file=path), Benchmark.of("tpch")
    assert sized.load_share is None
    assert render("tpch", sized.queries, sized.plan, sized.reads.chunk_bytes, sized.sf) == \
        render("tpch", timed.queries, timed.plan, timed.reads.chunk_bytes, timed.sf)
    # The fused-plan report compares with timed runs, which a sizes file does not have.
    with raises(Unfit, "TPC-H: the report needs the recorded runs and their times"):
        render_report(sized, Benchmark.of("tpcds"), Benchmark.of("clickbench"))


def test_the_executor_runs_the_trees_of_its_own_sizes_file_and_measures_them_again():
    first, _ = run(pathlib.Path(tempfile.mkdtemp()))
    again = read_recorded(first["sizes"].read_text(), timed=False)
    text, _, widths = small_batch.planned(TREES, 1, BUDGET)
    files = small_batch.write_tables(small_batch.folder())
    out = outputs(pathlib.Path(tempfile.mkdtemp()))
    execute("tpch", 1, text, again, files, widths, out)
    assert out["sizes"].read_text().partition("\n== ")[2] == \
        first["sizes"].read_text().partition("\n== ")[2]
    assert trees.sized_queries(out["sizes"]).keys() == {"q1", "q3", "q4"}


if __name__ == "__main__":
    raise SystemExit(main(globals()))
