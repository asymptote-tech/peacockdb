"""The load time split into copy, decompression, decode and host time, and the small files.

    python3 load_parts.py > out/load_parts.txt

Input: the Nsight profiles `loads.tsv` (one row per read of a profiled run). Each part is a
per-execution median, summed over the reads, so the totals differ from the timed runs; compare
the shares, not the totals. **Host time** is `unattributed_us`: time inside a read with no
device work. A small read copies less than 10 MB of compressed bytes.
"""

import statistics

import inputs

PARTS = [("copy", "h2d_us"), ("decompression", "decompress_us"), ("decode", "decode_us"),
         ("other device", "other_device_us"), ("host", "unattributed_us")]
SMALL = 10e6


def split(label, rows):
    total = sum(int(r["load_us"]) for r in rows)
    copied = sum(int(r["h2d_bytes"]) for r in rows)
    shares = " | ".join(f"{100 * sum(int(r[c]) for r in rows) / total:.0f}%" for _, c in PARTS)
    rate = copied / sum(int(r["h2d_us"]) for r in rows) / 1e3
    print(f"| {label} | {len(rows)} | {total / 1e3:,.0f} | {shares} | {copied / 1e9:.1f} "
          f"| {rate:.0f} |")


def small_reads(dataset, rows):
    small = [r for r in rows if int(r["h2d_bytes"]) < SMALL]
    total = sum(int(r["load_us"]) for r in rows)
    part = sum(int(r["load_us"]) for r in small)
    print(f"small reads = {len(small)} of {len(rows)}")
    print(f"small reads compressed GB = {sum(int(r['h2d_bytes']) for r in small) / 1e9:.2f}")
    print(f"small reads share of load time = {100 * part / total:.0f}%")
    if small:
        print(f"median small read ms = "
              f"{statistics.median(int(r['load_us']) for r in small) / 1e3:.1f}")
        decompress = sum(int(r["decompress_us"]) for r in small)
        print(f"small reads decompression GB/s = "
              f"{sum(int(r['h2d_bytes']) for r in small) / decompress / 1e3:.2f}")
    large = [r for r in rows if int(r["h2d_bytes"]) >= SMALL]
    decompress = sum(int(r["decompress_us"]) for r in large)
    print(f"large reads decompression GB/s = "
          f"{sum(int(r['h2d_bytes']) for r in large) / decompress / 1e3:.1f}")


def main():
    for dataset in inputs.DATASETS:
        queries = set(inputs.counted(dataset))
        unfused = [r for r in inputs.profile(dataset, "loads") if r["query"] in queries]
        fused = inputs.profile(dataset, "loads", "all")
        print(f"## {inputs.TITLES[dataset]}")
        print("| run | reads | load ms | " + " | ".join(p for p, _ in PARTS)
              + " | copied GB | copy GB/s |")
        print("|---|--:|--:|" + "--:|" * len(PARTS) + "--:|--:|")
        split("unfused", unfused)
        split("fused all", fused)
        print()
        print("### unfused")
        small_reads(dataset, unfused)
        print("### fused all")
        small_reads(dataset, fused)
        print()


if __name__ == "__main__":
    main()
