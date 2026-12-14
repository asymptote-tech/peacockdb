"""The batch simulator: load time of each fused batch under today's policy and the remedies.

    python3 simulator/run.py > out/simulator.txt

Load times are modelled with the per-file read model of `read_model.py`. Execution time does not
change under these policies, so the output gives load time only, in ms. The byte limit stands for
the memory that reads, cache and execution share; 62.1 GiB is today's cap budget (the pool's
69 GiB less 10 %).
"""

import pathlib
import sys
from collections import Counter

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import inputs  # noqa: E402
import read_model  # noqa: E402
from simulator import policies, today  # noqa: E402

GIB = 1 << 30
TODAY_BUDGET = inputs.POOL_BYTES - inputs.POOL_BYTES * 10 // 100
LIMITS = [("40", 40 * GIB), ("50", 50 * GIB), ("62.1", TODAY_BUDGET), ("69", inputs.POOL_BYTES)]


def modelled(model, reads):
    return sum(model.read_ms(table, size) for table, _, _, size in reads)


def check(dataset, model):
    print(f"### {inputs.TITLES[dataset]}: today's policy simulated against the measured batches")
    print("| batch | reads sim / measured | re-reads sim / measured | cap sim / measured "
          "| decoded GB sim / measured | load ms sim | load ms measured | error |")
    print("|---|--:|--:|--:|--:|--:|--:|--:|")
    for name, batch in inputs.fused(dataset).items():
        sim = today.simulate(dataset, batch.queries, TODAY_BUDGET)
        measured_reads = [n for n in batch.nodes if n.is_read]
        sim_ms, measured_ms = modelled(model, sim["reads"]), inputs.ms(batch.run["load_us"])
        print(f"| {name} | {len(sim['reads'])} / {len(measured_reads)} "
              f"| {sim['rereads']} / {batch.batch['rereads']} | {sim['cap']} / {batch.batch['cap']} "
              f"| {sum(r[3] for r in sim['reads']) / 1e9:.1f} / "
              f"{sum(n.bytes for n in measured_reads) / 1e9:.1f} "
              f"| {sim_ms:,.0f} | {measured_ms:,.0f} | {100 * (sim_ms / measured_ms - 1):+.1f}% |")
        if name == "all":
            simulated = Counter(r[0] for r in sim["reads"])
            measured = Counter(n.table for n in measured_reads)
            differ = [f"{t} {simulated[t]}/{measured[t]}" for t in sorted(measured)
                      if simulated[t] != measured[t]]
            print(f"\nall, reads per file that differ (sim/measured): {', '.join(differ)}\n")


def sweep(dataset, model):
    print(f"### {inputs.TITLES[dataset]}: load ms per policy")
    print("| batch | limit GiB | P | today sim | grouping (groups) | grouping + order + cache, "
          "Belady | same, LRU | one query per step + cache, Belady | lower bound "
          "| fixed share of lower bound |")
    print("|---|--:|---|--:|--:|--:|--:|--:|--:|--:|")
    for name, batch in inputs.fused(dataset).items():
        for label, limit in LIMITS:
            sim = today.simulate(dataset, batch.queries, limit)
            for peak in ("low", "high"):
                b = policies.Batch(dataset, batch.queries, model, peak)
                groups = b.grouping(limit)
                grouped = b.grouped(groups)
                order = [list(g) for g in b.affinity_order([tuple(g) for g in groups], b.union)]
                belady = b.cached(order, limit, "belady")
                lru = b.cached(order, limit, "lru")
                single = b.cached([[q] for q in b.affinity_order(b.queries, b.mask.get)], limit,
                                  "belady")
                low = b.lower_bound()
                print(f"| {name} | {label} | {peak} | {modelled(model, sim['reads']):,.0f} "
                      f"| {grouped['ms']:,.0f} ({len(groups)}) | {belady['ms']:,.0f} "
                      f"| {lru['ms']:,.0f} | {single['ms']:,.0f} | {low['ms']:,.0f} "
                      f"| {100 * low['fixed'] / low['ms']:.0f}% |")
    print()


def detail(dataset, model):
    """The `all` batch at today's budget: bytes, reads, groups, and the one-`a` model."""
    queries = inputs.counted(dataset)
    print(f"### {inputs.TITLES[dataset]}: all, at 62.1 GiB")
    for peak in ("low", "high"):
        b = policies.Batch(dataset, queries, model, peak)
        low = b.lower_bound()
        groups = b.grouping(TODAY_BUDGET)
        order = [list(g) for g in b.affinity_order([tuple(g) for g in groups], b.union)]
        best = b.cached(order, TODAY_BUDGET, "belady")
        print(f"P {peak}: distinct GiB = {low['bytes'] / GIB:.1f}; largest P GiB = "
              f"{max(b.peak.values()) / GIB:.1f}; groups = {len(groups)}; "
              f"reads = {best['reads']}; decoded GB = {best['bytes'] / 1e9:.1f}; "
              f"load ms = {best['ms']:,.0f}")
        for i, g in enumerate(order):
            mask = b.union(g)
            print(f"  step {i + 1}: {len(g)} queries, union GiB = {b.bytes(mask) / GIB:.1f}, "
                  f"largest P GiB = {max(b.peak[q] for q in g) / GIB:.1f}")
    single = read_model.Model(dataset, per_file=False)
    b = policies.Batch(dataset, queries, single, "low")
    sim = today.simulate(dataset, queries, TODAY_BUDGET)
    print(f"one-a model: today sim ms = {modelled(single, sim['reads']):,.0f}; "
          f"lower bound ms = {b.lower_bound()['ms']:,.0f}")
    print()


def main():
    for dataset in inputs.DATASETS:
        model = read_model.Model(dataset)
        check(dataset, model)
        sweep(dataset, model)
        detail(dataset, model)


if __name__ == "__main__":
    main()
