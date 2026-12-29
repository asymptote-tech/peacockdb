#!/usr/bin/env python3
"""The files that follow from the committed outputs of the runs: `llm-wiki/artifacts/fused-exec/<ds>.txt`
for each benchmark, and the report `llm-wiki/reports/fused-exec.md` from `report.md.in`. Run it as
`scripts/build-test.sh -- python3 scripts/fused_exec/exec_report.py` after the Rust check has set the
statuses.
"""

import os
import pathlib
import statistics
import sys
import textwrap

if __name__ == "__main__":
    HERE = os.path.dirname(os.path.abspath(__file__))
    sys.path[1:1] = [os.path.join(HERE, "..", "fused_plan"), os.path.join(HERE, "..", "..")]

import trees  # noqa: E402
from causes import LANES, PRICED_PER_BATCH, SORT_PER_BATCH, TIES, AnswerPlace, NodePlace  # noqa: E402
from engine import SHARE_ROUNDING  # noqa: E402
from figures import Benchmark  # noqa: E402
from flow import Flow  # noqa: E402
from outputs import (comparison_text, node_checks, node_extras, passed_share, plan_lines,  # noqa: E402
                     read_passes, read_statuses)
from planner import BUDGET  # noqa: E402
from plan_figures import plan_figures  # noqa: E402
from recorded import recorded as recorded_queries  # noqa: E402
from schemas import catalog, derived_schemas, sf1_match  # noqa: E402
from text import parse  # noqa: E402
from widths import GROUP_ROWS, Widths  # noqa: E402

ARTIFACTS = trees.REPO / "llm-wiki" / "artifacts" / "fused-exec"
GOLDENS = trees.REPO / "testdata" / "goldens"
PLANS = trees.REPO / "llm-wiki" / "artifacts" / "fused-plan"
REPORT = trees.REPO / "llm-wiki" / "reports" / "fused-exec.md"
TEMPLATE = pathlib.Path(__file__).parent / "report.md.in"
TITLES = {"tpch": "TPC-H", "tpcds": "TPC-DS", "clickbench": "ClickBench"}
GIB = 1 << 30
#: The least modelled peak of a pass that gives a ratio.
RATIO_FLOOR = GIB

#: Per benchmark, the cause of each answer that does not meet DuckDB's, by query.
CAUSES = {"tpch": {}, "tpcds": {"q18": TIES, "q73": TIES}, "clickbench": {}}


def _each(cause, nodes):
    """`cause` for each node of `nodes`, which has the node numbers by query."""
    return {(query, node): cause for query, numbers in nodes.items() for node in numbers}


#: Per benchmark, the cause of each node that differs from the recording or the plan, by
#: `(query, node)`.
NODE_CAUSES = {
    "tpch": _each(PRICED_PER_BATCH, {"q13": (7, 8)}),
    "tpcds": {
        **_each(PRICED_PER_BATCH, {
            "q2": (14, 15, 18, 19, 32, 33, 36, 37),
            "q5": (6, 7, 11, 12, 13, 20, 21, 29, 30, 31, 34, 38, 39, 47, 48, 49, 52),
            "q6": (8, 9), "q14": (7, 8, 16, 96, 176), "q23": (2,), "q33": (6, 7), "q41": (5, 6),
            "q54": (27, 31, 32), "q56": (6, 7), "q60": (6, 7), "q66": (6, 7, 8),
            "q71": (6, 7, 8, 12, 16, 17), "q75": (10, 11, 12, 13, 62, 63, 94, 95),
            "q76": (5, 6, 7, 8), "q77": (7, 8), "q78": (3, 4, 5, 6), "q80": (6, 7),
            "q97": (4, 5, 6)}),
        **_each(LANES, {
            "q5": (5,), "q14": (5, 6, 14, 15, 94, 95, 174, 175), "q33": (5,), "q56": (5,),
            "q60": (5,), "q66": (5,), "q75": (8, 9, 60, 61), "q77": (5, 6), "q80": (5,)}),
    },
    "clickbench": {
        **_each(SORT_PER_BATCH, {"q24": (2,)}),
        **_each(PRICED_PER_BATCH, {"q24": (3, 4)}),
    },
}


