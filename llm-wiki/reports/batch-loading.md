# Batches that read each column once: evidence, prior art and approach

This report asks how the load side of a fused batch must change to reach 10 times DuckDB on 128
cores. It also says what to build. Its design is
[`designs/batch-loading.md`](../designs/batch-loading.md). Every measured or modelled number comes
from a script in [`artifacts/batch-loading/`](../artifacts/batch-loading/README.md), which names the
command for each table. Cited numbers name their source, and Appendix A links each source.

## 1. The question and the bar

A **fused batch** is a list of queries that query-fuser joins into one plan
([`query-fuser.md`](../designs/query-fuser.md)). Each query of the plan is a **root**.

A **read** is
one call of a scan that brings the columns of one parquet file to the device: copy, decompression
and decode. A **shared read** is one read that several roots use. The **load time** of a batch
is the summed time of its reads (`load_us`). Its **execution time** is the summed time of all its
other nodes (`execute_us`). Both are device-side clocks. The **total** is load time plus
execution time.

The **bar** is DuckDB on 128 cores: the sum of its per-query wall times over warm runs. Each wall
time is one CLI process. It includes a **floor**, the time of `SELECT 1` run the same way: 30 ms
on TPC-H and 36 ms on TPC-DS (measured). [`query-batching.md`](query-batching.md) gives the bar and
the fused times.

The workload is the **batch set**: every counted query of the list at sf40, 22 on TPC-H and 79 on
TPC-DS. The **all batch** is the whole batch set in one fused batch, on the H100. The **target** is
a tenth of the bar: the total at which the bar is 10 times the peacockdb time.

The table has one row per benchmark, with times in ms. The load time and the execution time were
measured on the all batch. The bar comes from DuckDB's measured runs, and the target is computed
from it. The **bar without floors** is the bar less one floor per query. The last two columns give
how far the execution time alone and the total stand above the target.

| benchmark | bar | bar without floors | load time | execution time | bar / total | target | execution / target | total / target |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| TPC-H | 13,401 | 12,741 | 3,703 | 1,821 | 2.43x | 1,340 | 1.36x | 4.12x |
| TPC-DS | 25,602 | 22,758 | 17,196 | 14,530 | 0.81x | 2,560 | 5.68x | 12.39x |

So 10x needs two things on each benchmark. The load time must leave the batch's time almost
entirely, because the target is below the execution time alone. And the execution time must fall:
1.36x on TPC-H and 5.68x on TPC-DS, with no load time at all. This report covers the first. It
uses the second only to say what the first is worth.

## 2. How the numbers are made

### 2.1 The inputs and the parser

The inputs are committed results of the H100 runs at sf40:

- `testdata/benchmark-results/h100-80gb-hbm3/`: the timed trees of each query run alone
  (`tp1_single.benchmark.txt`), and of the four fused batches first3, first10, first20 and all
  (`fused/<ds>.sf40/tp1_single.fused.txt`);
- `testdata/calibration/h100-80gb-hbm3/`: Nsight profiles of the same runs. `loads.tsv` splits each
  read into its parts, and `hbm.tsv` gives the device-memory bytes of each call;
- `testdata/benchmark-results/duckdb-cpu128/`: the bar.

[`inputs.py`](../artifacts/batch-loading/inputs.py) reads them. It reuses the readers of
`scripts/calibration/batching_report.py`, which owns the formats, and adds a reader of the timed
tree. Its test checks every query and every fused batch. The reads of each tree sum to the
`load_us` of the run's summary line, and all nodes to its `device_us`. A shared read counts once.

A **chunk** is one (file, column, row group). The **working set** of a query is the set of chunks
its reads bring, from its unfused tree. **Decoded bytes** are the bytes that a batch's reads
decode, the trees' `batch_bytes`. **Distinct bytes** count each chunk of the batch set's working
sets once.

A tree gives bytes per read, not per column. So [`chunks.py`](../artifacts/batch-loading/chunks.py)
fits a decoded width per column, by non-negative least squares over the bytes per row of every
read. Under the fitted widths, the largest error of a read's bytes is below 0.05 %. Distinct bytes
are thus modelled from measured decoded bytes.

On three TPC-DS files the reads do not fix every width: catalog_sales, catalog_returns and
store_returns have more columns than independent reads. Many sets of widths fit the reads exactly.
So distinct bytes are a range, written **[low-high]**: the lowest and the highest over every exact
fit.

### 2.2 The model of one read

The time of one read is modelled as `t = a + b x bytes`. Here `t` is the read's time in ms. `a`
is a fixed cost per read, in ms. `bytes` is the read's decoded bytes in GB, and `b` is the cost per
decoded GB. A second form gives each file its own `a`, written `a_file`.

Both forms are fitted by non-negative least squares on 216 reads (TPC-H) and 1,351 reads (TPC-DS).
These are the unfused reads of the batch set, and each read of the four fused batches once. The
table has one row per benchmark and form. R2 is the share of the variance of `t` that the model
explains. The error of one read is relative to its measured time.

| benchmark | form | R2 | a, ms | b, ms per GB | median error of one read | fixed share of modelled time |
|---|---|--:|--:|--:|--:|--:|
| TPC-H | one a | 0.69 | 43.2 | 12.3 | 37 % | 60 % |
| TPC-H | a_file | 0.79 | per file | 10.4 | 21 % | 66 % |
| TPC-DS | one a | 0.46 | 24.7 | 10.5 | 34 % | 69 % |
| TPC-DS | a_file | 0.68 | per file | 8.8 | 13 % | 74 % |

The `a_file` form is the one the simulator uses. On TPC-H its fixed costs run from 73.7 ms
(lineitem) down to 0.9 ms (nation). On TPC-DS they run from 63.0 ms (customer) to 0.7 ms
(income_band).
They follow file size. So `a_file` can also hold a cost that grows with the file, for example per
row group, and not only a cost per call.

The residuals depend on size. On reads under 50 MB the model is high by 31 % (TPC-H) and 15 %
(TPC-DS). On TPC-H reads of 1-10 GB it is low by 14 %, and on TPC-DS reads of 50 MB-1 GB low by
20 %. On reads of 10 GB or more it is within 3 %.

The check against whole batches replays the model on each fused batch's measured reads. The
modelled load time was within 12.3 % of the measured one on all eight batches. On the all batch it
was low by 6.1 % (TPC-H) and 1.5 % (TPC-DS).

### 2.3 The batch simulator

The simulator ([`simulator/`](../artifacts/batch-loading/simulator/run.py)) gives the load time of
a batch under a policy. Its inputs are the working sets, the fitted widths and the `a_file` model.
The fitted widths give the low end of the distinct bytes' range.

The **peak** of a query is the device memory its execution needs beyond its reads. The trees give
`peak_bytes`, the peak of the driver's memory accountant. It counts only the buffers that the
accountant tracks, and it includes the query's own reads.

So the simulator takes two values. **P
low** is `peak_bytes` less the query's read bytes. **P high** is the whole `peak_bytes`, which
counts the query's reads a second time. The true peak can be above both.

The **byte limit** is the device memory that reads, kept chunks and execution share. The fuser's
**budget** is 62.1 GiB, the rmm pool's 69 GiB less 10 %. The simulator runs at byte limits of 40,
50, 62.1 and 69 GiB.

The policies, from today to the best:

- **Today simulated** follows the fuser's rules. The **cap** is the number of roots that run at
  once; the **cap rule** sets it from the budget. The **hold rule** decides, for a root that must
  wait, whether it holds a buffer of the shared read or reads its table again. A **re-read** is
  such a second read. Roots start in list order.
