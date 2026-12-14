"""DuckDB at sf1 in three modes, over the batch sets of the bar.

    python3 duckdb_modes.py > out/duckdb_modes.txt

- **a**, the bar's method: one CLI process per run (`duckdb <db> -c <settings> -c <query>`, as
  `benchmarks/duckdb_minimal.sh` runs it), six runs per query, the second-smallest kept, summed
  over the batch. The floor is `SELECT 1` timed the same way.
- **b**: one process and one connection run the batch in sequence: a warm-up pass, then six
  rounds; the batch time is the second-smallest round.
- **c**: one process, one DuckDB instance and k connections take queries from one queue in list
  order: a warm-up round, then six rounds; the batch time is the second-smallest round.
Each b and c configuration runs in a new process, so its buffer pool starts empty. The databases
are DuckDB's own `dbgen(sf=1)` and `dsdgen(sf=1)`, made under `.data/` on the first run. Times are
measured on the host that runs the script, so a rerun gives other milliseconds.
"""

import multiprocessing
import os
import pathlib
import platform
import queue
import statistics
import subprocess
import threading
import time

import inputs

DATA = pathlib.Path(__file__).resolve().parent / ".data"
GENERATOR = {"tpch": "dbgen", "tpcds": "dsdgen"}
SETTINGS = ("SET default_null_order='nulls_last_on_asc_first_on_desc'; "
            "SET integer_division=true; SET temp_directory='{tmp}';")
RUNS = ROUNDS = 6
KS = (2, 4, 8)


def second_smallest(values):
    return sorted(values)[1]


def corpus_sql(path):
    """The query without its `--` comments and its final `;` (duckdb_minimal.sh's `corpus_sql`)."""
    text, out, quoted, i = path.read_text(), [], False, 0
    while i < len(text):
        if text[i] == "'":
            quoted = not quoted
        if not quoted and text.startswith("--", i):
            i = text.find("\n", i) if "\n" in text[i:] else len(text)
            continue
        out.append(text[i])
        i += 1
    return "".join(out).strip().rstrip(";").strip()


def database(dataset):
    import duckdb
    path = DATA / f"{dataset}.sf1.duckdb"
    if not path.exists():
        DATA.mkdir(exist_ok=True)
        with duckdb.connect(str(path)) as connection:
            if inputs.duckdb_extension_sql():
                connection.execute(inputs.duckdb_extension_sql())
            connection.execute(f"CALL {GENERATOR[dataset]}(sf=1)")
            connection.execute("CHECKPOINT")
    with path.open("rb") as file:  # the page cache holds the file before any timed run
        while file.read(1 << 24):
            pass
    return path


def settings():
    return SETTINGS.format(tmp=DATA / "tmp")


def cli_ms(db, sql):
    start = time.perf_counter()
    subprocess.run(["duckdb", str(db), "-c", settings(), "-c", sql], check=True,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return (time.perf_counter() - start) * 1e3


def mode_a(db, texts):
    per_query = {q: second_smallest([cli_ms(db, sql) for _ in range(RUNS)])
                 for q, sql in texts.items()}
    return per_query, second_smallest([cli_ms(db, "SELECT 1") for _ in range(RUNS)])


def run_round(connection_for, texts, k):
    """One round of the batch over `k` workers; `(wall ms, rows per query)`."""
    work, rows = queue.Queue(), {}
    for q in texts:
        work.put(q)
    start = threading.Barrier(k + 1)

    def worker(cursor):
        start.wait()
        while True:
            try:
                q = work.get_nowait()
            except queue.Empty:
                return
            rows[q] = cursor.execute(texts[q]).to_arrow_table().num_rows

    threads = [threading.Thread(target=worker, args=(connection_for(i),)) for i in range(k)]
    for t in threads:
        t.start()
    start.wait()
    began = time.perf_counter()
    for t in threads:
        t.join()
    return (time.perf_counter() - began) * 1e3, rows


def in_process(db, texts, k, results):
    import duckdb
    connection = duckdb.connect(str(db), read_only=True)
    cursors = [connection.cursor() for _ in range(k)]
    for cursor in cursors:
        cursor.execute(settings())
    _, reference = run_round(cursors.__getitem__, texts, k)
    walls = []
    for _ in range(ROUNDS):
        wall, rows = run_round(cursors.__getitem__, texts, k)
        walls.append(wall)
        if rows != reference:
            raise AssertionError(f"k={k}: the row counts changed between rounds")
    results.put((second_smallest(walls), reference))


def mode_bc(db, texts, k):
    """The batch time of one process with `k` connections, and its row counts."""
    context = multiprocessing.get_context("spawn")
    results = context.Queue()
    child = context.Process(target=in_process, args=(db, texts, k, results))
    child.start()
    out = results.get()
    child.join()
    return out


def main():
    print(f"duckdb = {subprocess.run(['duckdb', '--version'], capture_output=True, text=True).stdout.split()[0]}")
    model = next((line.split(":", 1)[1].strip() for line in open("/proc/cpuinfo")
                  if line.startswith("model name")), platform.machine())
    print(f"host cores = {os.cpu_count()}; cpu = {model}")
    for dataset in inputs.DATASETS:
        db = database(dataset)
        texts = {q: corpus_sql(inputs.TESTDATA / f"{dataset}-queries" / f"{q.replace('_', '-')}.sql")
                 for q in inputs.counted(dataset)}
        per_query, floor = mode_a(db, texts)
        a = sum(per_query.values())
        a_out = a - floor * len(texts)
        print(f"## {inputs.TITLES[dataset]} sf1, {len(texts)} queries")
        print(f"a ms = {a:,.0f}; floor ms = {floor:.0f}; a without floors ms = {a_out:,.0f}")
        b, reference = mode_bc(db, texts, 1)
        print("| mode | batch ms | / a | / a without floors | rows as b |")
        print("|---|--:|--:|--:|---|")
        print(f"| b, in sequence | {b:,.0f} | {b / a:.2f} | {b / a_out:.2f} | yes |")
        for k in KS:
            c, rows = mode_bc(db, texts, k)
            print(f"| c, {k} connections | {c:,.0f} | {c / a:.2f} | {c / a_out:.2f} "
                  f"| {'yes' if rows == reference else 'no'} |")
        print(f"median a per query ms = {statistics.median(per_query.values()):.0f}")
        print()


if __name__ == "__main__":
    main()