class Unfit(Exception):
    """The run does not fit a sentence of the template."""


def committed(dataset):
    """`(sizes path, status path)` of a benchmark's run."""
    return (ARTIFACTS / f"{dataset}.sizes.txt",
            GOLDENS / f"{dataset}.sf{trees.SF[dataset]}" / "fused-exec-status.tsv")


def comparison_of(dataset):
    """The text of `<ds>.txt`, from the plan and the committed sizes and statuses."""
    sizes, status = committed(dataset)
    recorded = {name: r.flow_query for name, r in recorded_queries(dataset).items()}
    plan = parse((PLANS / f"{dataset}.txt").read_text())
    return comparison_text(dataset, trees.SF[dataset], recorded, trees.sized_queries(sizes),
                           read_statuses(status.read_text()), node_extras(sizes.read_text()),
                           plan_lines(plan))


def write_comparison(dataset):
    path = ARTIFACTS / f"{dataset}.txt"
    path.write_text(comparison_of(dataset))
    return path


class BenchmarkRun:
    """The committed figures of one benchmark's run. `recorded` has a `Recorded` tree per query.
    `group_rows` and `tables` size the tables, as for the planner. `repeated_bound` is the
    fused-plan script's bound on the bytes of repeated groups (`Benchmark.repeated_states`).
    `types` and `copies` give the schemas of the nodes. The report takes the types of the sf1
    scans, which the executor's types meet (`test_committed_plans.py`)."""

    def __init__(self, dataset, plan_text, sizes_path, status_text, recorded, group_rows=GROUP_ROWS,
                 tables=None, causes=None, node_causes=None, repeated_bound=0, types=None,
                 copies=None):
        self.title = TITLES[dataset]
        self.plan, self.statuses = parse(plan_text), read_statuses(status_text)
        self.trees, self.types, self.copies, self.ops = recorded, types, copies or {}, {}
        self.recorded = {name: tree.flow_query for name, tree in recorded.items()}
        self.measured = trees.sized_queries(sizes_path)
        self.passes, self.run = read_passes(sizes_path.read_text())
        planned = {name for c in self.plan.clusters for name in c.queries}
        if set(self.measured) != planned or set(self.statuses) != planned:
            raise Unfit(f"{self.title}: the run lacks a query of the plan, or has one more")
        self.extras, lines = node_extras(sizes_path.read_text()), plan_lines(self.plan)
        self.checks = {name: node_checks(self.recorded[name], query, self.extras[name],
                                         lines.get(name, []))
                       for name, query in self.measured.items()}
        self.causes, self.node_causes = causes or {}, node_causes or {}
        self.repeated_bound = repeated_bound
        self.modelled = [one.peak["total"] for c in self.plan.clusters for one in c.passes]
        self.base = int(self.run["base_rss"])
        self.figures = {}
        for side, queries in (("recorded", self.recorded), ("measured", self.measured)):
            widths = Widths([s for q in queries.values() for s in q.scans], group_rows, tables)
            self.figures[side] = plan_figures(plan_text, queries, widths)

    @classmethod
    def committed(cls, dataset):
        sizes, status = committed(dataset)
        recorded = recorded_queries(dataset)
        copies = {name: sf1_match(dataset, name, tree.root) for name, tree in recorded.items()}
        return cls(dataset, (PLANS / f"{dataset}.txt").read_text(), sizes, status.read_text(),
                   recorded, GROUP_ROWS, trees.measured(dataset), CAUSES[dataset],
                   NODE_CAUSES[dataset], Benchmark.of(dataset).repeated_states, catalog(dataset),
                   copies)

    def place(self, name, node):
        """The `NodePlace` of a node, for its cause."""
        tree = self.trees[name]
        if name not in self.ops:
            self.ops[name] = derived_schemas(tree.root, self.types, copy=self.copies.get(name))
        return NodePlace(node, self.checks[name], tree, self.ops[name][node].schema)

    def differing(self):
        """`(query, node)` of each node that differs from the recording or from the plan."""
        return [(name, c.index) for name, checks in self.checks.items() for c in checks
                if c.differs]

    def ratios(self):
        """Per pass, its peak less the base over its modelled peak. A pass under `RATIO_FLOOR`
        modelled has none: the fixed memory of the process would decide its ratio."""
        return [(p.peak_rss - self.base) / model if model >= RATIO_FLOOR else None
                for p, model in zip(self.passes, self.modelled)]

    def largest_ratio(self):
        return max((r for r in self.ratios() if r is not None), default=None)

    def repeated(self):
        """The bytes that the partial states of the pass with the modelled peak keep above their
        merged bytes. The fused-plan script bounds this figure."""
        peak = max((one for c in self.plan.clusters for one in c.passes),
                   key=lambda one: one.peak["total"])
        states = set()
        for scan in (s for s in peak.scans if not s.held):
            sink = Flow(self.recorded[scan.query]).scans[scan.scan].sink
            if sink.kind == "state":
                states.add((scan.query, sink.node.index))
        extra = 0
        for name, node in states:
            kept = self.extras[name][node].state_bytes
            if kept is not None:
                extra += max(0, kept - self.measured[name].nodes[node].bytes)
        return extra

    def mask_shares(self):
        """The part of its rows read that each mask filter passes."""
        return sorted(passed_share(c.mask[0], c.mask[2]) for checks in self.checks.values()
                      for c in checks if c.kind == "GpuFilter" and c.mask and c.mask[3] is not None)