- **Grouping** splits the batch into groups whose working sets and largest peak fit the byte
  limit. Each group reads each of its files once. The simulator tries three methods and keeps the
  cheapest. One merges the pair of groups that saves the most load time, again and again. Two
  split an order into contiguous groups: the list order, and an order that puts queries with
  shared files next to each other.
- Grouping then chains the groups, so that each group shares the most read time with the group
  before it. The tables call this "grouping and order". Order matters only with the cache.
- The **column cache** keeps decoded chunks in device memory between groups, within the byte limit
  less the group's largest peak. Before a group, chunks it does not need leave. **Belady** evicts
  the chunk whose next use is furthest away. **LRU** evicts the chunk used least recently.
- **One query per step** runs the cache with one query per group. A **step** is the unit of work
  that runs after its reads: here one query.
- The **lower bound** reads each chunk of the batch once, with one read per file.

The simulator is checked against the measured fused batches. The table has one row per batch.
Each pair gives the simulated value against the measured one, for the fused plan. Decoded bytes
are in GB, and the load times in ms.

| batch | reads | re-reads | cap | decoded GB | load time sim | load time measured | error |
|---|--:|--:|--:|--:|--:|--:|--:|
| TPC-H first3 | 9 / 9 | 1 / 1 | 3 / 3 | 24.3 / 24.3 | 626 | 585 | +7.0 % |
| TPC-H first10 | 24 / 31 | 16 / 23 | 1 / 1 | 64.0 / 76.2 | 1,599 | 2,105 | -24.1 % |
| TPC-H first20 | 42 / 43 | 34 / 35 | 1 / 1 | 124.5 / 114.0 | 3,312 | 3,418 | -3.1 % |
| TPC-H all | 45 / 46 | 37 / 38 | 1 / 1 | 129.4 / 118.9 | 3,554 | 3,703 | -4.0 % |
| TPC-DS first3 | 9 / 9 | 1 / 1 | 3 / 3 | 6.8 / 6.8 | 315 | 281 | +12.3 % |
| TPC-DS first10 | 29 / 40 | 13 / 24 | 2 / 2 | 63.5 / 61.4 | 1,355 | 1,489 | -9.0 % |
| TPC-DS first20 | 113 / 121 | 88 / 101 | 1 / 2 | 177.6 / 182.1 | 5,094 | 5,297 | -3.8 % |
| TPC-DS all | 417 / 426 | 352 / 402 | 2 / 1 | 583.1 / 546.6 | 16,827 | 17,196 | -2.1 % |

Today simulated was within 12.3 % of the measured load time on 7 of 8 batches. TPC-H first10 was
low by 24.1 %: the simulator made 24 reads, against 31 measured. The cap differs on TPC-DS first20
(1 against 2) and all (2 against 1). On TPC-DS all the simulator makes 352 re-reads, against 402.
So the simulator does not copy the fuser's choices read by read.

Section 9 builds a **ladder**: each **rung** adds one remedy to the all batch. A rung's load time is
today's measured load time times the policy's ratio to today simulated. The ratio removes the read
model's bias. The policy's own error on the all batches is -2.1 % to -4.0 %, and the rungs carry
it.

## 3. The projection of chain Q

**Chain Q** is the port of the prototype's optimizer into the engine
([`optimizer-port-design.md`](../tasks/optimizer-port-design.md)). The prototype in
`scripts/exec_model/` prices each query of the corpus at sf1 and `tp1-single`. Its cost goldens,
`scripts/exec_model/testdata/goldens/<bench>/tp1-single.costs.txt`, give per query the bytes of two
runs:

- the **written plan**, the plan as DataFusion writes it;
- **FULL**, the prototype's whole optimizer. Its bytes include the final plan, the probe plans of
  its filters and the runs that a replan stopped.

The variant that chain Q builds costs 1.00 of FULL on TPC-H and 1.001 on TPC-DS
(`optimizer-port-design.md`, section 2). So FULL stands for chain Q.

[`chainq.py`](../artifacts/batch-loading/chainq.py) computes two ratios per query. `r_load` is
FULL's bytes read from storage over the written plan's. `r_exec` is the same ratio over the bytes
of every operator. Each query's unfused sf40 load time is multiplied by `r_load`, and its
execution time by `r_exec`.

This moves ratios of sf1 bytes onto sf40 times, and it assumes time in proportion to bytes. Three
effects are left out. At sf40 a file has more row groups than at sf1, so a filter can cut finer,
and the gain is likely larger than projected. Time does not fall in proportion to bytes for a join
whose output shrinks, so the execution gain is likely smaller than projected. Chain Q cuts bytes,
not the fixed cost per read, `a_file` (section 2.2), so the load gain is likely smaller than
projected.

The fused batch takes the dataset's total ratios. This assumes that a shared read is cut as much
as its readers' own reads. On the TPC-DS all batch, `a_file` is 0.71 of the modelled load time.
If that share stays uncut, today's batch, as if each query ran chain Q's plan, gives 1.15x, not
1.41x (section 9).

Chain Q's **filters in flight** run a join's build side first, then cut the probe side's row
groups. The optimizer-port design refuses that cut on a shared source (`optimizer-port-design.md`,
section 3.3). A read made once for a group is not cut by one query's filter either. On TPC-DS the
load factor comes from those filters, so the load gain of shared and grouped reads is likely
smaller than projected. Section 9 gives the grouping rungs with no cut on a group's reads.

Chain Q keeps fused plans on the written plan (`optimizer-port-design.md`, sections 3.1 and 8).
Today's fuser and the design's stage 1 (section 10) run fused plans, so they get no chain Q gain.
From the design's stage 2, a step is one query. A **pre-run** runs part of a query's plan before
the main run, and its result prunes and orders the main plan (`optimizer-port-design.md`, section
3.1). Chain Q's pre-runs and filters in flight run only through `optimizer::plan_and_run`.

The design's stage 4 runs each step through `optimizer::plan_and_run`, after chain Q's
`gpu-session` and `probe-first` changes. Section 9 says which rungs that reaches.

The figures with chain Q assume batch steps that run chain Q's plans. Until the design's stage 4,
they overstate a batch, which stays at the figures without chain Q.

The table gives the sum over the batch set, unfused, in ms (modelled).

| benchmark | load time | with chain Q | execution time | with chain Q |
|---|--:|--:|--:|--:|
| TPC-H | 5,707 | 5,707 (x1.00) | 1,760 | 1,111 (x0.63) |
| TPC-DS | 24,066 | 16,220 (x0.67) | 14,455 | 6,591 (x0.46) |

On TPC-H chain Q cuts no load time: its filters cut no row group beyond the planner's pruning
(section 7.2). Its gain is the join order: q18 execution x0.09, q21 x0.41, q7 x0.22. On TPC-DS it
cuts both.
The largest savings are q64 (load x0.82, execution x0.39), q4, q11 and q14. Execution falls to
x0.00 on q58, x0.02 on q6 and x0.03 on q80. Two queries get worse on one side: q33's execution
x1.02 and q16's x1.01.

## 4. The uncertainty and the decision rule

Each model leaves something out. The table names what, and how far it can move a conclusion.

