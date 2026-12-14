"""Execution time by operator, its HBM traffic, and the outlier queries.

    python3 execution.py > out/execution.txt

Execution time by operator: the summed `total_us` of the non-read nodes of the unfused timed
trees, per operator. HBM traffic: `hbm.tsv`, the device-memory bytes of each profiled call; the
achieved bandwidth is the execution traffic over the timed execution time. 3.35 TB/s is the
H100 SXM's HBM3 peak, NVIDIA's number.
"""

from collections import defaultdict

import inputs

PEAK = 3.35e12
FAMILIES = {"GpuHashJoin": "hash join", "GpuNestedLoopJoin": "other join",
            "GpuCrossJoin": "other join", "GpuAggregate": "aggregate",
            "GpuAggregateBatches": "aggregate", "GpuFilter": "filter"}
OUTLIERS = 8


def main():
    for dataset in inputs.DATASETS:
        queries = inputs.counted(dataset)
        timed = inputs.unfused(dataset)
        by_family = defaultdict(int)
        for q in queries:
            for n in timed[q].nodes:
                if not n.is_read:
                    by_family[FAMILIES.get(n.op, "other")] += n.total_us
        execution = {q: int(timed[q].run["execute_us"]) for q in queries}
        total = sum(execution.values())
        traffic = defaultdict(float)
        for row in inputs.profile(dataset, "hbm"):
            if row["query"] in execution and row["recipe_kind"] != "CudfScan":
                traffic[row["query"]] += float(row["hbm_bytes"])
        profiled = [q for q in queries if traffic[q]]
        seconds = sum(execution[q] for q in profiled) / 1e6
        moved = sum(traffic[q] for q in profiled)
        print(f"## {inputs.TITLES[dataset]}")
        print(f"execution ms = {total / 1e3:,.0f}")
        print("| operator | share of execution time |")
        print("|---|--:|")
        for family, us in sorted(by_family.items(), key=lambda kv: -kv[1]):
            print(f"| {family} | {100 * us / total:.0f}% |")
        print(f"profiled queries = {len(profiled)} of {len(queries)}")
        print(f"execution HBM traffic GB = {moved / 1e9:,.0f}")
        print(f"achieved GB/s = {moved / seconds / 1e9:,.0f} "
              f"({100 * moved / seconds / PEAK:.0f}% of the peak)")
        print(f"execution at the peak ms = {moved / PEAK * 1e3:,.0f}")
        print()
        print("| query | execution ms | share of execution | GB/s |")
        print("|---|--:|--:|--:|")
        for q in sorted(queries, key=lambda q: -execution[q])[:OUTLIERS]:
            rate = traffic[q] / (execution[q] / 1e6) / 1e9 if execution[q] else 0
            print(f"| {q} | {execution[q] / 1e3:,.0f} | {100 * execution[q] / total:.0f}% "
                  f"| {rate:,.0f} |")
        print()


if __name__ == "__main__":
    main()
