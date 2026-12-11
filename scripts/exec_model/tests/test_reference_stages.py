"""The reference's stages over `written` (`optimizer/stages.py`) on the sf1 tables: a sample of each
made into a directory holding only the written stage equal to the committed stage byte for byte,
`inputs.txt`'s code digest aside; and what each stage decides at plan time from every plan golden
equal to the committed `F/<mode>.ordered.txt`, `O/tp1-single.ordered.txt` and
`OF/<mode>.ordered.txt`, so that a change that moves an order or an estimate is red until the
reference is made again; and the samples the stages read, written again
from the data by `testdata/gen_samples.py`, byte for byte. Needs the generated sf1 tables, DuckDB's
committed answers and the DPhyp library, so it runs in dataset-matrix, not the cheap tier."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

import pathlib
import shutil
import subprocess
import sys
import tempfile

from .harness import main
from .test_reference_corpus import run, without_code
from ..optimizer.pipeline import mode_shape
from ..optimizer.rule_r import Condition, RuledStatistics
from ..optimizer.samples import Samples, samples_path
from ..optimizer.probe_first import planned, render_probe_first
from ..optimizer.stages import CONDITION, STAGE_MODES, decided
from ..plans.cost_model import load as load_cost_model
from ..plans.tables import ParquetTables
from ..optimizer.stats import Statistics
from ..plans.engine_plan import EngineNode, read_plans
from ..plans.goldens import MODES, ROOT, sections
from ..reference import FILES, REFERENCE, read_inputs

#: one query per bench whose filters fire and whose order moves, run at each stage's modes
SAMPLE = {"tpch": "q2", "tpcds": "q1"}


def test_a_sample_of_each_stage_is_made_byte_for_byte_as_committed():
    for stage in ("F", "O", "OF"):
        modes = STAGE_MODES.get(stage, MODES)
        with tempfile.TemporaryDirectory() as scratch:
            out = pathlib.Path(scratch)
            for bench, query in SAMPLE.items():
                shutil.copytree(REFERENCE / bench / "written", out / bench / "written")
                committed, made = REFERENCE / bench / stage, out / bench / stage
                made.mkdir(parents=True)
                shutil.copy(committed / "differences.txt", made / "differences.txt")
                run("--reference", "--stage", stage, "--bench", bench, "--query", query, "--jobs", "1",
                    "--out", str(out))
                for mode in modes:
                    for suffix in FILES[stage]:
                        ours = dict(sections((made / f"{mode}.{suffix}").read_text()))
                        theirs = dict(sections((committed / f"{mode}.{suffix}").read_text()))
                        assert ours == {query: theirs[query]}, f"{bench} {stage} {mode}.{suffix} {query}"
                recorded = without_code(read_inputs(committed / "inputs.txt"))
                assert without_code(read_inputs(made / "inputs.txt")) == {
                    (mode, query): recorded[mode, query] for mode in modes}, f"{bench} {stage}"


#: `OPF/<mode>.ordered.txt`'s lines a pre-run's run writes: its rows, its figures, the scans pruned
RUN_LINES = ("  rows estimated=", "  measured ", "pruned ")


def at_plan_time(section: str) -> str:
    """An OPF section's lines made before any run: up to the second order, less a pre-run's."""
    return "".join(line for line in section.split("second order\n")[0].splitlines(keepends=True)
                   if not line.startswith(RUN_LINES))


def test_every_order_is_the_committed_one():
    moved = []
    model = load_cost_model()
    for bench in ("tpch", "tpcds"):
        data = ROOT / f"{bench}.sf1"
        stats, tables = RuledStatistics(Statistics(data)), ParquetTables(data)
        samples = Samples.load(samples_path(data)) if CONDITION is Condition.SAMPLED else None
        for stage, modes in (("F", MODES), ("O", STAGE_MODES["O"]), ("OF", MODES), ("OPF", MODES)):
            for mode in modes:
                committed = dict(sections((REFERENCE / bench / stage / f"{mode}.ordered.txt").read_text()))
                plans = read_plans(ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt")
                for query, plan in plans.items():
                    if not isinstance(plan, EngineNode):
                        continue
                    first, _, text = decided(plan, stats, mode_shape(mode).lanes, CONDITION, samples, stage != "F")
                    found = committed.get(query)
                    if stage == "OPF":
                        made = planned(first, stats, tables, CONDITION, samples, model)
                        text += "".join(line + "\n" for line in render_probe_first(made))
                        found = None if found is None else at_plan_time(found)
                    if found != text:
                        moved.append(f"{bench} {stage} {mode} {query}")
    assert not moved, "orders moved; make the reference again (run.py --reference --stage F, O, OF, OPF):\n" + \
        "\n".join(moved)


def test_the_committed_samples_are_what_gen_samples_writes_from_the_data():
    script = ROOT / "gen_samples.py"
    for bench in ("tpch", "tpcds"):
        with tempfile.TemporaryDirectory() as scratch:
            made = pathlib.Path(scratch) / "made.samples"
            subprocess.run([sys.executable, str(script), "--bench", bench, "--sf", "1", "--out", str(made)],
                           check=True, capture_output=True, timeout=600)
            assert made.read_bytes() == samples_path(ROOT / f"{bench}.sf1").read_bytes(), bench


if __name__ == "__main__":
    raise SystemExit(main(globals()))