| model | what it leaves out | how far it can move a conclusion |
|---|---|---|
| model of one read | whether `a_file` is a cost per call or a cost that grows with the file; per-call scratch | errors of -20 % to +31 % by size class, within 3 % at 10 GB or more; the rungs use ratios to today simulated; the TPC-DS lower bound reads store_sales at 30.7 GB, beyond the largest measured read of 23.3 GB |
| widths | which widths the reads do not fix; the simulator uses the low end | distinct bytes on TPC-DS move within [59.2-62.4] GB; the group count at 62.1 GiB stays one under P low and two under P high |
| simulator | the fuser's exact cap and hold choices; fragmentation; the reader's scratch memory; it evicts single chunks, not a column's cached data as a whole | today simulated is within 12.3 % on 7 of 8 batches, and -2.1 % to -4.0 % on the all batches; the cache result is optimistic with several groups |
| peak | the true peak; P low and P high bracket only the accountant's figure | TPC-DS all: one group or two at 62.1 GiB; a true peak above P high can add a group |
| chain Q | sf1 bytes moved to sf40 times; time in proportion to bytes; the fixed cost per read; fused plans do not get chain Q | TPC-DS execution x0.46 could be larger or smaller; TPC-DS with chain Q and the cache is [3.33-3.53]x, or [3.25-3.39]x if no filter cuts a group's reads; section 11 names the measurement |
| reads that overlap execution | multiprocessors shared by reads and execution | the overlap is a best case, max(load, execution), in section 9 |

**The decision rule.** The design orders its remedies by their evidence. A remedy with a
simulated gain larger than the uncertainty above comes first. A remedy that only a best case
supports comes next, and its own measurement decides how far it goes. A remedy with no simulated
gain comes last, and it starts only when an earlier measurement shows the need.

## 5. How a batch reads today

Paths are from the repository root, and lines are on commit 135cbe82. `core/` stands for
`peacockdb-core/src/`.

### 5.1 The pinned host cache, the read and decimal widening

- The **pinned host cache** holds whole parquet files, compressed, in pinned host memory
  (`cpp/src/peacock/pinned_host_cache.h:4-6`). The benchmark fills it once per batch process before
  the warm-up (`core/prototypes/fuser/benchmark/device.rs:159-168`). A fill or eviction during a
  timed run fails the benchmark (`device.rs:186`, `:215-216`). A read starts from host memory.
- One read is one blocking FFI call (`core/executor/gpu_backend/source.rs:72-118`). The scan sets
  the projected columns and the row groups on cuDF's chunked parquet reader
  (`cpp/src/operators/scan.cpp:135-138`). The chunk limit is 0, so one call reads all
  (`cpp/src/peacock/operators.h:45-47`). The copy, decompression and decode run inside cuDF.
- No predicate reaches the reader (`scan.cpp:135-138`). Only the planner's pruning by row-group
  statistics cuts row groups (`core/planner/translator/scan_mapping/rowgroup_prune.rs:1-21`). This
  is **static pruning**.
- After the read, each DECIMAL32 and DECIMAL64 column is cast to DECIMAL128 (`scan.cpp:160-172`).

### 5.2 Shared reads, the cap, the hold rule and admission order

- Scans of one file in a fused plan become one `SharedSource` read over the union of their columns
  and row groups (`core/prototypes/fuser/fuse.rs:223-234`). A reader takes its columns by a
  projection that copies nothing (`fuse.rs:300-326`).
- The budget is the pool less 10 % (`core/prototypes/fuser/cap.rs:15-17`). The shared reads and
  the buffers are charged first. The cap is then the largest number of roots, largest first, that
  fits, and at least 1 (`cap.rs:19-40`). A batch over budget runs at cap 1.
- A root at or beyond the cap waits (`fuse.rs:361`). The headroom is the budget less what is already
  charged. Within budget, the root takes a buffer if the buffer fits the headroom; over budget, if
  the buffer is smaller than the re-read. Otherwise it re-reads
  (`core/prototypes/fuser/holds.rs:20-62`).
- The scheduler admits roots in list order and never skips ahead
  (`core/executor/driver/scheduler.rs:135-156`).

### 5.3 One host thread, the default stream and `end_plan`

- One host thread runs one node at a time (`core/executor/driver/partitioned.rs:260-301`). No
  stream is created in `cpp/src/`; the timing events record on cuDF's default stream
  (`cpp/src/node_session.cpp:179`, `:195`). So a read never overlaps execution.
- `end_plan` resets the session and frees every device buffer of the plan
  (`cpp/src/gpu_executor.cpp:641-643`). Each timed run opens its own session. Nothing decoded
  outlives a run; only the pinned host cache and the rmm pool stay.

## 6. Where the time goes

### 6.1 Load time against execution time

Run one query at a time, the GPU beat the bar's per-query time on 20 of 22 TPC-H queries, with a
geometric mean of 1.75x. On TPC-DS it won 28 of 79, with a geometric mean of 0.73x; 23 queries were
at 0.5x or below. The median query spent 83 % (TPC-H) and 82 % (TPC-DS) of its time in reads. All
values were measured.

### 6.2 The parts of the load time

The profiles split each read. **Host time** is time inside a read with no device work. The table
has one row per run of the batch set. The shares are of the profiled load time; copy GB/s is the
copied bytes over the copy time. All values were measured.

| run | reads | copy | decompression | decode | other device | host | copied GB | copy GB/s |
|---|--:|--:|--:|--:|--:|--:|--:|--:|
| TPC-H unfused | 87 | 17 % | 49 % | 14 % | 2 % | 20 % | 48.5 | 44 |
| TPC-H fused all | 46 | 19 % | 51 % | 17 % | 2 % | 12 % | 34.9 | 46 |
| TPC-DS unfused | 755 | 12 % | 52 % | 15 % | 1 % | 23 % | 112.6 | 36 |
| TPC-DS fused all | 426 | 14 % | 46 % | 15 % | 1 % | 26 % | 101.1 | 36 |

Decompression takes about half the load time, and the copy a fifth or less.

### 6.3 The fixed cost per read and the small reads

The model of one read (section 2.2) puts 66 % (TPC-H) and 74 % (TPC-DS) of the modelled load time
in `a_file` (modelled). If `a_file` is a cost per call, the number of reads counts more than their
bytes. Section 2.2 says why it can also be a cost that grows with the file.

A **small read** copies less than 10 MB of compressed bytes. On TPC-DS unfused, 495 of 755 reads
were small. They copied 0.55 GB and took 35 % of the load time, a median of 17.5 ms each. Their
decompression ran at 0.07 GB/s, against 17.3 GB/s for the other reads. In the fused all batch, 201
of 426 reads were small and took 22 %. On TPC-H, 25 of 87 unfused reads were small and took 5 %
(all values measured).

### 6.4 Decoded against distinct bytes

The table has one row per benchmark, for the all batch. Bytes are decoded bytes in GB. Reads and
decoded bytes were measured; distinct bytes are modelled (section 2.1).

| benchmark | reads | re-reads | cap | decoded | distinct | decoded / distinct |
|---|--:|--:|--:|--:|--:|--:|
| TPC-H | 46 | 38 | 1 | 118.9 | 42.4 | 2.8x |
| TPC-DS | 426 | 402 | 1 | 546.6 | [59.2-62.4] | [8.8-9.2]x |

By bytes, the re-reads come from the largest files. On TPC-H, lineitem was read 8 times: 98.7 GB
decoded for 32.6 GB distinct, 3.0x. On TPC-DS, store_sales was read 77 times: 376.0 GB for
30.7 GB, 12.2x. By count, small files are read as often: customer and item 44 times each on
TPC-DS. Appendix C has the full table per file.

### 6.5 Whether the distinct bytes fit the pool

The pool is 69 GiB and the budget 62.1 GiB. A batch fits in one group when its distinct bytes
plus its largest peak fit. Values are in GiB. Distinct bytes are modelled; the peaks come from the
measured trees.

