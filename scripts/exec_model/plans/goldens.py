"""Where the golden files are — the engine's under `testdata/goldens/<bench>.sf1/`, this
prototype's under `scripts/exec_model/testdata/goldens/<bench>/` — the modes they are named by, and
the `== <query>` sections every one of them is cut into, `## <query>` in a markdown page, with the
anchor GitHub gives such a heading. Nothing here imports pandas: `cost_report.py` renders without it.
"""

from __future__ import annotations

import pathlib
from enum import Enum
import re

ROOT = pathlib.Path(__file__).resolve().parents[3] / "testdata"
OUT = pathlib.Path(__file__).resolve().parents[1] / "testdata" / "goldens"
BENCHES = ("tpch", "tpcds")
#: The engine's five modes, by the name their goldens carry.
MODES = ("tp1-single", "tp1-rowgroup", "tp4-single", "tp4-rowgroup", "tp4-sized")


def engine_plan_paths() -> list[pathlib.Path]:
    """The engine's `<mode>.plans.txt` of every sf1 dataset, pbench's beside `BENCHES`: the reader
    lowers and builds all of them, though `run.py` runs `BENCHES` alone."""
    return sorted((ROOT / "goldens").glob("*.sf1/*.plans.txt"))


class Regeneration(Enum):
    """How much of a file a run owns — the engine's corpus goldens' rule (`corpus_golden.rs`)."""

    #: every query: a section no query of the corpus accounts for goes
    WHOLE = "whole"
    #: the queries named: every other section stays as it stands
    SECTIONS = "sections"


def sections(text: str, heading: str = "== ") -> list[tuple[str, str]]:
    """A file's `<heading><query>` sections, every one, in file order. What comes before the first
    heading is the file's own preamble — a markdown page's title — and no section's."""
    found = []
    for line in text.splitlines(keepends=True):
        if line.startswith(heading):
            found.append((line[len(heading):].strip(), ""))
        elif found:
            name, body = found[-1]
            found[-1] = (name, body + line)
    return found


def merged(text: str, order: list[str], made: dict[str, str], regeneration: Regeneration, heading: str = "== ",
           preamble: str = "") -> str:
    """`text` with the sections this run `made` put in: each query of `order` that has a section,
    in that order, then — where the run owns only its sections — those `order` does not name; a
    page's `preamble` before them."""
    held = dict(sections(text, heading)) | made
    kept = [(query, held[query]) for query in order if query in held]
    if regeneration is Regeneration.SECTIONS:
        kept += [(query, body) for query, body in held.items() if query not in order]
    return preamble + "".join(f"{heading}{query}\n{body}" for query, body in kept)


def anchor(heading: str) -> str:
    """GitHub's anchor for a heading: lower case, every character but a letter, a digit, `-`, `_` or a
    space dropped, each space a `-`."""
    return "#" + re.sub(r"[^\w\- ]", "", heading.strip().lower()).replace(" ", "-")
