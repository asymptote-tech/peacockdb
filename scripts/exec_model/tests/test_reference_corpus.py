"""`run.py --reference` over the sf1 tables: a sample made into an empty directory equal to the
committed written stage byte for byte, `inputs.txt`'s code digest aside; a stage stopped before
some of its sections resumed to the committed files, running only those; and a default run's
sections still today's. Needs the generated sf1 tables, DuckDB's committed answers and the DPhyp
library, so it runs in dataset-matrix, not the cheap tier."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

import hashlib
import pathlib
import shutil
import subprocess
import sys
import tempfile

from .harness import main
from ..plans.goldens import MODES, OUT, sections
from ..reference import REFERENCE, read_inputs

RUN = pathlib.Path(__file__).resolve().parents[1] / "run.py"
#: one cheap query per bench, run at every mode
SAMPLE = {"tpch": "q11", "tpcds": "q41"}


def run(*arguments: str) -> str:
    done = subprocess.run([sys.executable, str(RUN), *arguments], check=True, timeout=1800,
                          capture_output=True, text=True)
    return done.stdout


def listing(root: pathlib.Path) -> dict[str, tuple[int, str]]:
    """Every file under `root` by its path: its modification time and its bytes' digest."""
    return {str(path.relative_to(root)): (path.stat().st_mtime_ns, hashlib.sha256(path.read_bytes()).hexdigest())
            for path in sorted(root.rglob("*")) if path.is_file()}


def without_code(recorded):
    return {key: {k: v for k, v in digests.items() if k != "code"} for key, digests in recorded.items()}


def test_a_sample_is_made_byte_for_byte_as_committed():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        for bench, query in SAMPLE.items():
            committed, made = REFERENCE / bench / "written", out / bench / "written"
            made.mkdir(parents=True)
            shutil.copy(committed / "differences.txt", made / "differences.txt")
            run("--reference", "--bench", bench, "--query", query, "--jobs", "1", "--out", str(out))
            for mode in MODES:
                for suffix in ("cpu.txt", "costs.txt"):
                    ours = dict(sections((made / f"{mode}.{suffix}").read_text()))
                    theirs = dict(sections((committed / f"{mode}.{suffix}").read_text()))
                    assert ours == {query: theirs[query]}, f"{bench} {mode}.{suffix} {query}"
            recorded = without_code(read_inputs(committed / "inputs.txt"))
            assert without_code(read_inputs(made / "inputs.txt")) == {
                (mode, query): recorded[mode, query] for mode in MODES}, bench


def test_a_stopped_stage_resumes_running_only_what_it_had_not_made():
    bench, query, modes = "tpch", SAMPLE["tpch"], ["tp1-single", "tp4-sized"]
    with tempfile.TemporaryDirectory() as scratch:
        stage = pathlib.Path(scratch) / bench / "written"
        shutil.copytree(REFERENCE / bench / "written", stage)
        # Stopped before the sample's sections at two modes were made: their inputs unrecorded.
        lines = (stage / "inputs.txt").read_text().splitlines(keepends=True)
        (stage / "inputs.txt").write_text("".join(
            line for line in lines if line.split()[:2] not in ([mode, query] for mode in modes)))
        log = run("--reference", "--bench", bench, "--mode", *modes, "--jobs", "2", "--out", scratch)
        assert "\n2 runs of " in "\n" + log, log
        for path in sorted((REFERENCE / bench / "written").iterdir()):
            if path.name == "inputs.txt":
                resumed, committed = read_inputs(stage / path.name), read_inputs(path)
                assert list(resumed) == list(committed), "inputs.txt's sections out of their order"
                assert without_code(resumed) == without_code(committed)
            else:
                assert (stage / path.name).read_bytes() == path.read_bytes(), path.name


def test_a_default_run_writes_what_it_wrote_before_the_reference():
    bench, query, mode = "tpch", SAMPLE["tpch"], "tp4-single"
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        before = listing(REFERENCE)
        run("--bench", bench, "--mode", mode, "--query", query, "--jobs", "1", "--out", scratch)
        assert listing(REFERENCE) == before, "a default run wrote under the reference"
        for suffix in ("cpu.txt", "costs.txt", "optimizer.txt", "plandiff.txt"):
            ours = dict(sections((out / bench / f"{mode}.{suffix}").read_text()))
            theirs = dict(sections((OUT / bench / f"{mode}.{suffix}").read_text()))
            assert ours == {query: theirs[query]}, suffix


if __name__ == "__main__":
    raise SystemExit(main(globals()))
