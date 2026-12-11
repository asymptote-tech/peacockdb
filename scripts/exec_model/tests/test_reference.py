"""`run.py --reference`: a stage's sections made over recorded inputs, kept on resume while those
inputs stand, made again under `--query`; an answer DuckDB's is not, a failed section unless
`differences.txt` names it; and the committed reference made over its present inputs. A worker
stands in for the runs, so the tier needs no dataset."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

import itertools
import json
from fractions import Fraction
import pathlib
import tempfile

from .harness import main, raises
from ..plans.cost_model import CONF
from ..plans.goldens import BENCHES, MODES, ROOT, Regeneration, sections
from .. import reference as reference_module
from ..plans.cost_model import load as load_cost_model
from ..reference import (
    REFERENCE, StageRun, code_digest, conf_digest, costs, generate_reference, inputs, plan_digest,
    read_inputs, statistics_digest,
)
from ..run import Task, main as run_main, tasks

CPU = "early_exit=none\nGpuUnload: output_rows=1, output_bytes=8\n  in_rows=[[1]] batch_rows=[[1]] batch_bytes=[[8]]\n"
FIRED = "fired filters=1 pruned=1 reordered=0 walled=0 reverts=0\n"
PANDAS = CPU.replace("output_bytes=8", "output_bytes=140").replace("[[8]]", "[[140]]")


class Worker:
    """A stand-in for the stage's runs: each task's canned run, the tasks it ran, and the ones it
    fails or answers wrongly."""

    def __init__(self, out: pathlib.Path, fail=(), wrong=(), files=None, cpu=CPU):
        self.log = out / f"ran-{len(list(out.glob('ran-*')))}"
        self.log.touch()
        self.fail, self.wrong, self.files, self.cpu = set(fail), set(wrong), files, cpu

    @property
    def ran(self) -> list[str]:
        """Logged to a file: the worker runs in the pool's processes."""
        return self.log.read_text().split()

    def __call__(self, task: Task) -> StageRun:
        with open(self.log, "a") as log:
            log.write(task.query + "\n")
        if task.query in self.fail:
            raise RuntimeError(f"{task.query} stopped")
        return StageRun(task, 0.0, self.cpu, PANDAS, "col 1 differs" if task.query in self.wrong else None,
                        self.files, None if self.files is None else FIRED)


def selection(*queries):
    return tasks(["tpch"], ["tp1-single"], list(queries))


def made(out: pathlib.Path, kind: str) -> dict[str, str]:
    return dict(sections((out / "tpch" / "written" / f"tp1-single.{kind}.txt").read_text()))


def test_a_section_is_kept_while_its_inputs_stand_and_made_again_when_forced():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        stopped = Worker(out, fail={"q6"})
        assert generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, stopped) == 1
        recorded = read_inputs(out / "tpch" / "written" / "inputs.txt")
        assert set(recorded) == {("tp1-single", "q1")}, recorded
        assert made(out, "cpu")["q6"].startswith("failed: RuntimeError: q6 stopped")

        resumed = Worker(out)
        assert generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, resumed) == 0
        assert resumed.ran == ["q6"], resumed.ran
        assert made(out, "cpu") == {"q1": CPU, "q6": CPU}

        forced = Worker(out)
        assert generate_reference(selection("q1"), 1, out, "written", Regeneration.SECTIONS, forced) == 0
        assert forced.ran == ["q1"], forced.ran


def test_a_section_whose_recorded_input_moved_is_made_again():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        path = out / "tpch" / "written" / "inputs.txt"
        path.write_text(path.read_text().replace(f"plan={plan_digest('tpch', 'tp1-single', 'q6')}", "plan=0"))
        again = Worker(out)
        generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, again)
        assert again.ran == ["q6"], again.ran


def test_the_costs_are_the_four_runs_and_the_pandas_bytes_beside_them():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        lines = dict(line.split(" ", 1) for line in made(out, "costs")["q1"].splitlines())
        assert list(lines) == ["planned", "optimized", "probes", "stopped", "fired", "pandas"], list(lines)
        assert lines["planned"] == lines["optimized"] and "peacockdb_cost=0 " in lines["probes"]
        assert "GpuUnload" not in lines["pandas"] and lines["pandas"] != lines["planned"]


