"""`run.py`: the committed outputs of all benchmarks are the ones the script makes now. The checker
accepts the plans. The report keeps the mechanical rules of "Writing reports"."""

import functools
import pathlib
import re
import tempfile

import small_trees  # noqa: F401
import trees
from check import problems
from figures import Benchmark
from harness import main, raises
from run import PLANS, REPORT, plans, write
from report import render_report


@functools.lru_cache(None)
def made():
    benchmarks = {dataset: Benchmark.of(dataset) for dataset in trees.DATASETS}
    return plans(benchmarks, PLANS) | {REPORT: render_report(**benchmarks)}


def test_every_committed_output_is_the_one_the_script_makes():
    stale = [str(path.relative_to(trees.REPO)) for path, text in made().items()
             if not path.exists() or path.read_text() != text]
    assert not stale, f"run `python3 scripts/fused_plan/run.py`, then commit: {', '.join(stale)}"


def test_the_folder_holds_no_output_of_an_earlier_shape():
    assert set(PLANS.iterdir()) == {p for p in made() if p != REPORT}


def test_the_checker_accepts_the_committed_plans():
    for dataset in trees.DATASETS:
        b = Benchmark.of(dataset)
        found = problems((PLANS / f"{dataset}.txt").read_text(), b.queries, b.widths)
        assert not found, f"{dataset}: {found[:5]}"


def test_a_plan_that_the_report_does_not_fit_is_written_before_the_report_fails():
    """With 20 GiB, TPC-H reads some table again. The report has no sentence for that."""
    small = {"tpch": Benchmark.of("tpch", 20 << 30), "tpcds": Benchmark.of("tpcds"),
             "clickbench": Benchmark.of("clickbench")}
    with tempfile.TemporaryDirectory() as folder:
        out, report = pathlib.Path(folder) / "plans", pathlib.Path(folder) / "report.md"
        with raises(SystemExit, "the plans and the page are written.*more than one pass"):
            write(small, out, report)
        assert {p.name for p in out.iterdir()} == {"tpch.txt", "tpcds.txt", "clickbench.txt",
                                                  "fused-plan.html"}
        assert "budget=21474836480" in (out / "tpch.txt").read_text() and not report.exists()


def prose(text):
    """The paragraphs of the report: no headings, tables, link targets or passes per table."""
    for block in text.split("\n\n"):
        if not block.startswith(("#", "|", "<")):
            for item in re.split(r"\n(?=- )", block):
                yield re.sub(r"\]\([^)]*\)", "]", re.sub(r" \d+/\d+ \(\d+\)", "", " ".join(item.split())))


def test_the_report_has_short_sentences_and_paragraphs():
    for paragraph in prose(made()[REPORT]):
        sentences = re.split(r"(?<=[.?!:])\s+(?=[A-Z*`\"\[])", paragraph)
        assert len(sentences) <= 6, paragraph
        for s in sentences:
            assert len(s.split()) <= 25, f"{len(s.split())} words: {s}"


def test_every_link_of_the_report_resolves():
    text = made()[REPORT]
    anchors = {"#" + re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-")
               for h in re.findall(r"^#+ (.*)$", text, re.M)}
    for target in re.findall(r"\]\(([^)]*)\)", text):
        assert target in anchors or (REPORT.parent / target).exists(), target


def test_each_term_of_the_glossary_is_bold_once_before_it():
    body, glossary = made()[REPORT].lower().split("## glossary\n")
    for term in re.findall(r"\*\*(.*?)\*\*", glossary):
        assert body.count(f"**{term}**") == 1, term


if __name__ == "__main__":
    raise SystemExit(main(globals()))