def _table(heads, rows, text_columns=1):
    """A markdown table. Every column after the first `text_columns` is numeric."""
    lines = [heads, ["---"] * text_columns + ["---:"] * (len(heads) - text_columns), *rows]
    return "\n".join(f"| {' | '.join(map(str, line))} |" for line in lines)


def _check(b):
    if any(status == "unverified" for status, _ in b.statuses.values()):
        raise Unfit(f"{b.title}: the Rust check sets each status before the report")
    for name, (status, note) in b.statuses.items():
        cause = b.causes.get(name)
        if status != "ok" and cause is None:
            raise Unfit(f"{b.title}: the report needs the cause of {b.title} {name}")
        if cause is not None and not cause.explains(AnswerPlace(status, note)):
            raise Unfit(f"{b.title}: the answer of {name} is `{status}`, and {cause.name} does not "
                        f"explain it")
    differing = b.differing()
    for name, node in differing:
        cause = b.node_causes.get((name, node))
        if cause is None:
            raise Unfit(f"{b.title}: node {node} of {name} differs from the recording or the plan, "
                        f"and the report needs its cause")
        if not cause.explains(b.place(name, node)):
            raise Unfit(f"{b.title}: node {node} of {name} differs from the recording or the plan, "
                        f"and {cause.name} does not explain it")
    for (name, node), cause in b.node_causes.items():
        if (name, node) not in differing:
            raise Unfit(f"{b.title}: node {node} of {name} meets the recording and the plan, and "
                        f"has the cause {cause.name}")
    if len(b.passes) != sum(len(c.passes) for c in b.plan.clusters):
        raise Unfit(f"{b.title}: the run has other passes than the plan")


def _answers(runs):
    def counted(b, status):
        return sum(s == status for s, _ in b.statuses.values())
    return _table(["benchmark", "queries", "meet DuckDB", "wrong"],
                  [[b.title, len(b.statuses), counted(b, "ok"), counted(b, "wrong")] for b in runs])


def _causes(runs, of, none):
    """A list item per benchmark and cause that `of(run)` gives, by query or by `(query, node)`.
    The item names each query or node of that cause."""
    def order(key):
        return (trees.number(key[0]), key[1]) if isinstance(key, tuple) else (trees.number(key), -1)
    items = []
    for b in runs:
        keys = {}
        for key, cause in sorted(of(b).items(), key=lambda item: order(item[0])):
            keys.setdefault(cause, []).append(key)
        items += [f"- {b.title} {_label(of_cause)}: {cause.text}" for cause, of_cause in keys.items()]
    return "\n".join(items) if items else none


