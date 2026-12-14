"""Date order at sf1: how many fact row groups the static pruning and the prototype's filters cut.

    python3 date_order.py > out/date_order.txt

The queries are the batch set (`inputs.counted`). Four variants of the fact tables: rows in the
generator's order (`dbgen`/`dsdgen`, **base**) or sorted by date as `testdata/generate_testdata.sh`
sorts them (**sorted**), at 122,880 or 3,072 rows per row group. DuckDB 1.5.4 writes every variant with one thread, so only the row order
and the row-group size differ. The dimension tables are the repo's sf1 data
(`testdata/<ds>.sf1`, which `testdata/generate_testdata.sh` makes). Per variant:
1. `testdata/gen_stats.py` writes the statistics the prototype checks;
2. the engine's planner writes `tp1-single.plans.txt` (the `plan_goldens` tests with
   `UPDATE_CANONICAL=1` over a copy of the goldens): its row groups are after static pruning;
3. the prototype's filters (`scripts/exec_model`, `optimizer.pipeline.filtered`) run over that
   plan; their scans are the final plan's and the build sides they ran first.
A read's bytes are the compressed bytes of its columns over its row groups, from the footers.
Needs the rust-only test binary and `libpeacockdb_dphyp.so` in `target-img-25.02/`.
"""

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
from concurrent.futures import ProcessPoolExecutor

import pyarrow.parquet as pq

import chunks
import inputs

DATA = pathlib.Path(__file__).resolve().parent / ".data" / "date-order"
TARGET = inputs.REPO / "target-img-25.02"
os.environ.setdefault("PEACOCK_DPHYP_LIB", str(TARGET / "release" / "libpeacockdb_dphyp.so"))
sys.path.insert(0, str(inputs.REPO))

MODE = "tp1-single"
ORDERS = ("base", "sorted")
GROUP_ROWS = (122880, 3072)
JOBS = 4
SORT = {  # testdata/generate_testdata.sh's ORDER BY of each fact table
    "tpch": {"orders": "o_orderdate NULLS LAST, o_orderkey",
             "lineitem": "l_shipdate NULLS LAST, l_orderkey, l_linenumber"},
    "tpcds": {"catalog_returns": "cr_returned_date_sk NULLS LAST, cr_item_sk, cr_order_number",
              "catalog_sales": "cs_sold_date_sk NULLS LAST, cs_item_sk, cs_order_number",
              "inventory": "inv_date_sk NULLS LAST, inv_item_sk, inv_warehouse_sk",
              "store_returns": "sr_returned_date_sk NULLS LAST, sr_item_sk, sr_ticket_number",
              "store_sales": "ss_sold_date_sk NULLS LAST, ss_item_sk, ss_ticket_number",
              "web_returns": "wr_returned_date_sk NULLS LAST, wr_item_sk, wr_order_number",
              "web_sales": "ws_sold_date_sk NULLS LAST, ws_item_sk, ws_order_number"}}
GENERATOR = {"tpch": "dbgen", "tpcds": "dsdgen"}
SCAN = re.compile(r"GpuLoadParquet: table=(\w+), projections=\[(.*?)\], partition_groups=(\[.*?\]\]\])")


def variants():
    return [f"{order}-rg{rows}" for rows in GROUP_ROWS for order in ORDERS]


def make_facts(dataset, variant):
    """The variant's fact tables, written once."""
    import duckdb
    order, rows = variant.split("-rg")
    folder = DATA / variant / f"{dataset}.sf1"
    done = folder / ".done"
    if done.exists():
        return
    folder.mkdir(parents=True, exist_ok=True)
    with duckdb.connect() as db:
        db.execute(f"PRAGMA threads=1; SET temp_directory='{DATA / 'tmp'}'")
        if inputs.duckdb_extension_sql():
            db.execute(inputs.duckdb_extension_sql())
        db.execute(f"CALL {GENERATOR[dataset]}(sf=1)")
        for table, key in SORT[dataset].items():
            by = f"ORDER BY {key}" if order == "sorted" else ""
            db.execute(f"COPY (SELECT * FROM {table} {by}) TO '{folder / table}.parquet' "
                       f"(FORMAT parquet, ROW_GROUP_SIZE {rows})")
    done.touch()


