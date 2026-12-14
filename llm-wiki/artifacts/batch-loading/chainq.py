"""Chain Q's projection: the prototype's byte ratios per query, applied to the sf40 times.

    python3 chainq.py > out/chainq.txt

The prototype's cost goldens, `scripts/exec_model/testdata/goldens/<bench>/tp1-single.costs.txt`,
give per query the bytes of the written plan (`planned`) and of FULL (`optimized`: the final
plan, the filters' probe plans and the runs a replan stopped). `scripts/exec_model/run.py`
writes them at sf1. Per query, `r_load` is FULL's `storage_read_bytes` over the written plan's,
and `r_exec` the same ratio over every operator category. The projection multiplies each
query's unfused sf40 load time by `r_load` and its execution time by `r_exec`.
"""

import sys

import inputs

GOLDENS = inputs.REPO / "scripts" / "exec_model" / "testdata" / "goldens"
sys.path.insert(0, str(inputs.REPO))

from scripts.exec_model.cost_report import read_section  # noqa: E402
from scripts.exec_model.plans.cost_model import load as load_cost_model  # noqa: E402

READ = "storage_read_bytes"
NOT_EXECUTION = {READ, "vram_to_ram_bytes"}
SHOWN = 10


def ratios(dataset):
    """`{query: (r_load, r_exec)}` from the committed sf1 cost goldens."""
    model = load_cost_model()
    path = GOLDENS / dataset / "tp1-single.costs.txt"
    out = {}
    for name, body in inputs.batching_report.sections(path.read_text()):
        cost = read_section(body, model, str(path))
        if isinstance(cost, str):
            continue
        parts = []
        for run in (cost.planned, cost.optimized):
            named = dict(zip((c.name for c in model.categories), run.bytes))
            parts.append((named[READ], sum(v for k, v in named.items() if k not in NOT_EXECUTION)))
        (load0, exec0), (load1, exec1) = parts
        out[name] = (load1 / load0 if load0 else 1.0, exec1 / exec0 if exec0 else 1.0)
    return out


def project(dataset):
    """`[(query, load, execution, r_load, r_exec)]` over the batch set, times in ms."""
    timed, factor = inputs.unfused(dataset), ratios(dataset)
    rows = []
    for q in inputs.counted(dataset):
        r_load, r_exec = factor.get(q, (1.0, 1.0))
        rows.append((q, inputs.ms(timed[q].run["load_us"]), inputs.ms(timed[q].run["execute_us"]),
                     r_load, r_exec))
    return rows


def main():
    for dataset in inputs.DATASETS:
        rows = project(dataset)
        missing = [q for q in inputs.counted(dataset) if q not in ratios(dataset)]
        load = sum(r[1] for r in rows)
        execution = sum(r[2] for r in rows)
        load_q = sum(r[1] * r[3] for r in rows)
        execution_q = sum(r[2] * r[4] for r in rows)
        print(f"## {inputs.TITLES[dataset]}")
        print(f"queries = {len(rows)}; without a golden = {missing or 'none'}")
        print(f"load ms = {load:,.0f} -> {load_q:,.0f} (x{load_q / load:.2f})")
        print(f"execution ms = {execution:,.0f} -> {execution_q:,.0f} (x{execution_q / execution:.2f})")
        print(f"total = x{(load_q + execution_q) / (load + execution):.2f}")
        print(f"load factor = {load_q / load:.4f}")
        print(f"execution factor = {execution_q / execution:.4f}")
        print()
        saved = sorted(rows, key=lambda r: -(r[1] * (1 - r[3]) + r[2] * (1 - r[4])))
        print("| query | r_load | r_exec | ms saved |")
        print("|---|--:|--:|--:|")
        for q, lq, eq, rl, re_ in saved[:SHOWN]:
            print(f"| {q} | {rl:.2f} | {re_:.2f} | {lq * (1 - rl) + eq * (1 - re_):,.0f} |")
        worse = [f"{q} {rl:.2f}/{re_:.2f}" for q, _, _, rl, re_ in rows if rl > 1.001 or re_ > 1.001]
        print(f"\nworse on one side (r_load/r_exec): {', '.join(worse) or 'none'}\n")


if __name__ == "__main__":
    main()
