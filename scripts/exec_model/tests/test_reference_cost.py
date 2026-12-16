"""The written stage against the engine: per query, mode and node, the bytes less each side's
per-batch overhead (`plans/widths.overhead`, from that side's own batches) equal, and the rows
per lane, or the node named in `written/differences.txt`; the rows per lane of every scatter
whose input is equal and unnamed equal at the four-lane modes, with no exception. Red when either
side moves: the engine's `<mode>-mini.cpu.txt` or the stage's `<mode>.cpu.txt`. Reads committed
files only."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[3]))
    __package__ = "scripts.exec_model.tests"

from .harness import main
from ..plans.engine_plan import EngineNode, parse_plans, read_plans
from ..plans.goldens import BENCHES, MODES, ROOT, sections
from ..reference import REFERENCE, Difference, listed, node_runs, read_differences

FOUR_LANES = ("tp4-single", "tp4-rowgroup", "tp4-sized")


def compared():
    """Per (bench, mode, query, node): the stage's node and the engine's, side by side."""
    for bench in BENCHES:
        stage = REFERENCE / bench / "written"
        differences = read_differences(stage / "differences.txt")
        for mode in MODES:
            plans = read_plans(ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt")
            engine = dict(sections((ROOT / "goldens" / f"{bench}.sf1" / f"{mode}-mini.cpu.txt").read_text()))
            ours = dict(sections((stage / f"{mode}.cpu.txt").read_text()))
            for query, plan in plans.items():
                if not isinstance(plan, EngineNode):
                    continue
                yield bench, mode, query, plan, ours.get(query), engine.get(query), differences


def test_every_node_of_the_written_stage_is_the_engine_s_less_its_overhead_or_named():
    unnamed, sections_missing = [], []
    for bench, mode, query, plan, ours, engine, differences in compared():
        if ours is None or engine is None or ours.startswith("failed") or engine.startswith("failed"):
            sections_missing.append(f"{bench} {mode} {query}")
            continue
        unnamed += apart(plan, ours, engine, differences, bench, mode, query)
    assert not sections_missing, f"no run on one side: {sections_missing}"
    assert not unnamed, "nodes apart from the engine and not named:\n" + "\n".join(unnamed)


def apart(plan, ours: str, engine: str, differences, bench: str, mode: str, query: str) -> list[str]:
    """Each node of `ours` apart from `engine`'s and not listed, named with both sides' figures."""
    found = []
    for mine, theirs in zip(node_runs(plan, ours), node_runs(plan, engine), strict=True):
        if mine.equal(theirs) or listed(differences, query, mode, mine.name):
            continue
        found.append(f"{bench} {query} {mode} {mine.name}: {float(mine.less_overhead)} "
                     f"vs {float(theirs.less_overhead)}, lanes {mine.lane_rows} vs {theirs.lane_rows}")
    return found


def test_a_node_apart_from_the_engine_is_named_with_both_sides_figures_unless_listed():
    plan = parse_plans("== q\nGpuUnload\n  GpuLoadParquet: table=t, projections=[k@0], "
                       "partition_groups=[[[0]]], lanes=1, batches=multiple, schema=[k:Int64]\n", "test")["q"]
    run = ("early_exit=none\nGpuUnload: output_rows=8, output_bytes={0}\n  in_rows=[[8]] batch_rows=[[8]] batch_bytes=[[{0}]]\n"
           "  GpuLoadParquet: table=t, output_rows=8, output_bytes={0}\n    in_rows=[[]] batch_rows=[[8]] batch_bytes=[[{0}]]\n")
    found = apart(plan, run.format(65), run.format(72), [], "tpch", "tp1-single", "q")
    assert found == ["tpch q tp1-single GpuUnload@1: 65.0 vs 72.0, lanes [8] vs [8]",
                     "tpch q tp1-single GpuLoadParquet@0: 65.0 vs 72.0, lanes [8] vs [8]"], found
    listed_load = [Difference("q", "*", "GpuLoadParquet@0", "a cause")]
    assert apart(plan, run.format(65), run.format(72), listed_load, "tpch", "tp1-single", "q") == found[:1]


def test_every_scatter_over_an_equal_input_lanes_its_rows_as_the_engine_does():
    laned_apart = []
    for bench, mode, query, plan, ours, engine, differences in compared():
        if mode not in FOUR_LANES or ours is None or engine is None or ours.startswith("failed"):
            continue
        mine, theirs = node_runs(plan, ours), node_runs(plan, engine)
        for at, node in enumerate(mine):
            if node.kind != "GpuEmitPartitions":
                continue
            child = at + 1
            if not mine[child].equal(theirs[child]) or listed(differences, query, mode, mine[child].name):
                continue
            if node.lane_rows != theirs[at].lane_rows:
                laned_apart.append(f"{bench} {query} {mode} {node.name}: {node.lane_rows} vs {theirs[at].lane_rows}")
    assert not laned_apart, "scatters laning apart from the engine:\n" + "\n".join(laned_apart)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