def testdata_tree(variant):
    """A testdata tree for `PEACOCK_TESTDATA_DIR`: links to the repo's testdata, the variant's
    data, its own statistics, and real copies of the two plan golden folders the planner writes."""
    tree = DATA / "td" / variant
    if tree.exists():
        shutil.rmtree(tree)
    tree.mkdir(parents=True)
    for entry in inputs.TESTDATA.iterdir():
        if entry.name not in ("goldens", "stats", "tpch.sf1", "tpcds.sf1"):
            (tree / entry.name).symlink_to(entry.resolve())
    (tree / "goldens").mkdir()
    for entry in (inputs.TESTDATA / "goldens").iterdir():
        if entry.name in ("tpch.sf1", "tpcds.sf1"):
            shutil.copytree(entry, tree / "goldens" / entry.name)
        else:
            (tree / "goldens" / entry.name).symlink_to(entry.resolve())
    (tree / "stats").mkdir()
    for dataset in inputs.DATASETS:
        folder = tree / f"{dataset}.sf1"
        folder.mkdir()
        facts = DATA / variant / f"{dataset}.sf1"
        for table in (inputs.TESTDATA / f"{dataset}.sf1").glob("*.parquet"):
            source = facts / table.name if (facts / table.name).exists() else table.resolve()
            (folder / table.name).symlink_to(source)
        subprocess.run([sys.executable, "-I", str(inputs.TESTDATA / "gen_stats.py"), "--bench",
                        dataset, "--sf", "1", "--data-dir", str(folder), "--out",
                        str(tree / "stats" / f"{dataset}.sf1.json")], check=True,
                       stdout=subprocess.DEVNULL)
    return tree


def test_binary(deps):
    """The one rust-only test binary of `peacockdb-core`; two builds leave two, and then the
    choice is refused."""
    found = sorted(p for p in deps.glob("peacockdb_core-*")
                   if p.suffix == "" and os.access(p, os.X_OK))
    if len(found) != 1:
        raise SystemExit(f"need one test binary of peacockdb-core in {deps}, found: "
                         f"{', '.join(p.name for p in found) or 'none'}; remove the stale ones")
    return found[0]


def plan(tree):
    """The engine planner's tp1-single plans over the tree."""
    binary = test_binary(TARGET / "debug" / "deps")
    tests = [f"planner::tests::plan_goldens::{d}_tp1_single" for d in inputs.DATASETS]
    subprocess.run([str(binary), "--exact", *tests], check=True, stdout=subprocess.DEVNULL,
                   env=dict(os.environ, PEACOCK_TESTDATA_DIR=str(tree), UPDATE_CANONICAL="1"))


def footers(path):
    metadata = pq.ParquetFile(path).metadata
    names = [metadata.schema.column(i).name for i in range(metadata.num_columns)]
    return [{names[c]: metadata.row_group(g).column(c).total_compressed_size
             for c in range(metadata.num_columns)} for g in range(metadata.num_row_groups)]


def scan_bytes(scans, data, cache):
    """`(fact row groups read, fact row groups in all, bytes read)` of `(table, columns, groups)`."""
    read = total = size = 0
    for table, columns, groups in scans:
        if table not in cache:
            cache[table] = footers(data / f"{table}.parquet")
        sizes = cache[table]
        size += sum(sizes[g].get(c, 0) for g in groups for c in columns)
        if table in chunks.FACTS[data.name.split(".")[0]]:
            read, total = read + len(groups), total + len(sizes)
    return read, total, size


def groups_of(text):
    return sorted({int(g) for g in re.findall(r"\d+", text)})