def test_an_answer_that_is_not_duckdb_s_fails_its_section_unless_it_is_named():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        assert generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out, wrong={"q6"})) == 1
        assert made(out, "cpu")["q6"].startswith("failed: answer: col 1 differs")
        assert ("tp1-single", "q6") not in read_inputs(out / "tpch" / "written" / "inputs.txt")
        (out / "tpch" / "written" / "differences.txt").write_text(
            "# query mode node cause\nq6 * answer a cause named by hand\n")
        assert generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out, wrong={"q6"})) == 0
        assert made(out, "cpu")["q6"] == CPU


def test_inputs_stay_in_the_modes_order_whichever_modes_a_run_selects():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(tasks(["tpch"], ["tp1-single", "tp4-sized"], ["q1", "q6"]), 1, out, "written",
                           Regeneration.WHOLE, Worker(out))
        generate_reference(tasks(["tpch"], ["tp4-sized"], ["q6"]), 1, out, "written",
                           Regeneration.SECTIONS, Worker(out))
        recorded = list(read_inputs(out / "tpch" / "written" / "inputs.txt"))
        assert recorded == [("tp1-single", "q1"), ("tp1-single", "q6"), ("tp4-sized", "q1"), ("tp4-sized", "q6")], recorded


def test_a_whole_run_drops_a_section_no_query_accounts_for_from_its_inputs_too():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        directory = out / "tpch" / "written"
        # A section of a query the corpus no longer has.
        for name, line in (("tp1-single.cpu.txt", "== gone\nold\n"), ("inputs.txt", "tp1-single gone plan=0\n")):
            (directory / name).write_text((directory / name).read_text() + line)
        generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        assert list(made(out, "cpu")) == ["q1", "q6"]
        recorded = list(read_inputs(directory / "inputs.txt"))
        assert recorded == [("tp1-single", "q1"), ("tp1-single", "q6")], recorded


def test_a_whole_run_that_makes_no_section_still_drops_the_orphans_from_every_file():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        directory = out / "tpch" / "written"
        names = ("tp1-single.cpu.txt", "tp1-single.costs.txt", "inputs.txt")
        before = {name: (directory / name).read_text() for name in names}
        for name, line in (("tp1-single.cpu.txt", "== gone\nold\n"), ("tp1-single.costs.txt", "== gone\nold\n"),
                           ("inputs.txt", "tp1-single gone plan=0\n")):
            (directory / name).write_text(before[name] + line)
        assert stale(out) == ["no query accounts for tpch written tp1-single gone"], stale(out)
        idle = Worker(out)
        assert generate_reference(selection("q1"), 1, out, "written", Regeneration.WHOLE, idle) == 0
        assert idle.ran == [], idle.ran
        assert {name: (directory / name).read_text() for name in before} == before
        assert stale(out) == []

def test_a_section_over_a_stage_is_made_again_when_its_upstream_section_moved():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        files = {"ordered.txt": "node 0 GpuUnload\n", "survivors.txt": "no build\n"}
        first = Worker(out, files=files)
        generate_reference(selection("q1", "q6"), 1, out, "F", Regeneration.WHOLE, first)
        assert first.ran == ["q1", "q6"], first.ran
        assert "written" in read_inputs(out / "tpch" / "F" / "inputs.txt")["tp1-single", "q6"]
        unmoved = Worker(out, files=files)
        generate_reference(selection("q1", "q6"), 1, out, "F", Regeneration.WHOLE, unmoved)
        assert unmoved.ran == [], unmoved.ran
        upstream = out / "tpch" / "written" / "tp1-single.cpu.txt"
        upstream.write_text(upstream.read_text().replace("== q6\nearly_exit=none", "== q6\nearly_exit=moved"))
        moved = Worker(out, files=files)
        generate_reference(selection("q1", "q6"), 1, out, "F", Regeneration.WHOLE, moved)
        assert moved.ran == ["q6"], moved.ran
        assert stale(out) == []


