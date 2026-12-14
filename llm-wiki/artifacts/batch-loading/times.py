"""The bar, the fused batch's load time and execution time, and what 10x needs from each.

    python3 times.py > out/times.txt

Per benchmark: the bar (DuckDB's warm wall times summed over the batch set), the fused `all`
batch and the unfused queries at tp1_single, and the per-query comparison. Times in ms.
"""

import statistics

import inputs

TARGET = 10


def per_query(dataset):
    """`(query, load, execution, bar)` per query of the batch set, in ms."""
    timed = inputs.unfused(dataset)
    _, duck = inputs.duckdb(dataset)
    return [(q, inputs.ms(timed[q].run["load_us"]), inputs.ms(timed[q].run["execute_us"]),
             duck[q]["ms_2nd_min"]) for q in inputs.counted(dataset)]


def summary(dataset):
    preamble, duck = inputs.duckdb(dataset)
    queries = inputs.counted(dataset)
    floor = float(preamble["floor_ms"])
    bar = sum(duck[q]["ms_2nd_min"] for q in queries)
    run = inputs.fused(dataset)["all"].run
    load, execution = inputs.ms(run["load_us"]), inputs.ms(run["execute_us"])
    rows = per_query(dataset)
    budget = bar / TARGET
    print(f"## {inputs.TITLES[dataset]}")
    print(f"queries = {len(queries)}")
    print(f"bar ms = {bar:,.0f}")
    print(f"floor ms per query = {floor:.0f}")
    print(f"bar without floors ms = {bar - floor * len(queries):,.0f}")
    print(f"fused all load ms = {load:,.0f}")
    print(f"fused all execution ms = {execution:,.0f}")
    print(f"fused all total ms = {load + execution:,.0f}")
    print(f"bar / fused = {bar / (load + execution):.2f}x")
    print(f"bar without floors / fused = {(bar - floor * len(queries)) / (load + execution):.2f}x")
    print(f"10x budget ms = {budget:,.0f}")
    print(f"execution / 10x budget = {execution / budget:.2f}x")
    print(f"bar / execution alone = {bar / execution:.2f}x")
    print(f"total / 10x budget = {(load + execution) / budget:.2f}x")
    unfused_load = sum(r[1] for r in rows)
    unfused_execution = sum(r[2] for r in rows)
    print(f"unfused load ms = {unfused_load:,.0f}")
    print(f"unfused execution ms = {unfused_execution:,.0f}")
    ratios = [bar_q / (load_q + exec_q) for _, load_q, exec_q, bar_q in rows]
    print(f"queries faster than DuckDB unfused = {sum(r > 1 for r in ratios)} of {len(rows)}")
    print(f"geometric mean bar / unfused per query = {statistics.geometric_mean(ratios):.2f}x")
    print(f"queries at or below 0.5x = {sum(r <= 0.5 for r in ratios)}")
    shares = [load_q / (load_q + exec_q) for _, load_q, exec_q, _ in rows]
    print(f"median load share of a query = {100 * statistics.median(shares):.0f}%")
    print()
    print("| query | load ms | execution ms | bar ms | bar / unfused |")
    print("|---|--:|--:|--:|--:|")
    for (q, load_q, exec_q, bar_q), ratio in zip(rows, ratios):
        print(f"| {q} | {load_q:,.1f} | {exec_q:,.1f} | {bar_q:,.1f} | {ratio:.2f}x |")
    print()


def main():
    for dataset in inputs.DATASETS:
        summary(dataset)


if __name__ == "__main__":
    main()