def _label(keys):
    """`q3`, `q3 and q5`, or `q1, nodes 0 and 1; q3, node 0`."""
    if not isinstance(keys[0], tuple):
        return _listed(keys)
    nodes = {}
    for query, node in keys:
        nodes.setdefault(query, []).append(str(node))
    return "; ".join(f"{query}, node{'s' if len(of) > 1 else ''} {_listed(of)}"
                     for query, of in nodes.items())


def _listed(words):
    return words[0] if len(words) == 1 else f"{', '.join(words[:-1])} and {words[-1]}"


def _nodes(runs):
    rows = []
    for b in runs:
        checks = [c for every in b.checks.values() for c in every]
        rows.append([b.title, len(checks), sum(c.rows != c.recorded_rows for c in checks),
                     sum(c.bytes != c.recorded_bytes for c in checks),
                     sum(c.mask is not None for c in checks),
                     sum(c.differs and c.rows == c.recorded_rows and c.bytes == c.recorded_bytes
                         for c in checks)])
    return _table(["benchmark", "nodes", "rows differ", "bytes differ", "under a mask",
                   "differ from the plan"], rows)


def _above_union(runs):
    """How far the measured shares above a union are from the plan's, per benchmark."""
    out = []
    for b in runs:
        gaps = [abs(share - float(planned)) for checks in b.checks.values() for c in checks
                for _, planned, share, compared in c.shares if not compared]
        wide = [gap for gap in gaps if gap > SHARE_ROUNDING]
        most = f", by {max(wide):.4f} at most" if wide else ""
        out.append(f"On {b.title}, {len(wide)} of {len(gaps)} such shares differ from the "
                   f"plan{most}.")
    return textwrap.fill(
        "Above a union, the plan carries the share of each branch up unchanged. A join above the "
        "union can keep another part of each branch's rows, so these shares mark no difference. "
        + " ".join(out) + " The fused-plan script divides the bytes of a node between its lines "
        "by these shares (`Stream.made`), for the modelled peak. A gap here is a matter of that "
        "model, not of the executor.", 100)


def _masks(runs):
    """The parts of their rows that the mask filters pass, per benchmark."""
    out = []
    for b in runs:
        shares = b.mask_shares()
        if not shares:
            out.append(f"On {b.title}, no filter writes a mask.")
        elif len(shares) == 1:
            out.append(f"On {b.title}, 1 mask filter passes {shares[0]:.4f} of the rows that it "
                       f"reads.")
        else:
            out.append(f"On {b.title}, {len(shares)} mask filters pass from {shares[0]:.4f} to "
                       f"{shares[-1]:.4f} of the rows that they read, "
                       f"{statistics.median(shares):.4f} at the median.")
    return textwrap.fill(" ".join(out), 100)


def _repeated(runs):
    return _table(["benchmark", "pass", "measured GiB", "bound GiB"],
                  [[b.title, _peak_pass(b), f"{b.repeated() / GIB:.1f}",
                    f"{b.repeated_bound / GIB:.1f}"] for b in runs])


def _peak_pass(b):
    return 1 + max(range(len(b.modelled)), key=lambda at: b.modelled[at])


def _plans(runs):
    rows = []
    for b in runs:
        r, m = b.figures["recorded"], b.figures["measured"]
        rows.append([b.title, *(f"{n / 1e9:.1f}" for n in (r.loaded, m.loaded, r.processing,
                                                            m.processing)),
                     f"{r.peak / GIB:.1f}", f"{m.peak / GIB:.1f}"])
    return _table(["benchmark", "loaded GB", "measured", "processing GB", "measured", "peak GiB",
                   "measured"], rows)