def one_query(tree, dataset, query):
    """Static and filtered `(fact row groups read, of, bytes)` of one query."""
    from scripts.exec_model.optimizer.pipeline import filtered, mode_shape
    from scripts.exec_model.optimizer.stats import Statistics
    from scripts.exec_model.plans.engine_plan import read_plans
    from scripts.exec_model.plans.engine_run import CORPUS_BUDGET
    from scripts.exec_model.plans.tables import ParquetTables
    data = tree / f"{dataset}.sf1"
    written = read_plans(tree / "goldens" / f"{dataset}.sf1" / f"{MODE}.plans.txt")[query]
    result = filtered(written, Statistics(data), ParquetTables(data), mode_shape(MODE),
                      CORPUS_BUDGET)

    def scans(node):
        stack, out = [node], []
        while stack:
            n = stack.pop()
            if n.kind == "GpuLoadParquet":
                columns = [c.split("@")[0].strip()
                           for c in n.fields["projections"].strip("[]").split(",") if c.strip()]
                out.append((n.fields["table"], columns, groups_of(n.fields["partition_groups"])))
            stack.extend(n.children)
        return out

    cache = {}
    sides = [side for side, _ in result.kept.values()]
    return (query, scan_bytes(scans(written), data, cache),
            scan_bytes([s for n in (result.plan, *sides) for s in scans(n)], data, cache))


def planned(plans, queries):
    """`(planned, refused, missing)` of `queries`, in their order: a refused query has no scans."""
    from scripts.exec_model.plans.engine_plan import EngineNode
    return ([q for q in queries if isinstance(plans.get(q), EngineNode)],
            [q for q in queries if q in plans and not isinstance(plans[q], EngineNode)],
            [q for q in queries if q not in plans])


def measure(tree, dataset):
    """Per query of the batch set that the planner plans at sf1: `(static, filtered)`."""
    from scripts.exec_model.plans.engine_plan import read_plans
    plans = read_plans(tree / "goldens" / f"{dataset}.sf1" / f"{MODE}.plans.txt")
    queries, refused, missing = planned(plans, inputs.counted(dataset))
    if refused or missing:
        raise SystemExit(f"{dataset}: no sf1 plan for {refused + missing}")
    with ProcessPoolExecutor(JOBS) as pool:
        futures = [pool.submit(one_query, tree, dataset, q) for q in queries]
        return {q: (static, filtered) for q, static, filtered in (f.result() for f in futures)}


def main():
    results = {}
    for variant in variants():
        for dataset in inputs.DATASETS:
            make_facts(dataset, variant)
        tree = testdata_tree(variant)
        plan(tree)
        for dataset in inputs.DATASETS:
            results[(dataset, variant)] = measure(tree, dataset)
    (DATA / "results.json").write_text(json.dumps({f"{d} {v}": r for (d, v), r in results.items()}))
    report(results)


def report(results):
    print("A row is one variant. Row groups are fact row groups summed over the queries' reads; "
          "MB are compressed MB read.")
    for dataset in inputs.DATASETS:
        print(f"## {inputs.TITLES[dataset]} sf1")
        print("| variant | queries | row groups read, static | of | MB, static | MB, with filters "
              "| queries with a static cut | queries with a filter cut |")
        print("|---|--:|--:|--:|--:|--:|--:|--:|")
        for variant in variants():
            r = results[(dataset, variant)]
            static = [s for s, _ in r.values()]
            filtered = [f for _, f in r.values()]
            cut = sum(s[0] < s[1] for s in static)
            narrowed = sum(f[2] < s[2] for s, f in zip(static, filtered))
            print(f"| {variant} | {len(r)} | {sum(s[0] for s in static):,} "
                  f"| {sum(s[1] for s in static):,} | {sum(s[2] for s in static) / 1e6:,.0f} "
                  f"| {sum(f[2] for f in filtered) / 1e6:,.0f} | {cut} | {narrowed} |")
        for rows in GROUP_ROWS:
            base, ordered = results[(dataset, f"base-rg{rows}")], results[(dataset, f"sorted-rg{rows}")]
            for label, k in (("static", 0), ("with filters", 1)):
                b = sum(v[k][2] for v in base.values())
                s = sum(v[k][2] for v in ordered.values())
                moved = sum(ordered[q][k][2] < 0.95 * base[q][k][2] for q in base)
                print(f"rg{rows} {label}: base / sorted bytes = {b / s:.2f}x; "
                      f"queries that read 5% less sorted = {moved}")
        print()


if __name__ == "__main__":
    main()
