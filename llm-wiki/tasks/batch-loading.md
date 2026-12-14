# A report and a design for batches that read each column once

Kind: production

## Why

A **fused batch** is a list of queries that query-fuser joins into one plan
([`query-fuser.md`](../designs/query-fuser.md)). Each query of the plan is a **root**. A **read**
is one call of a scan that brings columns of one parquet file to the device: copy, decompression
and decode. The **pinned host cache** holds the compressed files in host memory, so a read starts
there. Queries of a fused batch share one read per file. The **load time** of a batch is the
summed time of its reads, `load_us` in the committed results. Its **execution time** is the summed
time of all its other nodes. Both are device-side clocks.

The **bar** is DuckDB on 128 cores: the sum of the CLI's per-query wall times over warm runs. Each
wall time includes a process floor of 30 ms on TPC-H and 36 ms on TPC-DS (measured).
[`query-batching.md`](../reports/query-batching.md) gives the bar and the fused times.
`scripts/calibration/batching_report.py` writes them from `testdata/benchmark-results/`.

The table below has one row per benchmark at sf40. The batch is "all", every counted query of the
list in one fused batch, on the H100. The time columns are in milliseconds and were measured. The
last column is the bar divided by load time plus execution time.

| benchmark | queries | bar, ms | load time, ms | execution time, ms | bar / fused |
|---|--:|--:|--:|--:|--:|
| TPC-H | 22 | 13,401 | 3,703 | 1,821 | 2.43× |
| TPC-DS | 79 | 25,602 | 17,196 | 14,530 | 0.81× |

Most of the load time reads the same data again. **Decoded bytes** are all the bytes that a batch's
reads decode. **Distinct bytes** count each (file, row group, column) once. The committed load
records give 118.9 GB decoded for 42.6 GB distinct on TPC-H, and 546.6 GB for 62.2 GB on TPC-DS.
The report's section 6 computes these figures with a committed script.

The causes are in the code on master:
- The scheduler admits roots in list order (`executor/driver/scheduler.rs`, `admit`).
- The **cap** is the number of roots that run at once. The cap rule sets it from the memory
  budget ("The cap rule" in `query-fuser.md`). Six of the eight batches ran at a cap of 1 or 2.
- The **hold rule** makes a root that waits for the cap read its table again ("The hold rule").
- No decoded data outlives a run, and reads never overlap execution. The report's section 5 gives
  the code for both.

The target is a bar 10 times the peacockdb time on each benchmark. **Chain Q** is the port of the
prototype's optimizer into the engine ([`optimizer-port-design.md`](optimizer-port-design.md)).
By the projection in the report's section 2, chain Q alone gives about 2.8× on TPC-H and 1.4× on
TPC-DS (modelled). The load time is the larger part of the gap.

This task writes a report and a design in `llm-wiki/`. It changes no engine code. Each step of the
design gets its own spec later.

## Decisions

If the report's evidence goes against a decision below, the report says so, and the decision is
open again.

- **The bar stays the sum of warm latencies.** The report gives DuckDB's batch modes beside it, and
  says if they change a conclusion.