def _passes(runs):
    rows = []
    for b in runs:
        rows += [[b.title, p.number, p.table, p.chunks, f"{p.seconds:.0f}", f"{p.peak_rss / GIB:.1f}",
                  f"{model / GIB:.1f}", "-" if ratio is None else f"{ratio:.2f}"]
                 for p, model, ratio in zip(b.passes, b.modelled, b.ratios())]
    return _table(["benchmark", "pass", "table", "chunks", "seconds", "peak GiB", "modelled GiB",
                   "ratio"], rows, text_columns=3)


def _runs(runs):
    return _table(["benchmark", "cores", "RAM GiB", "threads", "polars", "pyarrow", "minutes",
                   "peak GiB", "base GiB", "largest ratio"],
                  [[b.title, b.run["cores"], f"{int(b.run['ram']) / GIB:.0f}", b.run["threads"],
                    b.run["polars"], b.run["pyarrow"], _minutes(b),
                    f"{max(p.peak_rss for p in b.passes) / GIB:.1f}", f"{b.base / GIB:.1f}",
                    "-" if b.largest_ratio() is None else f"{b.largest_ratio():.2f}"]
                   for b in runs])


def _minutes(b):
    minutes = f"{float(b.run['seconds']) / 60:.0f}"
    return f"{minutes}, resumed" if b.run.get("resumed") == "1" else minutes


def _host(runs):
    """The host for a cluster at the device budget, by the largest ratio of all runs."""
    ratios = [b.largest_ratio() for b in runs if b.largest_ratio() is not None]
    if not ratios:
        return (f"No pass has a modelled peak of {RATIO_FLOOR / GIB:.0f} GiB or more, so these runs "
                f"size no host.")
    ratio, base = max(ratios), max(b.base for b in runs) / GIB
    return (f"A host for a device cluster whose modelled peak is the budget needs about "
            f"{ratio * BUDGET / GIB + base:.1f} GiB (modelled): {ratio:.2f} times the budget of "
            f"{BUDGET / GIB:.1f} GiB, plus a base of {base:.1f} GiB.")


def _verdict(runs):
    wrong = sum(s != "ok" for b in runs for s, _ in b.statuses.values())
    differ = sum(len(b.differing()) for b in runs)
    answers = ("Every query of the plans meets DuckDB's answer." if not wrong else
               f"{wrong} queries do not meet DuckDB's answer, for the causes above.")
    nodes = ("Every node gives its recorded rows and bytes, and the plan's masks and shares."
             if not differ else
             f"{differ} nodes differ from the recording or the plan, for the causes above.")
    top = max(runs, key=lambda b: max(p.peak_rss for p in b.passes))
    peak = max(p.peak_rss for p in top.passes) / GIB
    return textwrap.fill(f"{answers} {nodes} The largest peak of a pass was {peak:.1f} GiB, on "
                         f"{top.title}. {_host(runs)}", 100)


def render_report(runs):
    for b in runs:
        _check(b)
    wrong = _causes(runs, lambda b: {n: b.causes[n] for n, (s, _) in b.statuses.items() if s != "ok"},
                    "Every query meets DuckDB's answer.")
    differ = _causes(runs, lambda b: {key: b.node_causes[key] for key in b.differing()},
                     "Every node gives its recorded rows and bytes, and the plan's masks and shares.")
    return TEMPLATE.read_text().format(answers=_answers(runs), wrong=wrong, nodes=_nodes(runs),
                                       node_causes=differ, above_union=_above_union(runs),
                                       masks=_masks(runs), plans=_plans(runs),
                                       passes=_passes(runs), runs=_runs(runs),
                                       host=textwrap.fill(_host(runs), 100),
                                       repeated=_repeated(runs), verdict=_verdict(runs))


def main():
    for dataset in trees.DATASETS:
        if committed(dataset)[0].exists():
            print(f"wrote {write_comparison(dataset)}")
    missing = [d for d in trees.DATASETS if not committed(d)[0].exists()]
    if missing:
        sys.exit(f"exec_report.py: the report needs the runs of {', '.join(missing)}")
    REPORT.write_text(render_report([BenchmarkRun.committed(d) for d in trees.DATASETS]))
    print(f"wrote {REPORT}")


if __name__ == "__main__":
    main()
