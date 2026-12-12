"""The reference: each stage's run of the corpus under `Fidelity.ENGINE`, committed under
`testdata/reference/<bench>/<stage>/` as the base later stages are measured against (`run.py
--reference`). Per mode, `<mode>.cpu.txt` is the run in the engine's format and widths and
`<mode>.costs.txt` the goldens' five lines plus `pandas`, the same run in pandas' bytes.
`inputs.txt` holds per section the digests of its inputs and of the code beside them; a section
whose inputs stand is kept. `differences.txt`, kept by hand, lists what a stage does apart from
the engine: `<query> <mode|*> <Kind@post-order|scan|cluster|answer> <cause>`. Stage `written` is
the written plan held to DuckDB's answer; `F`, `O` and `OF` (`optimizer/stages.py`) price it and
their own plan, each with its `fired` line, and write what they decided in place of a `.cpu.txt`.
"""

from __future__ import annotations

import functools
import hashlib
import json
import os
import pathlib
import re
import time
from collections.abc import Callable
from concurrent.futures import ProcessPoolExecutor, as_completed
from dataclasses import dataclass, fields
from fractions import Fraction

from .cost_report import QueryCost, run_text, section as cost_section
from .fidelity import Fidelity
from .optimizer.fired import Fired
from .plans.answers import duckdb_sections, held_to_duckdb
from .plans.cost_model import CONF, CostModel, load as load_cost_model, parse as parse_cost_model
from .plans.engine_nodes import build
from .plans.engine_plan import EngineNode, read_plans
from .plans.engine_run import CORPUS_BUDGET, execute, render_run
from .plans.goldens import MODES, ROOT, Regeneration, merged, sections
from .plans.tables import ParquetTables
from .plans.widths import overhead

HERE = pathlib.Path(__file__).resolve().parent
REFERENCE = HERE / "testdata" / "reference"
#: each stage, and the stage it is made over
STAGES: dict[str, str | None] = {"written": None, "F": "written", "O": "written", "OF": "written"}
#: each file a stage writes per mode, by suffix
FILES = {"written": ("cpu.txt", "costs.txt"), **{stage: ("ordered.txt", "survivors.txt", "costs.txt")
                                                 for stage in ("F", "O", "OF")}}


@dataclass(frozen=True)
class StageRun:
    """What a worker returns: the stage's run in the engine's widths and in pandas', where its
    answer is not DuckDB's, what differs, and for a stage over `written` its files but the costs,
    by suffix, and its `fired` line."""

    task: object
    seconds: float
    cpu: str
    pandas: str
    mismatch: str | None
    files: dict[str, str] | None = None
    fired: str | None = None


def output_schema(plan: EngineNode):
    """The answer's columns: the unload's line declares none, its input's do."""
    while not plan.schema:
        plan = plan.children[0]
    return plan.schema


def run_written(task) -> StageRun:
    """The written plan run under the engine's fidelity, its answer held to DuckDB's."""
    plan = read_plans(ROOT / "goldens" / f"{task.bench}.sf1" / f"{task.mode}.plans.txt")[task.query]
    start = time.monotonic()
    got, driver = execute(build(plan, ParquetTables(ROOT / f"{task.bench}.sf1"), fidelity=Fidelity.ENGINE),
                          CORPUS_BUDGET, Fidelity.ENGINE)
    try:
        held_to_duckdb(task.bench, task.query, got, output_schema(plan), duckdb_sections(task.bench)[task.query])
        mismatch = None
    except AssertionError as error:
        mismatch = str(error)
    return StageRun(task, time.monotonic() - start, render_run(plan, driver, Fidelity.ENGINE),
                    render_run(plan, driver), mismatch)


def workers() -> dict[str, Callable]:
    from .optimizer.stages import WORKERS
    return {"written": run_written} | WORKERS


# -- inputs ----------------------------------------------------------------------------------

def _digest(text: str) -> str:
    return hashlib.sha256(text.encode()).hexdigest()[:16]


