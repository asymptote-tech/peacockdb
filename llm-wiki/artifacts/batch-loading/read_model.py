"""The model of one read: `t = a + b x bytes`, fitted on the measured reads at sf40.

    python3 read_model.py > out/read_model.txt

`t` is the read node's `total_us` in ms, `bytes` its decoded bytes in GB. `a` is a fixed cost
per read, and `b` a cost per decoded GB. Two fits: one `a` for every file, and one `a` per file
(`a_file`). Both are non-negative least squares over the unfused reads of the batch set and the
distinct reads of the four fused batches. The simulator uses the per-file fit.
"""

import statistics
from collections import defaultdict

import numpy as np

import chunks
import inputs


class Model:
    def __init__(self, dataset, per_file=True):
        reads = chunks.unfused_reads(dataset) + chunks.fused_reads(dataset)
        self.tables = sorted({r.table for r in reads}) if per_file else ["*"]
        index = {t: i for i, t in enumerate(self.tables)}
        a = np.zeros((len(reads), len(self.tables) + 1))
        for row, read in enumerate(reads):
            a[row, index[read.table if per_file else "*"]] = 1.0
            a[row, -1] = read.bytes / 1e9
        y = np.array([r.us / 1e3 for r in reads])
        x = chunks.nnls(a, y)
        self.per_file = per_file
        self.fixed_ms = dict(zip(self.tables, x[:-1]))
        self.ms_per_gb = x[-1]
        self.reads, self.predicted = reads, a @ x
        self.r2 = 1 - ((self.predicted - y) ** 2).sum() / ((y - y.mean()) ** 2).sum()

    def fixed(self, table):
        return self.fixed_ms[table if self.per_file else "*"]

    def read_ms(self, table, nbytes):
        """One read of `nbytes` decoded bytes of `table`."""
        return self.fixed(table) + self.ms_per_gb * nbytes / 1e9 if nbytes > 0 else 0.0


def replay(model, dataset):
    """`(batch, reads, measured ms, modelled ms)` over each fused batch's measured reads."""
    out = []
    for name, batch in inputs.fused(dataset).items():
        reads = [n for n in batch.nodes if n.is_read]
        out.append((name, len(reads), inputs.ms(batch.run["load_us"]),
                    sum(model.read_ms(n.table, n.bytes) for n in reads)))
    return out


def residuals(model):
    """Modelled against measured, summed per size class of decoded bytes."""
    classes = [("< 50 MB", 0, 50e6), ("50 MB - 1 GB", 50e6, 1e9), ("1 - 10 GB", 1e9, 10e9),
               (">= 10 GB", 10e9, float("inf"))]
    rows = []
    for label, low, high in classes:
        pairs = [(r.us / 1e3, p) for r, p in zip(model.reads, model.predicted)
                 if low <= r.bytes < high]
        if pairs:
            measured, modelled = sum(m for m, _ in pairs), sum(p for _, p in pairs)
            rows.append((label, len(pairs), measured, modelled))
    return rows


def describe(dataset):
    print(f"## {inputs.TITLES[dataset]}")
    largest = max(chunks.unfused_reads(dataset) + chunks.fused_reads(dataset), key=lambda r: r.bytes)
    print(f"largest measured read GB = {largest.bytes / 1e9:.1f} ({largest.table})")
    for per_file in (False, True):
        model = Model(dataset, per_file)
        name = "a per file" if per_file else "one a"
        errors = [abs(p / (r.us / 1e3) - 1) for r, p in zip(model.reads, model.predicted) if r.us]
        print(f"### {name}")
        print(f"reads = {len(model.reads)}")
        print(f"R2 = {model.r2:.2f}")
        print(f"b ms per GB = {model.ms_per_gb:.1f}")
        if not per_file:
            print(f"a ms = {model.fixed('*'):.1f}")
        print(f"median absolute error of one read = {100 * statistics.median(errors):.0f}%")
        fixed = sum(model.fixed(r.table) for r in model.reads)
        print(f"fixed share of modelled time = {100 * fixed / model.predicted.sum():.0f}%")
        print()
        if per_file:
            print("| file | a ms |")
            print("|---|--:|")
            for table, value in sorted(model.fixed_ms.items(), key=lambda kv: -kv[1]):
                print(f"| {table} | {value:.1f} |")
            print()
        print("| decoded bytes of a read | reads | measured ms | modelled ms | error |")
        print("|---|--:|--:|--:|--:|")
        for label, n, measured, modelled in residuals(model):
            print(f"| {label} | {n} | {measured:,.0f} | {modelled:,.0f} | "
                  f"{100 * (modelled / measured - 1):+.0f}% |")
        print()
        print("| fused batch | reads | measured load ms | modelled ms | error |")
        print("|---|--:|--:|--:|--:|")
        for batch, n, measured, modelled in replay(model, dataset):
            print(f"| {batch} | {n} | {measured:,.0f} | {modelled:,.0f} | "
                  f"{100 * (modelled / measured - 1):+.1f}% |")
        print()


def main():
    for dataset in inputs.DATASETS:
        describe(dataset)


if __name__ == "__main__":
    main()