def test_a_stage_over_written_prices_the_written_run_as_planned_and_writes_its_own_fired_line():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        cheaper = Worker(out, files={"survivors.txt": "no build\n"}, cpu=CPU.replace("output_bytes=8", "output_bytes=4"))
        generate_reference(selection("q1"), 1, out, "F", Regeneration.WHOLE, cheaper)
        body = dict(sections((out / "tpch" / "F" / "tp1-single.costs.txt").read_text()))["q1"]
        lines = dict(line.split(" ", 1) for line in body.splitlines())
        assert list(lines) == ["planned", "optimized", "probes", "stopped", "fired", "pandas"]
        assert lines["planned"] != lines["optimized"] and "fired " + lines["fired"] + "\n" == FIRED
        assert dict(sections((out / "tpch" / "F" / "tp1-single.survivors.txt").read_text())) == {"q1": "no build\n"}
        assert not (out / "tpch" / "F" / "tp1-single.cpu.txt").exists()


def lines_of(body: str) -> dict[str, str]:
    return dict(line.split(" ", 1) for line in body.splitlines())


def total(line: str) -> int:
    return int(line.split()[0].split("=")[1])


def test_a_stage_prices_its_pre_runs_and_stopped_runs_into_its_optimized_run_and_onto_their_lines():
    model, small = load_cost_model(), CPU.replace("output_bytes=8", "output_bytes=2")
    bare = lines_of(costs(StageRun(None, 0.0, CPU, PANDAS, None), model, "t", CPU))
    run = StageRun(None, 0.0, CPU, PANDAS, None, {}, FIRED, probes=((small, PANDAS),), stopped=((CPU, PANDAS),))
    lines = lines_of(costs(run, model, "t", CPU))
    assert total(lines["probes"]) == total(lines_of(costs(StageRun(None, 0.0, small, PANDAS, None), model, "t"))["planned"])
    assert total(lines["stopped"]) == total(bare["optimized"]) > 0
    assert total(lines["optimized"]) == total(bare["optimized"]) + total(lines["probes"]) + total(lines["stopped"])
    assert total(lines["pandas"]) == 3 * total(bare["pandas"]) and lines["planned"] == bare["planned"]


def test_a_run_that_reuses_a_stage_s_section_keeps_its_runs_and_adds_its_own():
    model, small = load_cost_model(), CPU.replace("output_bytes=8", "output_bytes=2")
    upstream = costs(StageRun(None, 0.0, CPU, PANDAS, None, {}, FIRED, probes=((small, PANDAS),)), model, "t", CPU)
    kept = lines_of(costs(StageRun(None, 0.0, "", "", None, {}, FIRED, reused=upstream), model, "t", CPU))
    assert kept == lines_of(upstream), kept
    more = lines_of(costs(StageRun(None, 0.0, "", "", None, {}, FIRED, reused=upstream, stopped=((CPU, PANDAS),)),
                          model, "t", CPU))
    assert more["probes"] == kept["probes"] and total(more["stopped"]) > 0
    assert total(more["optimized"]) == total(kept["optimized"]) + total(more["stopped"])
    alone = lines_of(costs(StageRun(None, 0.0, CPU, PANDAS, None), model, "t"))
    assert total(more["pandas"]) == total(kept["pandas"]) + total(alone["pandas"])


def test_a_reused_section_priced_under_another_conf_is_refused_naming_it():
    model = load_cost_model()
    upstream = costs(StageRun(None, 0.0, CPU, PANDAS, None, {}, FIRED), model, "t", CPU)
    other = upstream.replace("storage_read_bytes=", "storage_bytes=")
    with raises(ValueError, match=r"^tpch tp1-single q1: priced under another cost_model\.conf"):
        costs(StageRun(None, 0.0, "", "", None, {}, FIRED, reused=other), model, "tpch tp1-single q1", CPU)


