#!/usr/bin/env python3
"""A sample of every string column of a dataset, into `testdata/stats/<bench>.sf<N>.samples`, the
format `scripts/exec_model/optimizer/samples.py` reads: per column its NULL share in parts per
million over every row, then 1,024 values, value i being row `floor(i · rows / 1,024)` with the
row groups in file order, or every row of a table under 1,024. A positional sample, so the file is
the same on every run of the same data.

    testdata/gen_samples.py --bench tpch --sf 1 [--data-dir DIR] [--out FILE]
"""

from __future__ import annotations

import argparse
import pathlib
import sys

import pyarrow as pa
import pyarrow.parquet as pq

TESTDATA = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(TESTDATA.parent))
from scripts.exec_model.optimizer.cost import whole  # noqa: E402
from scripts.exec_model.optimizer.samples import SIZE, escaped  # noqa: E402


def positions(rows: int) -> list[int]:
    return list(range(rows)) if rows < SIZE else [i * rows // SIZE for i in range(SIZE)]


def table_samples(path: pathlib.Path) -> str:
    table = pq.read_table(path)
    out = []
    for field in table.schema:
        if not (pa.types.is_string(field.type) or pa.types.is_large_string(field.type)):
            continue
        column = table.column(field.name)
        rows = len(column)
        null_ppm = int(whole(column.null_count * 1_000_000 / rows)) if rows else 0
        out.append(f"== {path.stem}.{field.name} null_ppm={null_ppm}\n")
        values = column.take(pa.array(positions(rows), pa.int64())).to_pylist() if rows else []
        out += ["\\N\n" if value is None else escaped(value) + "\n" for value in values]
    return "".join(out)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--bench", required=True)
    parser.add_argument("--sf", required=True)
    parser.add_argument("--data-dir", type=pathlib.Path)
    parser.add_argument("--out", type=pathlib.Path)
    args = parser.parse_args()
    data = args.data_dir or TESTDATA / f"{args.bench}.sf{args.sf}"
    out = args.out or TESTDATA / "stats" / f"{args.bench}.sf{args.sf}.samples"
    text = "".join(table_samples(path) for path in sorted(data.glob("*.parquet")))
    out.write_text(text)
    print(f"{out}: {text.count(chr(10) + '== ') + text.startswith('== ')} columns", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
