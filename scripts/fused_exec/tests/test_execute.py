"""`execute.py`: one run of a small plan writes the answers, the statuses and the sizes. A run
writes each query as it ends, and a run that stops can resume. A run of some queries can replace
their sections in the files of a whole run. A data set that does not meet its pin is refused."""

import contextlib
import io
import pathlib
import re
import tempfile

import small_batch
import trees
from execute import execute, main as execute_main, merge, merged, paths, verify
from harness import main, raises
from outputs import read_passes, read_statuses
from test_engine import GROUPED, LEFT, SEMI

#: At this budget the plan has three passes. q1 ends in the first, q4 in the second, q3 in the last.
BUDGET = 1200
TREES = {"q1": GROUPED, "q3": SEMI, "q4": LEFT}


def outputs(folder):
    return {key: folder / name for key, name in (
        ("result", "fused-exec-result.txt"), ("status", "fused-exec-status.tsv"),
        ("sizes", "small.sizes.txt"), ("comparison", "small.txt"))}


def run(out_folder, known=None, plan=None, **kwargs):
    text, queries, widths = small_batch.planned(TREES, 1, BUDGET)
    text = plan(text) if plan else text
    files = small_batch.write_tables(small_batch.folder())
    out = outputs(out_folder)
    if known:
        out["status"].write_text(known)
    execute("tpch", 1, text, queries, files, widths, out, **kwargs)
    return out, queries


def test_a_run_writes_a_section_a_status_and_the_sizes_of_each_query():
    out, queries = run(pathlib.Path(tempfile.mkdtemp()))
    result = out["result"].read_text()
    assert [line for line in result.splitlines() if line.startswith("== ")] == ["== q1", "== q3", "== q4"]
    assert "| 5          | 2-HIGH          |" in result
    assert read_statuses(out["status"].read_text()) == {q: ("unverified", "-") for q in ("q1", "q3", "q4")}
    sized = trees.sized_queries(out["sizes"])
    assert {n: [x.rows for x in q.nodes] for n, q in sized.items()} == {n: q.rows for n, q in queries.items()}
    passes, values = read_passes(out["sizes"].read_text())
    assert len(passes) == 3
    assert list(values) == ["seconds", "threads", "cores", "ram", "polars", "pyarrow", "base_rss",
                            "resumed"]
    assert not list(out["sizes"].parent.glob("*.partial"))


def test_a_query_keeps_its_status_and_note_over_a_new_run():
    folder = pathlib.Path(tempfile.mkdtemp())
    out, _ = run(folder, "query\tstatus\tnote\nq3\twrong\t#401\n")
    assert read_statuses(out["status"].read_text())["q3"] == ("wrong", "#401")


class Stop(Exception):
    pass


def stop_at(place):
    def log(line):
        if line.startswith(place):
            raise Stop(line)
    return log


def queries_of(text):
    """The sections of the sizes text after the `run` line, which has the times."""
    return text.partition("\n== ")[2]


def test_a_run_that_stops_keeps_the_queries_done_and_a_resumed_run_gives_the_whole_files():
    whole, _ = run(pathlib.Path(tempfile.mkdtemp()))
    folder = pathlib.Path(tempfile.mkdtemp())
    with raises(Stop, "cluster 1 pass 3 lineitem: chunk 2 of 3"):
        run(folder, log=stop_at("cluster 1 pass 3 lineitem: chunk 2 of 3"))
    out = outputs(folder)
    assert not out["result"].exists()
    partial = folder / "small.partial"
    assert sorted(p.name for p in partial.glob("*.answer")) == ["q1.answer", "q4.answer"]
    assert sorted(p.name for p in partial.glob("pass-*")) == ["pass-1.txt", "pass-2.txt"]
    run(folder, resume=True)
    assert out["result"].read_text() == whole["result"].read_text()
    assert queries_of(out["sizes"].read_text()) == queries_of(whole["sizes"].read_text())
    first = [(p.cluster, p.number, p.table, p.chunks) for p in read_passes(whole["sizes"].read_text())[0]]
    assert [(p.cluster, p.number, p.table, p.chunks)
            for p in read_passes(out["sizes"].read_text())[0]] == first
    assert not list(folder.glob("*.partial"))
    # Each pass counts once, from the run that kept it.
    passes, values = read_passes(out["sizes"].read_text())
    assert values["resumed"] == "1"
    assert values["seconds"] == f"{sum(p.seconds for p in passes):.1f}"
    assert read_passes(whole["sizes"].read_text())[1]["resumed"] == "0"