def test_a_section_that_reuses_a_stage_is_made_again_when_that_stage_s_section_moved():
    with tempfile.TemporaryDirectory() as scratch:
        out = pathlib.Path(scratch)
        generate_reference(selection("q1", "q6"), 1, out, "written", Regeneration.WHOLE, Worker(out))
        files = {"ordered.txt": "node 0 GpuUnload\n", "survivors.txt": "no build\n"}
        generate_reference(selection("q1", "q6"), 1, out, "OF", Regeneration.WHOLE, Worker(out, files=files))
        first = Worker(out, files=files)
        generate_reference(selection("q1", "q6"), 1, out, "OPF", Regeneration.WHOLE, first)
        assert first.ran == ["q1", "q6"] and "OF" in read_inputs(out / "tpch" / "OPF" / "inputs.txt")["tp1-single", "q6"]
        upstream = out / "tpch" / "OF" / "tp1-single.survivors.txt"
        upstream.write_text(upstream.read_text().replace("== q6\nno build", "== q6\nno build moved"))
        moved = Worker(out, files=files)
        generate_reference(selection("q1", "q6"), 1, out, "OPF", Regeneration.WHOLE, moved)
        assert moved.ran == ["q6"], moved.ran


def test_a_stop_reuses_opf_s_run_where_no_build_of_it_would_stop():
    from ..optimizer.stages import run_stop

    model = load_cost_model()
    made = _opf_section(model, probes=0)
    with tempfile.TemporaryDirectory() as scratch:
        done = run_stop(Task("tpch", "tp1-single", "q1"), _planted_opf(pathlib.Path(scratch), made))
    assert (done.cpu, done.probes, done.stopped, done.files, done.reused) == ("", (), (), {}, made)
    assert done.fired == "fired filters=1 pruned=1 reordered=0 walled=0 reverts=0 probes=0 stops=0\n", done.fired


def test_a_stop_runs_where_opf_reused_of_s_run_after_its_pre_runs():
    """OPF's survivors are then OF's, estimated without the pre-runs' figures the stop reads."""
    from ..optimizer import stages

    ran = []

    def recorded(task, reference, threshold):
        ran.append(threshold)
        return StageRun(task, 0.0, CPU, PANDAS, None, {"ordered.txt": "o"}, FIRED)

    probed, stages._probed = stages._probed, recorded
    try:
        with tempfile.TemporaryDirectory() as scratch:
            out = _planted_opf(pathlib.Path(scratch), _opf_section(load_cost_model(), probes=1))
            done = stages.run_stop(Task("tpch", "tp1-single", "q1"), out)
    finally:
        stages._probed = probed
    assert (done.cpu, done.files, done.reused, ran) == (CPU, {}, None, [stages.DEFAULT_THRESHOLD]), (done, ran)


def _opf_section(model, probes: int) -> str:
    made = costs(StageRun(None, 0.0, CPU, PANDAS, None, {}, FIRED), model, "t", CPU)
    return made.replace("reverts=0\n", f"reverts=0 probes={probes}\n")


def _planted_opf(out: pathlib.Path, made: str) -> pathlib.Path:
    """An OPF reference for tpch q1 at `tp1-single` whose survivors would stop no build: one off
    by two exactly, one more than twice where something outside the builds had started."""
    survivors = ("build 0 keys=k estimated=10 rows=20 outside_started=no\n  scan 1 unstarted untouched\n"
                 "build 0,1 keys=k estimated=10 rows=50 outside_started=yes\n")
    for suffix, body in (("survivors.txt", survivors), ("costs.txt", made)):
        path = out / "tpch" / "OPF" / f"tp1-single.{suffix}"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(f"== q1\n{body}")
    return out


def test_a_conf_s_comments_and_spacing_move_nothing_and_its_numbers_do():
    text = CONF.read_text()
    assert conf_digest(text) == conf_digest("# a comment\n" + text.replace(" ", "  "))
    line = next(l for l in text.splitlines() if l and not l.startswith("#"))
    name, multiplier = line.split()[:2]
    assert conf_digest(text) != conf_digest(text.replace(line, line.replace(multiplier, multiplier + "1", 1)))


def test_the_statistics_digest_reads_their_content_not_their_bytes():
    with tempfile.TemporaryDirectory() as scratch:
        document = json.loads((ROOT / "stats" / "tpch.sf1.json").read_text())
        path = pathlib.Path(scratch) / "tpch.sf1.json"
        path.write_text(json.dumps(document, indent=7, sort_keys=False))
        assert statistics_digest("tpch") == statistics_digest("tpch", path)
        table = next(iter(document["tables"]))
        document["tables"][table]["fingerprint"]["rows"] += 1
        path.write_text(json.dumps(document))
        assert statistics_digest("tpch") != statistics_digest("tpch", path)


