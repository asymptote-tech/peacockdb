#!/usr/bin/env python3
"""Plan one fused batch for TPC-H and one for TPC-DS, and write every output: the text plans, the
HTML page and the report. Run it as `scripts/build-test.sh -- python3 scripts/fused_plan/run.py`.
"""

import trees
from figures import Benchmark
from page import render_page
from report import Unfit, render_report
from text import render

PLANS = trees.REPO / "llm-wiki" / "artifacts" / "fused-plan"
REPORT = trees.REPO / "llm-wiki" / "reports" / "fused-plan.md"


def plans(benchmarks, folder):
    """The text plan of each benchmark and the one HTML page, by path."""
    out = {folder / f"{dataset}.txt": render(dataset, b.queries, b.plan, b.reads.chunk_bytes)
           for dataset, b in benchmarks.items()}
    return out | {folder / "fused-plan.html": render_page(list(benchmarks.values()))}


def write(benchmarks, folder, report):
    """The plans come first: they are right also when the prose of the report does not fit them."""
    folder.mkdir(parents=True, exist_ok=True)
    for path, text in plans(benchmarks, folder).items():
        path.write_text(text)
        print(f"wrote {path}")
    try:
        text = render_report(**benchmarks)
    except Unfit as why:
        raise SystemExit(f"the plans and the page are written, and {report.name} is not: {why}")
    report.write_text(text)
    print(f"wrote {report}")


if __name__ == "__main__":
    write({dataset: Benchmark.of(dataset) for dataset in trees.DATASETS}, PLANS, REPORT)