def stopped(folder):
    with raises(Stop):
        run(folder, log=stop_at("cluster 1 pass 3 lineitem: chunk 2 of 3"))


def test_a_resume_of_another_plan_is_refused():
    folder = pathlib.Path(tempfile.mkdtemp())
    stopped(folder)
    with raises(SystemExit, "small.partial is of another plan or executor"):
        run(folder, resume=True, plan=lambda text: text.replace("# One fused batch", "# A fused batch"))


def test_a_resume_with_nothing_to_resume_is_refused():
    with raises(SystemExit, "nothing to resume"):
        run(pathlib.Path(tempfile.mkdtemp()), resume=True)


def refused(argv):
    """The message of a refusal of `execute.py`'s options."""
    err = io.StringIO()
    with contextlib.redirect_stderr(err), raises(SystemExit):
        execute_main(argv)
    return err.getvalue()


def test_a_memory_limit_of_no_bytes_is_refused():
    assert "--max-rss takes more than 0 GiB" in refused(["tpch", "--max-rss", "0"])


def test_a_resume_of_a_merge_is_refused():
    assert "--resume and --merge do not go together" in refused(
        ["tpch", "--only", "q1", "--merge", "--resume"])


def test_a_query_that_the_plan_lacks_is_refused():
    assert "the plan of tpch has no query q99" in refused(["tpch", "--only", "q1,q99", "--merge"])


def test_a_run_of_some_queries_replaces_their_sections_and_keeps_the_passes_of_the_whole_run():
    whole, _ = run(pathlib.Path(tempfile.mkdtemp()))
    whole["status"].write_text("query\tstatus\tnote\nq1\tok\t-\nq3\tok\t-\nq4\twrong\t#401\n")
    kept = whole["sizes"].read_text().partition("\n== ")[0]
    for key in ("result", "sizes"):
        whole[key].write_text(whole[key].read_text().replace("== q3\n", "== q3\nbroken\n"))
    before = set(pathlib.Path(tempfile.gettempdir()).glob("fused-exec-merge-*"))
    merged(whole, {"q3"}, lambda out: run(out["sizes"].parent, only={"q3"}))
    assert set(pathlib.Path(tempfile.gettempdir()).glob("fused-exec-merge-*")) == before
    assert "broken" not in whole["result"].read_text() + whole["sizes"].read_text()
    assert whole["sizes"].read_text().partition("\n== ")[0] == kept
    assert read_statuses(whole["status"].read_text()) == {
        "q1": ("ok", "-"), "q3": ("unverified", "-"), "q4": ("wrong", "#401")}
    assert re.findall(r"^== (\S+)", whole["result"].read_text(), re.M) == ["q1", "q3", "q4"]


def test_a_data_set_that_does_not_meet_its_pin_is_refused():
    data = pathlib.Path(tempfile.mkdtemp())
    (data / "tpch.sf40").mkdir()
    (data / "tpch.sf40" / "lineitem.parquet").write_bytes(b"not the pinned file")
    with raises(SystemExit, "tpch.sf40: aggregate sha256"):
        verify("tpch.sf40", data)


def test_the_committed_outputs_of_a_benchmark_are_named_by_its_scale_factor():
    out = paths("tpcds")
    assert out["result"] == trees.REPO / "testdata/goldens/tpcds.sf40/fused-exec-result.txt"
    assert out["sizes"] == trees.REPO / "llm-wiki/artifacts/fused-exec/tpcds.sizes.txt"


if __name__ == "__main__":
    raise SystemExit(main(globals()))
