"""The reference's stages `OPF` and `stop` (`optimizer/stages.py`) on the sf1 tables: one query per
bench made at every mode into a directory holding only the stages it is made over, equal to the
committed stage byte for byte, `inputs.txt`'s code digest aside, each mode running what the stage
adds (`OPF`'s pre-runs, `stop`'s stopped run) or reusing the stage it reads, as the sample says.
Needs the generated sf1 tables, DuckDB's committed answers and the DPhyp library, so it runs in
dataset-matrix, not the cheap tier."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

import pathlib
import shutil
import tempfile

from .harness import main
from .test_reference_corpus import run, without_code
from ..plans.goldens import MODES, sections
from ..reference import FILES, READS, REFERENCE, read_inputs

FOUR_LANES = {mode for mode in MODES if mode.startswith("tp4")}
#: per stage, one query per bench and the modes it runs what the stage adds at. tpch runs nothing
#: first: its `OPF` sample has a candidate O's order reaches, and reuses `OF`'s run. tpch q2 stops
#: at the four-lane modes only, and reuses `OPF`'s run at the others.
SAMPLES = {"OPF": {"tpch": ("q2", set()), "tpcds": ("q13", set(MODES))},
           "stop": {"tpch": ("q2", FOUR_LANES), "tpcds": ("q13", set(MODES))}}
#: the `fired` count of what each stage adds
ADDS = {"OPF": "probes", "stop": "stops"}


def made_again(stage: str) -> None:
    for bench, (query, adds) in SAMPLES[stage].items():
        with tempfile.TemporaryDirectory() as scratch:
            out = pathlib.Path(scratch)
            for over in ("written", READS[stage]):
                shutil.copytree(REFERENCE / bench / over, out / bench / over)
            committed, made = REFERENCE / bench / stage, out / bench / stage
            made.mkdir(parents=True)
            shutil.copy(committed / "differences.txt", made / "differences.txt")
            run("--reference", "--stage", stage, "--bench", bench, "--query", query, "--jobs", "1", "--out", str(out))
            for mode in MODES:
                for suffix in FILES[stage]:
                    ours = dict(sections((made / f"{mode}.{suffix}").read_text()))
                    theirs = dict(sections((committed / f"{mode}.{suffix}").read_text()))
                    assert ours == {query: theirs[query]}, f"{bench} {stage} {mode}.{suffix} {query}"
                fired = next(line for line in ours[query].splitlines() if line.startswith("fired "))
                assert (f" {ADDS[stage]}=0" not in fired) is (mode in adds), f"{bench} {stage} {mode} {query}: {fired}"
            recorded = without_code(read_inputs(committed / "inputs.txt"))
            assert without_code(read_inputs(made / "inputs.txt")) == {
                (mode, query): recorded[mode, query] for mode in MODES}, f"{bench} {stage}"


def test_a_sample_of_opf_is_made_byte_for_byte_as_committed():
    made_again("OPF")


def test_a_sample_of_stop_is_made_byte_for_byte_as_committed():
    made_again("stop")


def test_a_query_whose_pre_run_leaves_o_s_plan_reuses_of_s_run_and_pays_for_the_pre_run():
    # tpcds q3 at tp4: its pre-run keeps every row group of store_sales and the order made again is O's.
    from ..optimizer.stages import run_probe_first
    from ..run import Task

    done = run_probe_first(Task("tpcds", "tp4-single", "q3"), REFERENCE)
    of = dict(sections((REFERENCE / "tpcds" / "OF" / "tp4-single.costs.txt").read_text()))["q3"]
    assert (done.cpu, done.reused, len(done.probes)) == ("", of, 1), (done.cpu[:80], len(done.probes))
    assert done.fired.endswith(" probes=1\n"), done.fired


if __name__ == "__main__":
    raise SystemExit(main(globals()))