| benchmark | distinct | largest P low | distinct + P low | largest P high | distinct + P high |
|---|--:|--:|--:|--:|--:|
| TPC-H | 39.5 | 7.8 (q18) | 47.3 | 20.9 (q18) | 60.3 |
| TPC-DS | [55.1-58.1] | 1.9 (q66) | [56.9-60.0] | 17.0 (q4) | [72.1-75.1] |

TPC-H fits the budget under either peak. TPC-DS fits under P low and not under P high. One query
alone needs at most 37.6 GiB on TPC-H (q9) and 48.2 GiB on TPC-DS (q14), as its reads plus its P
high. That counts its reads twice. The files of the TPC-DS all batch take 15.8 GB, compressed, in
the pinned host cache.

### 6.6 The execution time

The table gives each operator's share of the unfused execution time of the batch set (measured).

| operator | TPC-H | TPC-DS |
|---|--:|--:|
| hash join | 57 % | 71 % |
| aggregate | 28 % | 24 % |
| filter | 13 % | 4 % |

Execution moved 960 GB/s of device memory on TPC-H and 497 GB/s on TPC-DS. That is 29 % and 15 % of
the H100's HBM bandwidth of 3.35 TB/s (published by NVIDIA, Appendix A). On TPC-DS, q64 took
3,740 ms, 26 % of all execution, at 109 GB/s. q6 took 747 ms at 119 GB/s. On TPC-H the largest
share was q21's 18 %.

## 7. The experiments

### 7.1 The batch simulator under byte limits

Each row is one policy for the all batch, as load time in ms (simulated). A cell gives P low and
P high as [low-high] when they differ. Grouping makes one group on TPC-H at 62.1 GiB, and three
under P low or five under P high at 40 GiB. On TPC-DS it makes 3 or 5 groups at 40 GiB and 2 or 3
at 50 GiB. At 62.1 and 69 GiB it makes 1 or 2.

| policy | TPC-H 40 GiB | TPC-H 62.1 GiB | TPC-DS 40 GiB | TPC-DS 50 GiB | TPC-DS 62.1 GiB | TPC-DS 69 GiB |
|---|--:|--:|--:|--:|--:|--:|
| today simulated | 3,869 | 3,554 | 18,430 | 17,306 | 16,827 | 16,638 |
| grouping | [1,117-1,787] | 786 | [1,601-2,573] | [1,266-1,663] | [915-1,455] | [915-1,194] |
| grouping, order and cache, Belady | [910-1,281] | 786 | [1,261-1,746] | [1,009-1,254] | [915-1,214] | [915-974] |
| the same, LRU | [910-1,372] | 786 | [1,262-1,763] | [1,009-1,256] | [915-1,214] | [915-974] |
| one query per step and cache, Belady | [2,200-2,643] | 2,200 | [2,937-4,073] | [2,937-3,034] | 2,937 | 2,937 |
| lower bound | 786 | 786 | 915 | 915 | 915 | 915 |

Five results follow.

- Grouping gives most of the gain. At 62.1 GiB, TPC-H fits in one group, and its load time
  falls from 3,554 to 786 ms, the lower bound. TPC-DS falls from 16,827 to 915 ms under P low, in
  one group, and to 1,455 ms under P high, in two. The cache takes the second case to 1,214 ms.
- The cache matters only with several groups. With one group it does nothing. At 40 GiB it
  saves up to 32 % over grouping alone (TPC-DS under P high, 2,573 to 1,746 ms).
- Belady and LRU differ little here, by at most 7 % (TPC-H at 40 GiB under P high).
- TPC-DS q14 alone does not fit 40 GiB under P high (section 6.5). The simulator gives it a
  group of its own.
- One query per step is 2.8x (TPC-H) and 3.2x (TPC-DS) the lower bound, with the cache. Each
  step reads each file it needs again, so it pays the fixed cost per read each time.

The fixed cost per read is 44 % (TPC-H) and 43 % (TPC-DS) of the lower bound's time. The gain
holds under both forms of the model. Under the one-`a` model, today simulated is 3,531 ms (TPC-H)
and 16,416 ms (TPC-DS), and the lower bound is 866 ms and 1,213 ms.

### 7.2 Date order at sf1

[`date_order.py`](../artifacts/batch-loading/date_order.py) writes the fact tables of the batch
set at sf1 in four variants. In **base**, rows keep the generator's order. In **sorted**, rows are
sorted by date, as `testdata/generate_testdata.sh` sorts them for the sf40 runs. Each order comes
with 122,880 or 3,072 rows per row group. The engine's planner plans each variant, and the
prototype's filters run over each plan.

The table has one row per variant and benchmark. Row groups are fact row groups, summed over the
queries' reads after static pruning. MB are compressed MB read, from the parquet footers, after
static pruning and after the filters (measured).

| variant | TPC-H row groups read, of | TPC-H MB, static | TPC-H MB, filters | TPC-DS row groups read, of | TPC-DS MB, static | TPC-DS MB, filters |
|---|--:|--:|--:|--:|--:|--:|
| base, 122,880 | 1,234 of 1,234 | 1,359 | 1,359 | 3,910 of 3,910 | 2,784 | 2,306 |
| sorted, 122,880 | 840 of 1,234 | 1,088 | 1,088 | 3,910 of 3,910 | 3,091 | 1,598 |
| base, 3,072 | 36,656 of 36,656 | 1,673 | 1,673 | 114,219 of 114,280 | 3,541 | 2,750 |
| sorted, 3,072 | 24,598 of 36,656 | 1,152 | 1,152 | 114,173 of 114,280 | 3,590 | 1,663 |

Three results follow.

- On TPC-H, static pruning needs the date order. It cuts no row group in base. In sorted it
  cuts 12 of 22 queries, and base reads 1.25x (122,880 rows) and 1.45x (3,072 rows) the bytes of
  sorted. The filters cut no more bytes than static pruning.
- On TPC-DS, static pruning cuts almost nothing in either order. The filters need the date
  order. In base, filters cut 35 of 79 queries; in sorted, 60. Base then reads 1.44x
  (122,880 rows) and 1.65x (3,072 rows) the bytes of sorted. Without filters, sorted reads more
  bytes than base, because its files compress less well. Base reads 0.90x the bytes of sorted at
  122,880 rows, and 0.99x at 3,072.
- Smaller row groups read more bytes. On sorted data, row groups of 3,072 rows read 1,152 MB
  against 1,088 MB on TPC-H. On TPC-DS with filters, they read 1,663 MB against 1,598 MB. The finer
  cut does not repay the worse compression at sf1.

The sf40 runs and the chain Q projection read sorted data. So they already include the date
order's gain.

### 7.3 DuckDB in three modes at sf1

[`duckdb_modes.py`](../artifacts/batch-loading/duckdb_modes.py) runs the batch set at sf1 three
ways. Mode a is the bar's method: one CLI process per run, six runs per query, the second-smallest
kept. Mode b is one process that runs the batch in sequence. Mode c is one process with k
connections that take queries from one queue. Modes b and c report the second-smallest of six
rounds, after a warm-up round. The host has 12 hardware threads, and the bar's host has 128 cores.

The table has one row per mode and benchmark. Each value is the mode's batch time over mode a's,
with and without the floors (measured).

| mode | TPC-H, / a | TPC-H, / a without floors | TPC-DS, / a | TPC-DS, / a without floors |
|---|--:|--:|--:|--:|
| b, in sequence | 0.53 | 0.70 | 0.57 | 0.81 |
| c, 2 connections | 0.41 | 0.54 | 0.42 | 0.60 |
| c, 4 connections | 0.39 | 0.52 | 0.36 | 0.52 |
| c, 8 connections | 0.37 | 0.49 | 0.35 | 0.50 |

