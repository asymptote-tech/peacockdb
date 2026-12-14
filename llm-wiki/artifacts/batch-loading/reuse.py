"""Decoded against distinct bytes, the re-reads per file, and whether the batch fits the pool.

    python3 reuse.py > out/reuse.txt

Decoded bytes: the summed `batch_bytes` of the reads of the fused `all` batch. Distinct bytes:
each (file, column, row group) of the batch set's working sets once, as `[low-high]` over the
widths that fit the reads (`chunks.distinct_range`). GB is 1e9 bytes and GiB 2^30 bytes.
"""

from collections import defaultdict

import chunks
import inputs

GIB = 1 << 30
BUDGET = inputs.POOL_BYTES - inputs.POOL_BYTES * 10 // 100


def width_error(dataset):
    shape = chunks.geometry(dataset)
    reads = [r for r in chunks.unfused_reads(dataset) + chunks.fused_reads(dataset)
             if r.rows and r.columns and r.bytes]
    return max(abs(r.rows * sum(shape.width[r.table][c] for c in r.columns) - r.bytes) / r.bytes
               for r in reads)


def report(dataset):
    queries = inputs.counted(dataset)
    batch = inputs.fused(dataset)["all"]
    reads = [n for n in batch.nodes if n.is_read]
    sets = chunks.working_sets(dataset, queries)
    union = set().union(*sets.values())
    low, high = chunks.distinct_range(dataset, union)
    decoded = sum(n.bytes for n in reads)
    timed = inputs.unfused(dataset)
    peaks = {q: int(timed[q].run["peak_bytes"]) for q in queries}
    own = {q: sum(n.bytes for n in timed[q].nodes if n.is_read) for q in queries}
    beyond = {q: max(0, peaks[q] - own[q]) for q in queries}
    biggest, beyond_biggest = max(peaks, key=peaks.get), max(beyond, key=beyond.get)
    compressed = sum(int(r["h2d_bytes"]) for r in inputs.profile(dataset, "loads", "all"))
    print(f"## {inputs.TITLES[dataset]}")
    print(f"fused all reads = {len(reads)}")
    print(f"fused all re-reads = {batch.batch['rereads']}")
    print(f"fused all cap = {batch.batch['cap']}")
    print(f"fused all decoded GB = {decoded / 1e9:.1f}")
    print(f"largest error of a read's bytes under the fitted widths = {width_error(dataset):.1%}")
    print(f"distinct GB = [{low / 1e9:.1f}-{high / 1e9:.1f}]")
    print(f"decoded / distinct = [{decoded / high:.1f}-{decoded / low:.1f}]x")
    print(f"distinct GiB = [{low / GIB:.1f}-{high / GIB:.1f}]")
    print(f"fused all compressed bytes copied GB (profiled) = {compressed / 1e9:.1f}")
    print(f"pinned host cache prefill GB = {int(batch.run['prefill_bytes']) / 1e9:.1f}")
    print(f"largest accountant peak GiB = {peaks[biggest] / GIB:.1f} ({biggest})")
    print(f"largest peak beyond own reads GiB = {beyond[beyond_biggest] / GIB:.1f} "
          f"({beyond_biggest})")
    print(f"pool GiB = {inputs.POOL_BYTES / GIB:.1f}; cap budget GiB = {BUDGET / GIB:.1f}")
    for label, peak in (("low", beyond[beyond_biggest]), ("high", peaks[biggest])):
        print(f"distinct + largest P {label} GiB = [{(low + peak) / GIB:.1f}-"
              f"{(high + peak) / GIB:.1f}]")
    alone = {q: own[q] + peaks[q] for q in queries}
    largest = max(alone, key=alone.get)
    print(f"largest one query, own reads + P high GiB = {alone[largest] / GIB:.1f} ({largest})")
    print()
    per_table = defaultdict(lambda: [0, 0])
    for n in reads:
        per_table[n.table][0] += 1
        per_table[n.table][1] += n.bytes
    print("| file | reads | decoded GB | distinct GB | decoded / distinct |")
    print("|---|--:|--:|--:|--:|")
    for table, (count, size) in sorted(per_table.items(), key=lambda kv: -kv[1][1]):
        lo, hi = chunks.distinct_range(dataset, {c for c in union if c[0] == table})
        span = f"{lo / 1e9:.1f}" if hi - lo < 0.05e9 else f"[{lo / 1e9:.1f}-{hi / 1e9:.1f}]"
        ratio = f"{size / hi:.1f}x" if hi else "-"
        print(f"| {table} | {count} | {size / 1e9:.1f} | {span} | {ratio} |")
    print()


def main():
    for dataset in inputs.DATASETS:
        report(dataset)


if __name__ == "__main__":
    main()