- **Residency in device memory is a product mode.** A **column cache** keeps decoded column chunks
  in device memory after a plan ends, within a byte limit. When a batch's data fits, the cache
  keeps all of it. When the data does not fit, the batch planner ([The design](#the-design)) groups
  the batch, and the cache keeps what the next queries need.
- **Each batch gets two times.** **Full-cache time** starts with the cache full. **Empty-cache
  time** starts with no column in the cache and with the pinned host cache full, as on master.
- **Chain R, the chain of this spec, runs beside chain Q.** A design step that needs chain Q's
  session, or chain Q's **filters in flight** (`optimizer-port-design.md`, section 3.3), starts
  after them.
- **Other hardware is out.** The committed H200 results are not used.
- **The first step of the design groups batches on the fuser prototype.** No C++ comes before it.
- **The benchmark refuses a retry after an out-of-memory error.** For the product, a retry is a
  policy that the design describes.
- **Prefetch ([The design](#the-design)) reads every scan of a step at first.** After the engine's
  filters in flight are measured, footer bounds decide which scans wait. The design names that
  measurement and its step.
- **The cache keeps decimals as wide as the scan gives them on master.** Narrow decimals belong to
  the storage-format work.

## The report

The report is [`reports/batch-loading.md`](../reports/batch-loading.md). It follows "Writing
reports" in [`coding-style.md`](../coding-style.md#writing-reports), in this order.

1. The question and the bar. The report says what 10× needs from the load time and from the
   execution time, per benchmark, for the lists at sf40 on the H100.
2. How the numbers are made:
   - the committed inputs: `testdata/benchmark-results/h100-80gb-hbm3/` and
     `testdata/calibration/h100-80gb-hbm3/`, with the parser that reads them;
   - the model of one read, `a + b × bytes`, each term explained, with its residuals;
   - the batch simulator, its inputs and policies, and its check against the measured reads;
   - the projection of chain Q.
3. The projection of chain Q uses the prototype on master. For each query, it takes the bytes of
   the **written plan**, the plan as DataFusion writes it. It also takes the bytes under **FULL**,
   the prototype's whole optimizer. Chain Q's last stage gives 1.00 of FULL on TPC-H and 1.001 on
   TPC-DS (`optimizer-port-design.md`, section 2). These figures are at `tp1-single` and sf1, in
   the prototype's bytes. The report moves each ratio from sf1 bytes to sf40 times, and states this
   assumption and its direction.
4. The uncertainty: what each model leaves out, and how far it can move a conclusion.
5. How a batch reads today, with file and line on the base commit:
   - the pinned host cache, the scan's read, and decimal widening;
   - the fused plan's shared reads, the cap, the hold rule, and admission order;
   - the single host thread, the default stream, and `end_plan`.
6. Where the time goes, per query and per batch, for both benchmarks:
   - the load time against the execution time;
   - the load time split into copy, decompression, decode and host time;
   - the fixed cost per read against its bytes, and the small files;
   - decoded against distinct bytes, and the re-reads per table;
   - whether the distinct bytes fit the memory pool;
   - the execution time by operator, and the outlier queries.
7. The experiments, each with its method, inputs and result:
   - the batch simulator, under byte limits from 40 GiB to the pool's 69 GiB;
   - date order at sf1. The **static pruning** of the planner and the prototype's filters each
     cut row groups. The experiment counts the cut on date-sorted data and on the generator's
     order, at 122,880 and 3,072 rows per row group. The generator sorts fact tables by date
     (`testdata/generate_testdata.sh`), so the sf40 measurements read sorted data;
   - DuckDB at sf1, in three modes: one CLI process per query, one process in sequence, and one
     process with concurrent queries.
8. Prior art, per problem. The lists below are a minimum. For each system, the report gives what it
   did, what that gave, under which conditions, and what carries over to this engine.
   - Data that crosses PCIe for each query: Sirius, Crystal, HeavyDB, Kinetica, BlazingSQL and
     Theseus, NVIDIA's GQE, spark-rapids, and Velox's cuDF backend. The report also gives the
     published GPU-against-CPU results, with the location of the data in each.
   - Concurrent queries that read the same data: QPipe, Crescando, CJOIN, DataPath, SharedDB,
     cooperative scans in MonetDB/X100, and predictive buffer management. Multi-query optimization:
     Sellis, Roy et al., Zhou et al., and MRShare.
   - A cache for a known order of work: Belady's eviction, workload-aware batch scheduling, and
     cache thrashing on co-processors (Breß et al.).
   - Transfer and compute that overlap on one device, and the cost of shared multiprocessors.
   - The read path: parquet layout for GPU decode, batched decompression, and the fixed cost per
     read.
9. What each remedy gives. A ladder goes from today to the device's limit, with and without chain
   Q. Its rungs are shared reads, grouping and order, the cache, prefetch, and residency. Two more
   rungs assume execution 1.5× and 2× faster; the report marks them as assumptions.
10. The approach. Each choice traces to sections 5-9. The report says why grouping comes before
    the cache, and why a group is a set of resident data and not a fused plan. It says why
    eviction goes by next use, and why reads run on their own thread and streams. It says why the
    host tier keeps only small chunks, and why the storage-format work takes the fixed cost per
    read. It names each rejected alternative and the reason.
11. What is not known, each with the measurement that settles it:
    - a query's peak memory, which decides one group or two on TPC-DS;
    - the overlap that shared multiprocessors leave;
    - pool fragmentation, and the reader's scratch memory;
    - sf100.

Appendices hold the sources, the versions, the full tables and the glossary.

Each claim from prior art cites its paper, repository or documentation, with a link and the date
read. The report marks a vendor's number as the vendor's. The author removes a claim whose source
does not open.

## The design

The design is [`designs/batch-loading.md`](../designs/batch-loading.md). `query-fuser.md` stays as
the reference for the fuser. The design covers these parts.

- The **batch planner**, a pure function. Its input is each query's **working set** (file, column,
  row groups) and its **peak**, the device memory that its execution needs beyond its reads. The
  design names the source of the peak and its kind, for example the accountant's peak, a lower
  bound. The output is a list of **steps**, one query each, with the reads and evictions before
  it, and a forecast.
- The column cache:
  - where it lives, its unit, and a hit as a slice without a copy;
  - its charge to the driver's memory budget, and eviction by next use;
  - the **host tier** in pinned host memory, and when that tier pays.
- The **load manager**: its thread and streams, the memory kept for reads, and cancellation. Its
  **prefetch** reads later steps while the current step runs.
- Memory against the pool, failure, oversubscription, and the two times.
- The **batch report**. For each batch, it gives:
  - decoded and distinct bytes, re-reads, and the pool's peak;
  - the forecast beside the measurement, and cache hits;
  - the load time hidden under execution and the load time left exposed, and the two times.
- The C and Rust interfaces, as a sketch: what master has, and what is new.
- Where chain Q meets it:
  - a planned tree before its run;
  - a peak that depends on the join order;
  - filters in flight that read part of a working set.
- The steps it lands in. The batch report measures each step. The design marks each expected gain
  as simulated or estimated. Each step says what a CPU run checks and what needs a device run.

## Scope

- Files written:
  - `llm-wiki/reports/batch-loading.md` and `llm-wiki/designs/batch-loading.md`;
  - `llm-wiki/artifacts/batch-loading/`, a new folder. It holds the scripts and outputs behind
    every figure, the simulator, and the date-order and DuckDB experiments. Its README names the
    command for each table;
  - one line in `query-batching.md` and one in `query-fuser.md`, each a link to the report;
  - `llm-wiki/tasks/batch-loading-impl.md` and `llm-wiki/tasks/batch-loading-detail.md`;
  - a new chain R section in `llm-wiki/tasks/tasks.md`, base master, with this task as its only
    entry.
- Branch: `ENS-batch-loading`, from master.
- Code: none in the engine. No file under `peacockdb-core/`, `peacockdb-ffi/`, `cpp/`,
  `flatbuffers/` or `docker/` changes. The scripts live in the artifacts folder.
- Component-level API: none.
- Data: the sf1 data that the experiments make stays out of git. The script that makes it is in.

## Constraints

- The work runs on a CPU. No device run, and no paid host.
- A committed script makes every number in the report and the design from committed inputs.
  Otherwise the number is a citation. The sf40 data is not on the CPU host; the committed results
  stand in for it.
- The scripts run in the build image's `/opt/venv` through `scripts/build-test.sh`
  ([`build-test.md`](../build-test.md)). DuckDB is 1.5.4, as `docker/pins.env` pins it.
- The report, the design, the README, and the commit and PR text follow
  [Documentation](../coding-style.md#documentation).

## Done when

- The report and the design are on `ENS-batch-loading`.
- Every script in the artifacts folder reruns to its committed output within an hour on the CPU
  host.
- The report passes the mechanical check of "Writing reports". Every number traces to a source
  file, every link resolves, and no term comes before its definition.
- A PR against master is open.

## Glossary

- **bar**, **execution time**, **fused batch**, **load time**, **read**, **root**: see
  [Why](#why).
- **cap**, **hold rule**, **chain Q**, **pinned host cache**: see [Why](#why).
- **filters in flight**: see [Decisions](#decisions).
- **decoded bytes**, **distinct bytes**: see [Why](#why).
- **column cache**, **empty-cache time**, **full-cache time**: see [Decisions](#decisions).
- **FULL**, **static pruning**, **written plan**: see [The report](#the-report).
- **batch planner**, **batch report**, **host tier**, **load manager**, **peak**, **prefetch**,
  **step**, **working set**: see [The design](#the-design).

Solved under its constraints. `rerun.sh` reruns every script from an empty data folder in 14 minutes;
only DuckDB's times differ. No engine code moved. Departures, none of them a shortcut or bandaid:
- Distinct bytes are 42.4 GB on TPC-H and [59.2-62.4] GB on TPC-DS. Column widths fix them only to
  this range.
- The TPC-DS "chain Q, today" rung is [1.15-1.41]x, not 1.4x. The fixed cost per read stays.
- The chain Q projection is in section 3 of the report. Its bytes come from the committed goldens.
- Chain Q keeps fused plans on written plans. The rungs with chain Q need stage 4 of the design.
- `duckdb_modes.txt` depends on the host, so its times do not rerun to the committed copy.