Mode a took 1,739 ms on TPC-H and 6,452 ms on TPC-DS; its floor was 19 and 25 ms. Modes b and c
gave the same row counts in every round.

The bar stays the sum of per-query warm runs, as in mode a.

At sf1, mode c with 8 connections takes about a third of mode a's time with floors, and half without
them. If a ratio of one half held at sf40 on 128 cores, every bar / total in this report would
halve. TPC-H with chain Q and a load time hidden under execution would then reach 5.83x, not
11.66x (section 9). TPC-DS would need its execution to fall 5.18x after chain Q, not 2.59x (section
9). No measurement at sf40 on 128 cores exists to check this.

## 8. Prior art

Each entry gives what the system did, what that gave and under which conditions, and what carries
over. Where a group of entries shares one conclusion, a "Carries over" paragraph after the list
gives it for each entry of the list. Every number in this section is published. Appendix A gives
each source and the date read. "(vendor's number)" marks a vendor's number on its own product.

### 8.1 Data that crosses PCIe for each query

- Crystal (SIGMOD 2020) compared a GPU that ships each query's columns over PCIe with one that
  keeps them in device memory. On SSB SF20 with one V100, the shipping GPU was 1.4x slower than
  Hyper, bound by PCIe. With the data resident and decoded, it was 25x faster than the paper's CPU
  code. Carries over: a read can never be faster than its compressed bytes over the link.
- Sirius (CIDR 2026) runs DuckDB plans on libcudf with a caching region in device or pinned host
  memory. Every result is a hot run with data in device memory: TPC-H SF100 on a GH200 was 8.3x
  DuckDB at equal rental cost. Its repository adds `pin_table`, which keeps a table's columns in GPU
  memory or in host memory, compressed by default. Carries over: tables pinned in device memory on
  request, and a tier in pinned host memory.
- HeavyDB keeps memory levels disk, CPU and GPU. A GPU miss fetches through the CPU buffer pool,
  and the GPU caches the queried columns. When the data exceeds GPU memory, the query retries on
  the CPU. Its pages give no GPU-against-CPU numbers. Carries over: keep columns that are only
  projected out of the device cache.
- Kinetica keeps tiers from VRAM to cold storage. GPU work needs its data in the VRAM tier.
  Eviction goes by a priority from 1 to 10, then least recent use. Its pages give no numbers.
  Carries over: a priority with watermarks as an eviction frame.
- BlazingSQL passed batches between kernels through a GPU, CPU and disk queue. It holds
  intermediates within a query, not base columns across queries, and its README gives no numbers.
  Carries over: nothing beyond Theseus.