def test_the_statistics_digest_reads_the_counts_and_not_the_fingerprint_s_hash_or_methods():
    with tempfile.TemporaryDirectory() as scratch:
        path = pathlib.Path(scratch) / "tpch.sf1.json"

        def digest_after(change) -> str:
            document = json.loads((ROOT / "stats" / "tpch.sf1.json").read_text())
            change(document["tables"]["lineitem"])
            path.write_text(json.dumps(document))
            return statistics_digest("tpch", path)

        def hash_and_methods(table):
            table["fingerprint"]["statistics_sha256"] = "0" * 64
            for entry in [*table["columns"].values(), *table["composite"]]:
                entry["method"] = "hll"

        assert digest_after(hash_and_methods) == statistics_digest("tpch")
        for count in (lambda table: table["columns"]["l_orderkey"].update(ndv=1),
                      lambda table: table["columns"]["l_comment"].update(avg_bytes=1.0),
                      lambda table: table["composite"][0].update(ndv=1)):
            assert digest_after(count) != statistics_digest("tpch")

def test_the_code_digest_is_beside_the_inputs_and_not_one_of_them():
    assert "code" not in inputs("tpch", "written", "tp1-single", "q1")
    assert len(code_digest()) == 16


def test_only_reference_takes_a_stage():
    with raises(SystemExit):
        run_main(["--stage", "written", "--query", "q1"])


def stale(reference: pathlib.Path) -> list[str]:
    """The sections of every stage under `reference` that no query accounts for, or made over
    inputs that moved since."""
    found = []
    for bench, stage, mode in itertools.product(BENCHES, reference_module.STAGES, MODES):
        directory = reference / bench / stage
        costs = directory / f"{mode}.costs.txt"
        if not costs.exists():
            continue
        recorded = read_inputs(directory / "inputs.txt")
        planned = dict(sections((ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt").read_text()))
        for query, body in sections(costs.read_text()):
            if query not in planned:
                found.append(f"no query accounts for {bench} {stage} {mode} {query}")
            elif body.startswith("skipped: "):
                continue
            elif {k: v for k, v in recorded.get((mode, query), {}).items() if k != "code"} != inputs(
                    bench, stage, mode, query, reference):
                found.append(f"made over inputs that moved since: {bench} {stage} {mode} {query}")
    return found


def test_every_committed_section_is_made_over_its_present_inputs():
    """Red on a stale section: an input moved and the sections over it were not made again with
    `run.py --reference` (build-test.md, the moved-input rule)."""
    found = stale(REFERENCE)
    assert not found, "\n".join(found)


def test_a_run_s_nodes_are_named_by_post_order_and_priced_less_their_batches_overhead():
    from ..plans.engine_plan import parse_plans
    from ..reference import node_runs

    plan = parse_plans("== q\nGpuUnload\n  GpuLoadParquet: table=t, projections=[s@0, b@1], "
                       "partition_groups=[[[0],[1]]], lanes=1, batches=multiple, schema=[s:Utf8, b:Boolean]\n",
                       "test")["q"]
    text = ("early_exit=none\nGpuUnload: output_rows=9, output_bytes=1\n  in_rows=[[9]] batch_rows=[[9]] batch_bytes=[[1]]\n"
            "  GpuLoadParquet: table=t, output_rows=9, output_bytes=100\n"
            "    in_rows=[[]] batch_rows=[[8,1]] batch_bytes=[[60,40]]\n")
    unload, load = node_runs(plan, text)
    assert (unload.name, load.name) == ("GpuUnload@1", "GpuLoadParquet@0")
    # Per batch: Utf8 a bitmap byte and 4 offset bytes past its rows, Boolean a bitmap byte and
    # its packed bits; 8 rows round to nothing, 1 row to 7/8 of a byte twice.
    assert load.lane_rows == [9] and load.less_overhead == 100 - 2 * 4 - 3 * Fraction(7, 8), load
    # The unload's line declares no columns: its batches are its input's.
    assert unload.less_overhead == 1 - 4 - 3 * Fraction(7, 8), unload


if __name__ == "__main__":
    raise SystemExit(main(globals()))