def plan_digest(bench: str, mode: str, query: str) -> str:
    text = (ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt").read_text()
    return _digest(dict(sections(text))[query])


def statistics_digest(bench: str, sidecar: pathlib.Path | None = None) -> str:
    """The statistics' counts — rows, each column's NDV and mean length, each composite's NDV —
    not the file's bytes, the footers' hash or how a count was made: a change of format moves
    nothing."""
    document = json.loads((sidecar or ROOT / "stats" / f"{bench}.sf1.json").read_text())
    counts = {
        name: {"rows": table["fingerprint"]["rows"],
               "columns": {column: {key: entry[key] for key in ("ndv", "avg_bytes") if key in entry}
                           for column, entry in table["columns"].items()},
               "composite": sorted((sorted(entry["columns"]), entry["ndv"]) for entry in table.get("composite", []))}
        for name, table in document["tables"].items()
    }
    return _digest(json.dumps(counts, sort_keys=True, separators=(",", ":")))


@functools.cache
def samples_digest(bench: str) -> str:
    from .optimizer.samples import Samples, samples_path
    return Samples.load(samples_path(ROOT / f"{bench}.sf1")).digest()


def conf_digest(text: str | None = None) -> str:
    """`cost_model.conf`'s categories as parsed: a comment or spacing moves nothing."""
    model = parse_cost_model(CONF.read_text() if text is None else text)
    return _digest(repr([(c.name, c.multiplier, sorted(c.nodes)) for c in model.categories]))


def code_digest() -> str:
    """The prototype's code outside its tests and test data, recorded beside the inputs and not
    one of them."""
    digest = hashlib.sha256()
    for path in sorted(HERE.rglob("*.py")):
        relative = path.relative_to(HERE)
        if relative.parts[0] in ("tests", "testdata"):
            continue
        digest.update(str(relative).encode() + b"\0" + path.read_bytes() + b"\0")
    return digest.hexdigest()[:16]


def inputs(bench: str, stage: str, mode: str, query: str, root: pathlib.Path = REFERENCE) -> dict[str, str]:
    """What a section of `stage` under `root` is made over: with the inputs every stage has, the
    section of the stage it is made over (`STAGES`), `-` while that has none."""
    from .optimizer.stages import reads_samples

    found = {"plan": plan_digest(bench, mode, query), "statistics": statistics_digest(bench),
             "conf": conf_digest()}
    if reads_samples(stage):
        found["samples"] = samples_digest(bench)
    if (upstream := STAGES[stage]) is not None:
        section = dict(sections(_text(root / bench / upstream / f"{mode}.cpu.txt"))).get(query)
        found[upstream] = "-" if section is None else _digest(section)
    return found


def read_inputs(path: pathlib.Path) -> dict[tuple[str, str], dict[str, str]]:
    """`inputs.txt` as {(mode, query): {input: digest}}, the code's digest among them."""
    if not path.exists():
        return {}
    recorded = {}
    for line in path.read_text().splitlines():
        mode, query, *pairs = line.split()
        recorded[mode, query] = dict(pair.split("=", 1) for pair in pairs)
    return recorded


def _write_inputs(path: pathlib.Path, recorded: dict, order: dict[str, list[str]],
                  regeneration: Regeneration) -> None:
    """In the modes' order, then each mode's corpus order; a mode the run did not select keeps the
    order it was recorded in, which was its corpus order. Over the whole corpus a selected mode's
    line no query accounts for goes, as its section does (`merged`)."""
    if regeneration is Regeneration.WHOLE:
        recorded = {(mode, query): line for (mode, query), line in recorded.items()
                    if mode not in order or query in order[mode]}
    held = {key: at for at, key in enumerate(recorded)}

    def rank(key):
        mode, query = key
        queries = order.get(mode, ())
        return MODES.index(mode), (queries.index(query) if query in queries else len(queries) + held[key])

    lines = [f"{mode} {query} " + " ".join(f"{k}={v}" for k, v in recorded[mode, query].items())
             for mode, query in sorted(recorded, key=rank)]
    _replace(path, "".join(line + "\n" for line in lines))


# -- differences -----------------------------------------------------------------------------

@dataclass(frozen=True)
class Difference:
    query: str
    #: a mode, or `*` for every one
    mode: str
    #: `Kind@post-order`, `scan` or `cluster` (stages F, O and OF), or `answer`
    node: str
    cause: str


def read_differences(path: pathlib.Path) -> list[Difference]:
    if not path.exists():
        return []
    found = []
    for line in path.read_text().splitlines():
        if line.strip() and not line.startswith("#"):
            query, mode, node, cause = line.split(maxsplit=3)
            found.append(Difference(query, mode, node, cause))
    return found


def listed(differences: list[Difference], query: str, mode: str, node: str) -> bool:
    return any(d.query == query and d.mode in (mode, "*") and d.node == node for d in differences)


# -- the run ---------------------------------------------------------------------------------

def costs(run: StageRun, model: CostModel, context: str, written: str | None = None) -> str:
    """The stage's costs: `written`'s run, the written stage's, as planned, the stage's as
    optimized, and pre-runs and stops none; the written stage runs its plan once."""
    cost, none = model.price(run.cpu, context), model.price("", context)
    planned = cost if written is None else model.price(written, context)
    zero = Fired(**{f.name: 0 for f in fields(Fired)})
    lines = cost_section(QueryCost(planned, cost, none, none, zero), model)
    if run.fired is not None:
        lines = "".join(line + "\n" for line in lines.splitlines() if not line.startswith("fired ")) + run.fired
    return lines + "pandas " + run_text(model.price(run.pandas, context), model) + "\n"


def generate_reference(selection, jobs: int, out: pathlib.Path, stage: str, regeneration: Regeneration,
                       worker: Callable | None = None) -> int:
    """The selection's sections of `stage` under `out`, each written as its run ends, so a stop
    loses only the runs under way. Over the whole corpus a section whose recorded inputs stand is
    kept; the queries named (`SECTIONS`) are made again whatever they record. 1 where a run failed
    or answered other than DuckDB unlisted."""
    forced = regeneration is Regeneration.SECTIONS
    worker = worker or workers()[stage]
    files = FILES[stage]
    model, failed, start = load_cost_model(), [], time.monotonic()
    order = {}
    for (bench, mode), queries in selection.order.items():
        order.setdefault(bench, {})[mode] = queries
    todo = []
    for task in selection.work:
        directory = out / task.bench / stage
        present = inputs(task.bench, stage, task.mode, task.query, out)
        recorded = read_inputs(directory / "inputs.txt").get((task.mode, task.query), {})
        kept = not forced and {k: v for k, v in recorded.items() if k != "code"} == present and all(
            task.query in dict(sections(_text(directory / f"{task.mode}.{suffix}"))) for suffix in files)
        if not kept:
            todo.append(task)
    # Over the whole corpus every selected file is rewritten here, so a section no query accounts
    # for goes even when no run ends.
    for (bench, mode), skipped in selection.skipped.items():
        if skipped or regeneration is Regeneration.WHOLE:
            for suffix in files:
                _write(out / bench / stage / f"{mode}.{suffix}", selection.order[bench, mode], skipped, regeneration)
    if regeneration is Regeneration.WHOLE:
        for bench in order:
            path = out / bench / stage / "inputs.txt"
            _write_inputs(path, read_inputs(path), order[bench], regeneration)
    code = code_digest()
    with ProcessPoolExecutor(jobs) as pool:
        futures = {pool.submit(worker, task): task for task in todo}
        for future in as_completed(futures):
            task = futures[future]
            directory = out / task.bench / stage
            differences = read_differences(directory / "differences.txt")
            try:
                done = future.result()
                if done.mismatch is not None and not listed(differences, task.query, task.mode, "answer"):
                    raise _Unanswered(done.mismatch)
                context = f"{task.bench} {task.mode} {task.query}"
                if STAGES[stage] is None:
                    bodies = {"cpu.txt": done.cpu, "costs.txt": costs(done, model, context)}
                else:
                    written = dict(sections(_text(out / task.bench / STAGES[stage] / f"{task.mode}.cpu.txt")))
                    if task.query not in written or written[task.query].startswith(("failed", "skipped")):
                        raise ValueError(f"no {STAGES[stage]} run of {task.query} at {task.mode} under {out}")
                    bodies = done.files | {"costs.txt": costs(done, model, context, written[task.query])}
            except Exception as error:
                failed.append(task)
                note = (f"failed: answer: {error}\n" if isinstance(error, _Unanswered)
                        else f"failed: {type(error).__name__}: {error}\n")
                for suffix in files:
                    _write(directory / f"{task.mode}.{suffix}", selection.order[task.bench, task.mode],
                           {task.query: note}, regeneration)
                recorded = read_inputs(directory / "inputs.txt")
                recorded.pop((task.mode, task.query), None)
                _write_inputs(directory / "inputs.txt", recorded, order[task.bench], regeneration)
                print(f"{task.bench} {stage} {task.mode} {task.query}: FAILED {note.strip()}", flush=True)
                continue
            for suffix, body in bodies.items():
                _write(directory / f"{task.mode}.{suffix}", selection.order[task.bench, task.mode], {task.query: body},
                       regeneration)
            # Last: a stop before it leaves the section to be made again.
            recorded = read_inputs(directory / "inputs.txt")
            recorded[task.mode, task.query] = inputs(task.bench, stage, task.mode, task.query, out) | {"code": code}
            _write_inputs(directory / "inputs.txt", recorded, order[task.bench], regeneration)
            print(f"{task.bench} {stage} {task.mode} {task.query}: {done.seconds:.1f} s", flush=True)
    print(f"{len(todo)} runs of {len(selection.work)} in {time.monotonic() - start:.1f} s, "
          f"{len(failed)} failed", flush=True)
    return 1 if failed else 0


class _Unanswered(Exception):
    """A run whose answer is not DuckDB's, and which `differences.txt` does not name."""


def _text(path: pathlib.Path) -> str:
    return path.read_text() if path.exists() else ""


def _write(path: pathlib.Path, order: list[str], made: dict[str, str], regeneration: Regeneration) -> None:
    _replace(path, merged(_text(path), order, made, regeneration))


def _replace(path: pathlib.Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(text)
    os.replace(staged, path)


# -- a run's nodes ---------------------------------------------------------------------------

@dataclass(frozen=True)
class NodeRun:
    """One node of a run in the engine's `cpu.txt` format: `Kind@post-order`, its bytes less what
    its batches' boundaries add, and its rows per lane."""

    kind: str
    name: str
    output_bytes: int
    less_overhead: Fraction
    lane_rows: list[int]

    def equal(self, other: NodeRun) -> bool:
        return self.less_overhead == other.less_overhead and self.lane_rows == other.lane_rows


def node_runs(plan: EngineNode, text: str) -> list[NodeRun]:
    """`text`, a run of `plan`, node by node in the order it prints them; each batch's overhead
    from the node's declared columns (an unload's, which declares none, from its input's)."""
    lines = [line for line in text.splitlines() if not line.startswith("early_exit")]
    nodes, stack = [], [plan]
    while stack:
        node = stack.pop()
        nodes.append(node)
        stack.extend(reversed(node.children))
    post = {id(node): at for at, node in enumerate(_post_order(plan))}
    found = []
    for node, head, detail in zip(nodes, lines[::2], lines[1::2], strict=True):
        kind = head.strip().split(":")[0]
        if kind != node.kind:
            raise ValueError(f"a run's {kind} where its plan has {node.kind}")
        rows = json.loads(re.search(r"batch_rows=(\S+)", detail)[1])
        output = int(re.search(r"output_bytes=(\d+)", head)[1])
        types = [t for _, t in output_schema(node)]
        found.append(NodeRun(kind, f"{kind}@{post[id(node)]}", output,
                             output - sum(overhead(types, r) for lane in rows for r in lane),
                             [sum(lane) for lane in rows]))
    return found


def _post_order(plan: EngineNode):
    for child in plan.children:
        yield from _post_order(child)
    yield plan
