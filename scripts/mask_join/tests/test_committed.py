"""The committed run against the checks of the spec, and the report against the committed files and
the mechanical rules of "Writing reports". The fused-plan report states the measured crossings."""

import re

import support  # noqa: F401
from harness import main
from mask_report import REPORT, RUN, Run, _range, committed_masks, render_report
from points import GRID, problems, read_rows

FUSED_PLAN = REPORT.parent / "fused-plan.md"


def rows():
    return read_rows(RUN.read_text())


def test_the_committed_run_has_a_row_per_variant_and_point_of_the_grid():
    assert len(rows()) == 2 * len(GRID.points()) == 128


def test_the_committed_run_breaks_no_check_of_the_spec():
    assert problems(rows()) == []


def test_the_report_follows_from_the_committed_files():
    assert REPORT.read_text() == render_report(rows(), committed_masks()), \
        "run `scripts/build-test.sh -- python3 scripts/mask_join/mask_report.py`, then commit"


def prose(text):
    """The paragraphs and list items of the report: no headings, tables or link targets."""
    for block in text.split("\n\n"):
        if not block.startswith(("#", "|", "<")):
            for item in re.split(r"\n(?=- )", block):
                yield re.sub(r"\]\([^)]*\)", "]", " ".join(item.split()))


def test_the_report_has_short_sentences_and_paragraphs():
    for paragraph in prose(REPORT.read_text()):
        # A rule's bold statement ends its sentence inside the bold: "**One call.** The next".
        sentences = re.split(r"(?:(?<=[.?!:])|(?<=[.?!:]\*\*))\s+(?=[A-Z*`\"\[])", paragraph)
        assert len(sentences) <= 6, paragraph
        for s in sentences:
            assert len(s.split()) <= 25, f"{len(s.split())} words: {s}"


def test_every_link_of_the_report_resolves():
    text = REPORT.read_text()
    anchors = {"#" + re.sub(r"[^\w -]", "", h.lower()).replace(" ", "-")
               for h in re.findall(r"^#+ (.*)$", text, re.M)}
    for target in re.findall(r"\]\(([^)]*)\)", text):
        assert target in anchors or (REPORT.parent / target).exists(), target


def glossary_problems(text):
    """The glossary terms not bold once before it, and the bold terms before it that it lacks."""
    body, rest = text.lower().split("## glossary\n")
    terms = re.findall(r"\*\*(.*?)\*\*", rest.split("\n## ")[0])
    out = [f"{t}: bold {body.count(f'**{t}**')} times before the glossary" for t in terms
           if body.count(f"**{t}**") != 1]
    return out + [f"{t}: not in the glossary" for t in re.findall(r"\*\*(.*?)\*\*", body)
                  if t not in terms]


def test_each_term_of_the_glossary_is_bold_once_before_it_and_each_bold_term_is_in_it():
    assert glossary_problems(REPORT.read_text()) == []
    text = REPORT.read_text().replace("A **point** is", "A **point** is a **spot**:", 1)
    assert glossary_problems(text) == ["spot: not in the glossary"]


def test_the_fused_plan_report_states_the_crossing_of_each_string_setting_and_links_this_report():
    run = Run(rows(), GRID)
    text = " ".join(FUSED_PLAN.read_text().split())
    assert text.count("(mask-join.md)") == 2
    assert ("Without a string column, the two took the same time at a selectivity "
            f"{_range(run.crossings('off'))} ") in text
    assert f"With one, they did {_range(run.crossings('on'))}." in text


if __name__ == "__main__":
    raise SystemExit(main(globals()))
