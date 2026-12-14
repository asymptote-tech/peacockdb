"""`check_report.py`: each guard of the mechanical check finds the fault it is for."""

import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import check_report  # noqa: E402
import inputs  # noqa: E402

sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402


def test_a_term_in_a_table_above_its_definition_is_a_finding():
    text = ("# T\n\n## 1. A\n\n| model | what |\n|---|---|\n| prefetch | the overlap |\n\n"
            "## 2. B\n\n**Prefetch** reads the next step.\n")
    assert any("'Prefetch'" in f for f in check_report.terms("doc.md", text))


def test_a_bold_term_broken_across_lines_is_a_definition():
    text = "# T\n\n## 1. A\n\nThe simulator takes **P\nlow**, a value. P low is small.\n"
    assert check_report.terms("doc.md", text) == []
    late = "# T\n\n## 1. A\n\nP low is small. The simulator takes **P\nlow**, a value.\n"
    assert any("'P low'" in f for f in check_report.terms("doc.md", late))


def test_the_title_does_not_count_as_a_use():
    text = "# Reads of a batch\n\nIntro.\n\n## 1. A\n\nA **read** is one call.\n"
    assert check_report.terms("doc.md", text) == []


def test_a_number_in_no_output_file_is_a_finding_in_any_document():
    text = "# T\n\n## 1. A\n\nThe batch took 4,321 ms and 1,234 ms.\n"
    found = check_report.numbers("design.md", text, known={"1234", "1,234"})
    assert found == ["design.md: number 4,321 is in no output file"]


def test_a_range_needs_both_ends_in_an_output_file():
    text = "# T\n\n## 1. A\n\nIt is [59.2-62.4] GB, and 36-46 GB/s.\n"
    assert check_report.numbers("r.md", text, known={"59.2", "62.4", "36", "46"}) == []
    assert check_report.numbers("r.md", text, known={"59.2", "36", "46"}) != []


def test_a_section_number_broken_across_lines_is_not_a_result():
    text = "# T\n\n## 1. A\n\nThe cut is small (section\n7.2). It took 4 ms.\n"
    assert check_report.numbers("r.md", text, known={"4"}) == []


def test_a_design_section_8_is_checked_and_the_report_section_8_is_not():
    text = "# T\n\n## 8. The stages\n\nThe load falls to 9,876 ms.\n"
    assert check_report.numbers("design.md", text, known=set()) != []
    assert check_report.numbers("report.md", text, known=set(), unchecked=("## 8.",)) == []


def test_only_the_report_skips_its_sections_of_published_numbers():
    assert check_report.unchecked_for(check_report.WIKI / "reports" / "batch-loading.md") == \
        check_report.UNCHECKED
    assert check_report.unchecked_for(check_report.WIKI / "designs" / "batch-loading.md") == ()


if __name__ == "__main__":
    raise SystemExit(main(globals()))
