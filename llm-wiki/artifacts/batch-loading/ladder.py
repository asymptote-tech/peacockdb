"""What each remedy gives: a ladder of the fused `all` batch's time, without and with chain Q.

    python3 ladder.py > out/ladder.txt

Each rung adds one remedy to the rung above it. L is load time and E execution time, in ms.
- unfused, shared reads: measured.
- grouping and order, the cache: L is today's measured load time times the simulator's ratio of
  the policy to today simulated, at 62.1 GiB, for the peak P low and P high.
- prefetch: reads overlap execution perfectly, so the time is max(L, E). This is a best case.
- residency: L = 0, the full-cache time.
- execution 1.5x and 2x faster: assumptions, not measurements.
- the device's limit: L = 0, and the unfused execution's HBM traffic moves at the HBM bandwidth.
With chain Q, E is multiplied by `chainq.py`'s execution factor, and L takes two forms. One
multiplies all of L by the load factor. The other cuts only the part of L that `a_file` does not
hold, because chain Q cuts bytes, not reads. Each rung's `a_file` share is of its modelled load.
A line below the table keeps the whole L of the grouping and cache rungs: no filter cuts a
group's reads.
"""

import chainq
import execution
import inputs
import read_model
from simulator import policies, today
from simulator.run import TODAY_BUDGET, modelled


def factors(dataset):
    rows = chainq.project(dataset)
    return (sum(r[1] * r[3] for r in rows) / sum(r[1] for r in rows),
            sum(r[2] * r[4] for r in rows) / sum(r[2] for r in rows))


def simulated(dataset, queries, measured):
    """`{policy: ([L for P low, P high], [a_file share for P low, P high])}`, with L scaled to
    today's measured load time."""
    model = read_model.Model(dataset)
    base = modelled(model, today.simulate(dataset, queries, TODAY_BUDGET)["reads"])
    out = {"grouping and order": ([], []), "cache": ([], [])}
    for peak in ("low", "high"):
        b = policies.Batch(dataset, queries, model, peak)
        groups = b.grouping(TODAY_BUDGET)
        order = [list(g) for g in b.affinity_order([tuple(g) for g in groups], b.union)]
        for name, result in (("grouping and order", b.grouped(order)),
                             ("cache", b.cached(order, TODAY_BUDGET, "belady"))):
            out[name][0].append(measured * result["ms"] / base)
            out[name][1].append(result["fixed"] / result["ms"])
    return out


def fixed_share(dataset, reads):
    """The `a_file` share of the modelled load time of measured reads."""
    model = read_model.Model(dataset)
    return (sum(model.fixed(n.table) for n in reads)
            / sum(model.read_ms(n.table, n.bytes) for n in reads))


def with_chain_q(loads, shares, load_factor):
    """Each L with all of it cut by the load factor, then each L with its `a_file` share uncut."""
    return ([x * load_factor for x in loads]
            + [x * (f + (1 - f) * load_factor) for x, f in zip(loads, shares)])


def peak_ms(dataset):
    queries = inputs.counted(dataset)
    moved = sum(float(r["hbm_bytes"]) for r in inputs.profile(dataset, "hbm")
                if r["query"] in queries and r["recipe_kind"] != "CudfScan")
    return moved / execution.PEAK * 1e3


def rungs(dataset):
    """`(name, [L], [a_file share of each L], E, overlap)` per rung, without chain Q."""
    queries = inputs.counted(dataset)
    batch = inputs.fused(dataset)["all"]
    unfused = inputs.unfused(dataset)
    load, exe = inputs.ms(batch.run["load_us"]), inputs.ms(batch.run["execute_us"])
    sim = simulated(dataset, queries, load)
    unfused_load = sum(inputs.ms(unfused[q].run["load_us"]) for q in queries)
    unfused_exec = sum(inputs.ms(unfused[q].run["execute_us"]) for q in queries)
    unfused_share = fixed_share(dataset, [n for q in queries for n in unfused[q].nodes
                                          if n.is_read])
    today_share = fixed_share(dataset, [n for n in batch.nodes if n.is_read])
    none = ([0.0, 0.0], [0.0, 0.0])
    return [("unfused (measured)", [unfused_load], [unfused_share], unfused_exec, False),
            ("shared reads, today (measured)", [load], [today_share], exe, False),
            ("+ grouping and order (simulated)", *sim["grouping and order"], exe, False),
            ("+ the cache (simulated)", *sim["cache"], exe, False),
            ("+ prefetch (best case)", *sim["cache"], exe, True),
            ("+ residency: full-cache time", *none, exe, False),
            ("+ execution 1.5x faster (assumed)", *none, exe / 1.5, False),
            ("+ execution 2x faster (assumed)", *none, exe / 2, False),
            ("the device's limit (modelled)", *none, peak_ms(dataset), False)]


def main():
    for dataset in inputs.DATASETS:
        preamble, duck = inputs.duckdb(dataset)
        bar = sum(duck[q]["ms_2nd_min"] for q in inputs.counted(dataset))
        load_factor, exec_factor = factors(dataset)
        print(f"## {inputs.TITLES[dataset]}")
        print(f"bar ms = {bar:,.0f}; 10x needs a total of ms = {bar / 10:,.0f}")
        print(f"chain Q factors: load x{load_factor:.2f}, execution x{exec_factor:.2f}")
        print("| rung | chain Q | load ms | execution ms | total ms | bar / total |")
        print("|---|---|--:|--:|--:|--:|")
        ladder = rungs(dataset)
        for label, (lf, ef) in (("without", (1.0, 1.0)), ("with", (load_factor, exec_factor))):
            for name, loads, shares, exe, overlap in ladder:
                loads, exe = with_chain_q(loads, shares, lf), exe * ef
                totals = [max(x, exe) if overlap else x + exe for x in loads]
                print(f"| {name} | {label} | {span(loads)} | {exe:,.0f} | {span(totals)} "
                      f"| {span([bar / t for t in totals], '.2f', 'x')} |")
        shares = "; ".join(f"{name.split(' (')[0]} = {span(f, '.2f')}"
                           for name, loads, f, _, _ in ladder[:4])
        print(f"a_file share of the modelled load time: {shares}")
        # A filter in flight is refused on a shared source (optimizer-port-design.md, 3.3).
        uncut = "; ".join(
            f"{name.split(' (')[0]} = "
            f"{span([bar / (x + exe * exec_factor) for x in loads], '.2f', 'x')}"
            for name, loads, _, exe, _ in ladder[2:4])
        print(f"with chain Q and no filter cut on a group's reads: {uncut}")
        execution = ladder[1][3]
        for label, ef in (("without", 1.0), ("with", exec_factor)):
            print(f"with no load time, 10x needs execution faster by, {label} chain Q = "
                  f"{execution * ef / (bar / 10):.2f}x")
        # DuckDB's batch modes at sf1 took about half of mode a's time (duckdb_modes.py).
        full_cache = execution * exec_factor
        print(f"with half the bar: full-cache rung with chain Q, bar / total = "
              f"{bar / 2 / full_cache:.2f}x")
        print(f"with half the bar and no load time, 10x needs execution faster by, with chain Q = "
              f"{full_cache / (bar / 20):.2f}x")
        print()


def span(values, form=",.0f", unit=""):
    low, high = min(values), max(values)
    if format(low, form) == format(high, form):
        return f"{low:{form}}{unit}"
    return f"[{low:{form}}-{high:{form}}]{unit}"


if __name__ == "__main__":
    main()