- Theseus, the successor of BlazingSQL, runs a pre-loading executor beside the compute executor.
  It reads the byte ranges of queued scans ahead of time, so the compute task only decompresses and
  decodes. Two kinds of pre-loading cut run time by a further 20 % and 19 % on TPC-H SF10k
  (vendor's number). These were cold reads from S3 on L4 GPUs. Carries over: a reader that reads
  ahead of a known queue.
- NVIDIA GQE keeps tables in CPU memory and overlaps four phases: host scheduling, copy,
  decompression and query kernels. On one B200 over NVLink-C2C, TPC-H SF1000 ran 7.5x faster than
  DuckDB 1.4.1 on an EPYC 9755, hot, tuned per query (vendor's number). The Blackwell decompression
  engine decompresses LZ4 without SMs. Carries over: the four-phase overlap and batched copies. The
  link and the decompression engine do not exist on an H100 over PCIe.
- spark-rapids reads the parquet files of each query through host buffers. Its COALESCING reader
  copies a task's files into one host buffer before one transfer. Its MULTITHREADED reader keeps
  reading while the GPU computes. Its overview gives 8.4x and 11.0x on NDS 3 TB against Spark, on
  different hardware and software stacks (vendor's number). AWS gives up to 3.7x on TPC-DS 3 TB on
  EMR, with parquet on S3 (vendor's number). Carries over: coalesce small reads into one buffer.
- Velox's cuDF backend replaces Velox operators with cuDF ones. It can serve parquet bytes from
  Velox's host cache, with a background preload of the next column chunks. Its blog gives 21 of 22
  TPC-H queries at SF1000 from parquet sources, on one node, with a hot cache (vendor's number).
  Presto C++ took 1,246 s, an RTX PRO 6000 133.8 s and a GH200 99.9 s: about 9.3x and 12.5x,
  computed from those times. Carries over: a host cache of raw bytes with a preload. That is the
  engine today with a preload added.
- ZipFlow (arXiv 2026) ships data over PCIe for each query, against DuckDB. Compressed columns sit
  in pinned host memory, and an A100 over PCIe Gen4 copies and decompresses them per query. It was
  3.14x DuckDB on TPC-H SF100, with execution times added from another system's measurements, not
  run end to end.

Appendix A has a table of these GPU-against-CPU results, with the data's location in each. Results
above 7x with data that is not resident in device memory exist: spark-rapids and Velox. They
compare with Spark or Presto C++ on other hardware, not with DuckDB. Against DuckDB, results above
7x keep the data in device memory (Sirius) or ship it over NVLink-C2C with hardware decompression
(GQE). Against DuckDB with data shipped over PCIe for each query, ZipFlow gave 3.14x.

### 8.2 Concurrent queries that read the same data

- QPipe (SIGMOD 2005) attaches a late query to an operator already running and makes scans
  circular. With TPC-H on disk it saved up to 63 % of I/O and gave 2x a commercial system's
  throughput, with queries that overlap in time.
- Crescando (VLDB 2009) runs one scan cursor over memory for hundreds of queries at once, by
  indexing their predicates. On one table, it sustained about 2,000 queries per second under a
  skewed workload (Zipf s=2), and about 50 under a uniform one.
- CJOIN (VLDB 2009) runs one star-join pipeline for all queries: shared dimension hash tables and
  a bit-vector per row of the queries that want it. It won from 32 concurrent queries, up to an
  order of magnitude at 256, on SSB with the fact table on disk.
- DataPath (SIGMOD 2010) pushes chunks to all queries that need them and reads a column of a chunk
  only if a query still needs it. Three concurrent workloads took as little as 43 % of their
  serial time on TPC-H 1 TB. The slowest of them shared a join whose large hash table took memory
  bandwidth for a long time: chunks were dropped, and throughput fell.
- SharedDB (VLDB 2012) compiles a known set of statements into one global plan and runs each batch
  through it, with a query id per tuple. It gave 2x a commercial system's throughput on TPC-W. It
  lost on light work of mostly point queries, where batching cost more than it saved.
- Cooperative scans in MonetDB/X100 (VLDB 2007) let an active buffer manager choose the next chunk
  by how many starved queries need it. The relevance policy cut stream time from 283.72 s (LRU) to
  99.55 s on TPC-H SF10 from disk.
- Predictive buffer management (VLDB 2012) keeps scan order and evicts the page needed furthest in
  the future, estimated from each scan's speed. It matched cooperative scans with a buffer of 40 %
  of the data or more. All policy differences disappeared once the system was CPU-bound.
- Psaroudakis et al. (VLDB 2013) measured both designs in one engine. With shared page lists,
  shared scans were the same or better at every concurrency. Shared joins lost at 8 queries and won
  at 256. The causes were admission cost, larger union hash tables and thread synchronization.
- Multi-query optimization chooses plans so that a batch shares work. Sellis (TODS 1988) picks one
  plan per query to share temporary results. It reports 20-50 % lower I/O and CPU time, in a
  simulation on INGRES.
- Roy et al. (SIGMOD 2000) greedily materialize the node that lowers the batch's cost most. That
  gave up to 56 % lower estimated cost on TPC-D.
- Zhou et al. (SIGMOD 2007) build one covering subexpression with the OR of its consumers'
  predicates. A batch of 3 TPC-H queries fell from 165.54 s to 55.64 s.
- MRShare (VLDB 2010) groups MapReduce jobs to share a scan. One group of all jobs was 6 % slower.
  Grouping by its cost model cut up to 25 %.

Carries over, for each entry above: always share reads, and share subtrees only with many
overlapping queries. A group's gain cannot exceed its load share, and a large group costs memory.
The batch here is known before it runs, so next use is exact, not estimated.

### 8.3 A cache for a known order of work

- Furthest-next-use eviction is called Belady's. It maximizes hits when the whole request order is
  known and all items have one size. With items of different sizes, the optimum is NP-hard, and
  furthest next use has no guarantee (Berger et al., SIGMETRICS 2018). Chunks here differ in size,
  so it is a heuristic.
- Agrawal et al. (PVLDB 2008) scan each file once for all its queued jobs. In simulation,
  shortest-job-first did poorly when jobs could share a scan.
- QShuffler (technical report, 2010) ordered a known batch of 60 TPC-H queries on DB2. The batch
  took 1.78 h, against 7.43 h first-come-first-served.
- Breß et al. (SIGMOD 2016) showed cache thrashing on a GPU co-processor. The columns of
  interleaved queries did not fit the GPU cache, and run time grew by a factor of 24. LRU evicted
  the column that the next query needed. Placement by data and a cap on operators in flight cut
  transfers 48x on SSB.

Carries over, for each entry above: eviction by next use, with a plan that knows the order, and a
cap on what runs at once.

### 8.4 Transfer and compute that overlap on one device

- The CUDA guides state that a copy overlaps a kernel only from pinned memory and in non-default
  streams. Work on the legacy default stream waits for all other work. The overlap bounds the total
  at the longer of load and execution, never below it.
- Decompression and decode are kernels on the H100, so they share SMs with the query's kernels.
  CUDA green contexts can give a set of SMs to each side, in units of 8 SMs on compute capability
  9.0. They came first in the CUDA driver API. The CUDA runtime has them from CUDA 13.1. No
  published measurement of this contention for a database read was found.
- Lutz et al. (SIGMOD 2020) found transfers over PCIe 3.0 bound a streamed join, which did not beat
  the CPU. Data within GPU memory was still 6.5x faster than streaming over NVLink 2.0.
- MultiQx-GPU (PVLDB 2014) ran several queries on one GPU with admission by memory demand. One
  query alone used the copy unit 24 % and compute 8 % of the time; co-runs gained 39 %
  throughput. Without coordination, four concurrent queries fell to a quarter of the best
  throughput.

Carries over, for each entry above: reads on their own stream and thread, with a memory admission
rule. The gain is at most the shorter of load and execution.

### 8.5 The read path

- Luo et al. (DaMoN 2026) rewrote TPC-H lineitem parquet for cuDF on one A100 from NVMe. Going
  from one page per column chunk to 100 pages, then to 10M-row row groups, raised the decode rate
  from 1 to 45 GiB/s. The choice of encoding per chunk raised it to 117 GiB/s.
- cuDF sorts the compressed pages of one read call. Then it decompresses them in one nvCOMP
  batched call. nvCOMP's guide says batching greatly improves performance against separate calls.
  So many small reads mean many small batches.
- No published per-call cost of a cuDF parquet read from host memory was found. spark-rapids
  states: "loading many small files individually has high overhead". It coalesces them.
- Zeng et al. (PVLDB 2023) found parquet's integer decoding partly serial on a GPU, which bounds
  decode speed.

Carries over, for each entry above: fewer, larger reads, and a parquet layout with many pages per
chunk. Both belong to the storage-format work.

## 9. What each remedy gives

The ladder adds one remedy per rung to the all batch (section 2.3). A simulated rung's load time
is today's measured load time times the simulator's ratio at 62.1 GiB. A range is [P low-P high].
Order has no effect without the cache, so the rung "grouping and order" equals grouping in section
7.1.

Two rungs are not simulated. **Prefetch** reads the next step while the current step runs.
Its rung is the best case max(load, execution), with full overlap.

**Residency** starts the batch with its columns already in the cache, so its load time is 0. The
**full-cache time** is a batch's time from that state. The **empty-cache time** starts with no
column in the cache and with the pinned host cache full; the rungs above residency give it. Two
rungs assume faster execution; they are assumptions. The device's limit moves the unfused
execution's HBM traffic, 1,689 GB and 7,185 GB, at 3.35 TB/s. Times are in ms.

| rung | TPC-H total | TPC-H bar / total | TPC-DS total | TPC-DS bar / total |
|---|--:|--:|--:|--:|
| unfused (measured) | 7,467 | 1.79x | 38,521 | 0.66x |
| shared reads, today (measured) | 5,524 | 2.43x | 31,726 | 0.81x |
| + grouping and order (simulated) | 2,639 | 5.08x | [15,465-16,017] | [1.60-1.66]x |
| + the cache (simulated) | 2,639 | 5.08x | [15,465-15,771] | [1.62-1.66]x |
| + prefetch (best case) | 1,821 | 7.36x | 14,530 | 1.76x |
| + residency, full-cache time | 1,821 | 7.36x | 14,530 | 1.76x |
| + execution 1.5x faster (assumed) | 1,214 | 11.04x | 9,687 | 2.64x |
| + execution 2x faster (assumed) | 910 | 14.72x | 7,265 | 3.52x |
| the device's limit (modelled) | 504 | 26.57x | 2,145 | 11.94x |

With chain Q, its execution factor multiplies each rung's execution time (modelled). Each load
time takes two forms. One cuts all of it by the load factor. The other leaves the rung's `a_file`
share uncut (section 3): 0.71 today, and [0.43-0.51] with grouping on TPC-DS.

The rungs from the cache on assume batch steps that run chain Q's plans: the design's stage 4
(section 3). Today's rung and the grouping rung run fused plans, which get no chain Q. Their rows
below are as if each query ran chain Q's plan, and the design does not reach them.

On TPC-H the load factor is 1.00, so the two forms are equal. On TPC-DS a range here spans both
forms and both peaks. The low total and the high bar / total cut `a_file`, under P low. The high
total and the low bar / total leave `a_file` uncut, under P high. The rungs from prefetch on do not
depend on the form.

| rung, with chain Q | TPC-H total | TPC-H bar / total | TPC-DS total | TPC-DS bar / total |
|---|--:|--:|--:|--:|
| shared reads, today (not reached) | 4,853 | 2.76x | [18,216-22,223] | [1.15-1.41]x |
| + grouping and order (not reached) | 1,968 | 6.81x | [7,256-7,876] | [3.25-3.53]x |
| + the cache | 1,968 | 6.81x | [7,256-7,693] | [3.33-3.53]x |
| + prefetch (best case) | 1,150 | 11.66x | 6,626 | 3.86x |
| + residency, full-cache time | 1,150 | 11.66x | 6,626 | 3.86x |
| + execution 1.5x faster (assumed) | 766 | 17.49x | 4,417 | 5.80x |
| + execution 2x faster (assumed) | 575 | 23.31x | 3,313 | 7.73x |
| the device's limit (modelled) | 318 | 42.09x | 978 | 26.18x |

On TPC-H, chain Q with grouping and a load time hidden under execution passes the target. That is
11.66x (modelled), and it rests on the best case of prefetch or on residency. Without either, chain
Q and the cache reach 6.81x. On TPC-DS with chain Q, the cache gives [3.33-3.53]x and prefetch
3.86x. The rest must come from execution. With no load time, the execution time must fall
2.59x after chain Q: from 6,626 ms to the target's 2,560 ms.

If no filter cuts a group's reads (section 3), the TPC-DS cache rung with chain Q falls to
[3.25-3.39]x. The rungs from prefetch on do not change.

## 10. The approach

The design, [`designs/batch-loading.md`](../designs/batch-loading.md), has four parts.

The **batch planner** splits and orders a batch into steps. The column cache keeps chunks between
steps, and its **host tier** keeps some of them in pinned host memory. The **load manager** runs the
reads on their own thread. The **batch report** gives the measurements of each batch. The design
builds them in **stages**, one after the other. Each choice below traces to the sections above.

- Grouping comes before the cache. Grouping alone reaches the lower bound at 62.1 GiB on TPC-H,
  and on TPC-DS under P low (section 7.1). The cache adds only when a batch needs several groups:
  from 1,455 to 1,214 ms on TPC-DS under P high.
- A group is a set of resident data, not a fused plan. The steps run one query at a time over
  chunks that the group's reads left in the cache. A fused plan frees all its reads at `end_plan`,
  so nothing carries to the next group (section 5.3). Its cap and hold rule make today's re-reads
  (section 5.2). Chunks in the cache need no hold rule: a reader takes a slice.
- The design's first stage still runs each group as one fused plan, because that needs no C++. It
  changes the fuser so that a group keeps each shared read until its last reader ends. Its second
  stage moves the group to the cache.
- Eviction goes by next use. The batch planner knows the order of steps, so next use is exact
  (section 8.3). LRU was within 7 % in the simulator. But LRU loses in the thrashing case of Breß
  et al.
- Reads run on their own thread and stream. On the default stream no read can overlap execution
  (sections 5.3 and 8.4). The gain is at most the shorter of the two. So prefetch comes after
  grouping makes the load time short, and its measurement decides how far it goes.
- Grouping comes before pipelining. [`query-batching.md`](query-batching.md) estimates that a
  loader beside the executor saves 11.1 s on the TPC-DS all batch, with no memory term. Grouping
  removes most of the reads that such a loader would hide. After grouping, prefetch can hide at
  most [935-1,241] ms (section 9).
- The host tier keeps only the chunks of small reads. On TPC-DS unfused, small reads took a median
  of 17.5 ms each for little data; on TPC-H, 1.3 ms (section 6.3). A decoded chunk in pinned host
  memory skips the reader call, decompression and decode. A large chunk is better left compressed:
  its copy would grow by its decode ratio. The host tier comes last: no simulation shows its gain
  after grouping.
- The storage-format work takes the fixed cost per read. In the lower bound, `a_file` is 44 %
  (TPC-H) and 43 % (TPC-DS) of the load time (section 7.1, modelled). Page count, row-group size
  and codec are file settings (section 8.5), outside this design.

Rejected alternatives, with the reason:

- *One query per step with a cache, no grouping*: 2.8-3.2x the lower bound (section 7.1).
- *A larger cap within today's fused plan*: the cap rule charges the shared reads first. It gave
  cap 1 on both all batches (sections 5.2 and 6.4). The budget, not the cap, limits the plan.
- *Shared subtrees across queries*: [`query-batching.md`](query-batching.md) estimates that a merge
  saves 0 ms (TPC-H) and 92.8 ms (TPC-DS). Shared joins lost at 8 queries and won only at 256
  (section 8.2).
- *Decoded data in pinned host memory for all files*: the copy is a fifth or less of today's load
  time. TPC-DS's distinct bytes are about four times the compressed 15.8 GB of its files (sections
  6.2 and 6.5).

## 11. What is not known

Each item names the measurement that settles it.

- A query's peak memory decides one group or two on TPC-DS at 62.1 GiB (section 7.1). Measure the
  pool's high-water mark per query, beside the accountant's peak, on the H100.
- The overlap that shared multiprocessors leave is not known, so prefetch's gain is a best case
  (section 9). Run a read on a second stream beside a join, and measure both times. Green contexts
  can split the SMs (section 8.4). The results ran on CUDA 12.2, which is older than the runtime
  API for them.
- Pool fragmentation and the reader's scratch memory are not in the simulator. Record the pool's
  largest free block and the reader's scratch per read in the batch report.
- sf100 has no trees. If bytes grow with the scale factor, distinct bytes at sf100 are 2.5 times
  sf40's (modelled). Then neither benchmark fits one group in 69 GiB. Run the simulator on sf100
  trees once they exist.
- Chain Q has no sf40 measurement. The projection moves sf1 bytes to sf40 times (section 3).
  Once `probe-first` fills `plan_and_run`, run each query of the batch set alone at sf40 through
  it. Compare its load and execution times with the projection.
- Batch steps run written plans until the design's stage 4 (section 3). In stage 4, measure the
  all batch with chain Q's filters in flight, and the bytes of each group's reads.

## Verdict

The load time of a fused batch is mostly re-reads. Its reads decode 2.8x the distinct bytes on
TPC-H and [8.8-9.2]x on TPC-DS (modelled from measured bytes). Grouping the batch reads each
column once. That removes most of the load time: 3,554 to 786 ms on TPC-H, and 16,827 to
[915-1,455] ms on TPC-DS (simulated).

Without chain Q, the load remedies give TPC-H 7.36x and TPC-DS 1.76x (modelled, best case). With
chain Q and a load time hidden under execution, TPC-H reaches 11.66x (modelled, best case). TPC-DS
reaches 3.86x (modelled, best case), and its execution must then fall 2.59x.

The figures with chain Q need batch steps that run chain Q's plans, the design's stage 4 (section
3). They hold against the bar in mode a. If the sf1 ratio of mode c held at sf40, TPC-H would reach
5.83x (section 7.3). The design builds grouping first, then the cache, then reads on their own
thread.

## Appendix A. Sources

Every source was read on 2026-12-13.

- Crystal: Shanbhag, Madden, Yu, SIGMOD 2020, <https://arxiv.org/abs/2003.01178>.
- Sirius: Yogatama, Yang et al., CIDR 2026, <https://www.vldb.org/cidrdb/papers/2026/p12-yogatama.pdf>;
  repository <https://github.com/sirius-db/sirius> at b081b8fc.
- HeavyDB: <https://docs.nvidia.com/heavyai/installation-and-configuration/system-requirements/hardware>;
  <https://docs.nvidia.com/heavyai/installation-and-configuration/config-parameters/configuration-parameters-for-heavydb.md>;
  <https://github.com/heavyai/heavydb/blob/master/docs/source/runtime/index.rst>.
- Kinetica: <https://docs.kinetica.com/7.2/rm/concepts/>.
- BlazingSQL: <https://github.com/BlazingDB/blazingsql>.
- Theseus: Aramburú et al., arXiv 2025, <https://arxiv.org/abs/2508.05029>.
- NVIDIA GQE: NVIDIA blog, 2026-06-30,
  <https://developer.nvidia.com/blog/designing-gpu-accelerated-query-engines-with-nvidia-gqe/>.
- spark-rapids: <https://github.com/NVIDIA/cudf-spark/blob/main/docs/additional-functionality/advanced_configs.md>;
  <https://docs.nvidia.com/cudf-spark/latest/overview.html>; AWS,
  <https://aws.amazon.com/blogs/big-data/gpu-accelerated-apache-spark-with-amazon-emr-and-nvidia-rtx-pro-4500-on-amazon-ec2-g7-instances-runs-up-to-3-7x-faster/>.
- Velox cuDF: <https://github.com/facebookincubator/velox/tree/main/velox/experimental/cudf>;
  <https://developer.nvidia.com/blog/accelerating-large-scale-data-analytics-with-gpu-native-velox-and-nvidia-cudf>.
- ZipFlow: Yeo et al., <https://arxiv.org/abs/2602.08190>.
- QPipe: <https://www.pdl.cmu.edu/ftp/Database/qpipe.pdf>.
- Crescando: <http://www.vldb.org/pvldb/vol2/vldb09-323.pdf>.
- CJOIN: <https://vldb.org/pvldb/vol2/vldb09-553.pdf>.
- DataPath: <https://faculty.ucmerced.edu/frusu/Papers/Contribution/2010-sigmod-datapath.pdf>.
- SharedDB: <https://arxiv.org/abs/1203.0056>.
- Cooperative scans: <https://ir.cwi.nl/pub/12225/12225B.pdf>.
- Predictive buffer management: <https://arxiv.org/abs/1208.4170>.
- Psaroudakis et al.: <https://www.vldb.org/pvldb/vol6/p637-psaroudakis.pdf>.
- Sellis: <https://cs-people.bu.edu/mathan/reading-groups/papers-classics/mqo.pdf>.
- Roy et al.: <https://arxiv.org/abs/cs/9910021>.
- Zhou et al.: <https://tud.qucosa.de/id/qucosa%3A80849>.
- MRShare: <https://vldb.org/pvldb/vol3/R44.pdf>.
- Furthest next use: Van Roy, <https://web.stanford.edu/~bvr/pubs/paging.pdf>; Berger et al.,
  <https://arxiv.org/abs/1711.03709>. Belady's 1966 paper did not open, and no claim rests on it.
- Agrawal, Kifer, Olston: <https://vldb.org/pvldb/vol1/1453960.pdf>.
- QShuffler: <https://cs.uwaterloo.ca/research/tr/2010/CS-2010-22.pdf>.
- Breß, Funke, Teubner: SIGMOD 2016, DOI 10.1145/2882903.2882936; copy read at
  <https://readingxtra.github.io/docs/db_GPU/BrebSIGMOD2016.pdf>.
- NVIDIA H100: <https://www.nvidia.com/en-us/data-center/h100/>, the HBM bandwidth of the 80 GB
  model.
- CUDA guides: <https://docs.nvidia.com/cuda/cuda-c-best-practices-guide/index.html>;
  <https://docs.nvidia.com/cuda/cuda-programming-guide/04-special-topics/green-contexts.html>.
- Lutz et al.: SIGMOD 2020, DOI 10.1145/3318464.3389705; copy read at
  <https://users.cs.utah.edu/~pandey/courses/cs6530/fall24/papers/GPU/3318464.3389705.pdf>.
- MultiQx-GPU: <https://www.vldb.org/pvldb/vol7/p1011-wang.pdf>.
- Luo et al.: <https://arxiv.org/abs/2602.17335>.
- Zeng et al.: <https://arxiv.org/abs/2304.05028>.
- cuDF decompression: <https://github.com/rapidsai/cudf/blob/main/cpp/src/io/comp/decompression.cpp>.
- nvCOMP: <https://docs.nvidia.com/cuda/nvcomp/samples/lowlevel_c_quickstart.html>.

Published GPU-against-CPU results, one row per result, with the data's location at query time.

| system | benchmark | GPU | CPU side | speedup | data at query time |
|---|---|---|---|--:|---|
| Crystal | SSB SF20 | V100 | own CPU code, 8 cores | 25x | device memory, decoded |
| Crystal | SSB SF20 | V100 over PCIe | Hyper | 1.4x slower | host memory, shipped each query |
| Sirius | TPC-H SF100 | GH200 | DuckDB, equal cost | 8.3x | device memory, hot |
| NVIDIA GQE (vendor) | TPC-H SF1000 | B200, NVLink-C2C | DuckDB 1.4.1, EPYC 9755 | 7.5x | host memory, compressed, shipped each query |
| ZipFlow | TPC-H SF100 | A100, PCIe Gen4 | DuckDB 1.4.1, 64 threads | 3.14x | pinned host memory, compressed, shipped each query |
| spark-rapids (vendor) | NDS 3 TB, 8 nodes | RTX PRO 4500, g7.4xlarge | Spark 3.5.6 on m7gd and m9gd, separate runs | 8.4x, 11.0x | parquet, read each query |
| spark-rapids on EMR (vendor, AWS) | TPC-DS 3 TB, 8 nodes | RTX PRO 4500, g7.4xlarge | Spark on EMR, CPU instances | up to 3.7x | parquet on S3, read each query |
| Velox cuDF (vendor) | TPC-H SF1000, 21 of 22 queries, one node | RTX PRO 6000, GH200 | Presto C++ | about 9.3x, 12.5x | parquet, hot cache |

## Appendix B. Versions and runs

- Commit 135cbe82. The sf40 results: device NVIDIA H100 80GB HBM3, driver 580.173.02,
  CUDA 12.2, cuDF 25.02.02; DuckDB 1.5.4 on 128 cores (from the result files' trailers).
- The scripts ran in the build image's `/opt/venv`: Python 3.13, DuckDB 1.5.4, pandas 3.0.6,
  pyarrow 25.0.1, numpy 2.5.4. The sf1 experiments ran on a CPU host; their host is in their
  output files.

## Appendix C. Full tables

- Per query times: [`out/times.txt`](../artifacts/batch-loading/out/times.txt).
- Per file fixed costs and residuals:
  [`out/read_model.txt`](../artifacts/batch-loading/out/read_model.txt).
- Reads, decoded and distinct bytes per file:
  [`out/reuse.txt`](../artifacts/batch-loading/out/reuse.txt).
- Every batch, byte limit and peak in the simulator:
  [`out/simulator.txt`](../artifacts/batch-loading/out/simulator.txt).
- Chain Q per query: [`out/chainq.txt`](../artifacts/batch-loading/out/chainq.txt).
- The ladder: [`out/ladder.txt`](../artifacts/batch-loading/out/ladder.txt).
- The outlier queries: [`out/execution.txt`](../artifacts/batch-loading/out/execution.txt).
- Date order per variant: [`out/date_order.txt`](../artifacts/batch-loading/out/date_order.txt).
- DuckDB modes: [`out/duckdb_modes.txt`](../artifacts/batch-loading/out/duckdb_modes.txt).

## Appendix D. Glossary

- **all batch**, **bar**, **bar without floors**, **batch set**, **execution time**, **floor**,
  **fused batch**, **load time**, **read**, **root**, **shared read**, **target**, **total**:
  section 1.
- **chunk**, **decoded bytes**, **distinct bytes**, **working set**, **[low-high]**: section 2.1.
- **a**, **a_file**, **b**: section 2.2.
- **Belady**, **budget**, **byte limit**, **cap**, **cap rule**, **column cache**, **grouping**,
  **hold rule**, **ladder**, **lower bound**, **LRU**, **one query per step**, **P high**,
  **P low**, **peak**, **re-read**, **rung**, **step**, **today simulated**: section 2.3.
- **chain Q**, **filters in flight**, **FULL**, **pre-run**, **r_exec**, **r_load**, **written
  plan**: section 3.
- **the decision rule**: section 4.
- **pinned host cache**, **static pruning**: section 5.1.
- **host time**: section 6.2.
- **small read**: section 6.3.
- **base**, **sorted**: section 7.2.
- **empty-cache time**, **full-cache time**, **prefetch**, **residency**: section 9.
- **batch planner**, **batch report**, **host tier**, **load manager**, **stages**: section 10; in
  full, the design, [`designs/batch-loading.md`](../designs/batch-loading.md).
