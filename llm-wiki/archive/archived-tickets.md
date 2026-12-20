# peacockdb archived tickets

Tickets that are finished or that the tree outgrew. Numbers stay permanent and are never
reused, so a commit message or comment naming an old ticket still resolves — here.
`llm-wiki/tickets.md` holds only open work.

Three closing markers, and they say different things: **Done** is fixed, **Stale** is
overtaken by the tree, and **Obsolete** is a capability or a question deliberately dropped —
which a later reader needs to tell from an oversight. Stale and obsolete share a section.

**Numbers spent without a ticket.** A number withdrawn before it described anything real is
recorded here and nowhere else, so the counter never walks back over it:

- **#165** — filed and withdrawn 2026-08-20. It reported a dead widget link — `cost-registry.csv`
  naming #115 after #115 was archived — and there was no such link: the widget already follows a
  number to the file holding its anchor, with #115 as that test's own case. What was wrong was
  the note below, which predated that code and now says what holds. Named by commit 7b98a99.
- **#156** — filed and withdrawn 2026-08-19. It called the exec-model prototype's row-group
  chunking a defect against the engine; the prototype is a model, not a specification, so
  diverging from it where it is wrong is the outcome rather than a drift to reconcile
  (`scripts/exec_model/README.md`). Named by commit 4c89d91.

Archiving or moving a ticket the registry names is safe: the cost widget resolves a number to
whichever ticket file holds its `<a id="tNN">` anchor — `tickets.md`, any `tickets/*.md` or this
archive (`TicketIndex::load` in `cost-report/src/main.rs`). It refuses to render a link for a
number in none of them, failing the report rather than emitting one that goes nowhere.

## Done

<a id="t16"></a>
### #16 (runtime filters) Dynamic / runtime filters: build-side keys → probe-side scan
Star-schema fact scans read 100% of rows while the joined dimension is filtered to ~30%. Build
an IN-set / min-max (later Bloom) at build completion and feed the probe-side GpuScan.

Applies to 76/99 TPC-DS queries; validate on q3/q19/q33. Best after #19. **Design it as the
groundwork for CTEs, not a join-to-scan special case.** A dynamic filter is the first thing here
whose producer has two consumers: the build side feeds the join, and it also feeds a replanning
consumer that turns those keys into a predicate on a scan below. That is a diamond, and every
plan model here is a tree. What serves it — a fork handing one batch stream to N consumers, plus
a consumer that plans rather than executes — is what a materialized CTE needs ([#101](../tickets/optimizer.md#t101))
and what [#147](../tickets/optimizer.md#t147) calls refinement in flight. Do it after the streamed lanes, which
suit the shape: a `TableResult` shares its columns ([#145](#t145)),
so a tee costs nothing on the device, the
accountant already models a fork's residency as the slowest consumer's backlog, and a consumer
blocking its producer is the join hold, one rule already mutation-tested. A diamond in the plan
is then routing rather than scheduling.

**Done** by [`filters-on`](../tasks/filters-on.md), as a join-to-scan special case, by the
decision of [`optimizer-port-design.md`](../tasks/optimizer-port-design.md) (section 13). At a
`BuildDone`, the range and up to 50 values of the build's keys prune the row groups of a load on the
probe side. These conditions hold for each pruned load:
- the build holds a filter or a join, and the planner's null-key filter does not count;
- the join's probe key comes unchanged from a column of the load;
- the load's plan has two or more row groups, and they are ordered on that column;
- the load has not started.

The rest of the conditions are in [`filters.md`](../tasks/filters.md) ("The candidates"). The rule
builds no tee and no diamond; [#101](../tickets/optimizer.md#t101) keeps the tee. Stage F is the
prototype's run of the written plan with filters in flight and no other rule
(`scripts/exec_model/testdata/reference/tpcds/F/`). Of the three validation queries, it prunes in
tpcds q19 and q33 at all five modes. q3 fires one filter and prunes nothing. The `opt` variant
turns the rule on; production and the CLI keep it off.

<a id="t306"></a>
### #306 (no_sort ties by position) a `no_sort` comparison pairs rows by position, so tied rows in another order fail
`same_sequence` in `test_support/duckdb_oracle.rs` compares a `no_sort` line row by row, with no
tie rule, so two engines that order tied rows differently both fail, though each is right.

Found at sf40, H100, tp1_single (sf40-baseline). Both sides hold the same rows; only rows tied on
every `ORDER BY` key swap (rows counted from 1):

- tpcds q18 (`… LIMIT 100`): the `AAAAAAAAAACJAAAA` pair at 24/25 and the `AAAAAAAAAAHHAAAA`
  pair at 61/62, each a rollup group whose other keys are null.
- tpcds q73 (`ORDER BY cnt DESC, c_last_name`): the Hamilton pair at 16/17 (Nicholas, Harry) and
  the Jones pair at 22/23 (Cynthia, Robert). Sirius's q73 (sirius-bench) swaps the Jones pair and
  rows 51/52, two with a null `c_last_name` at cnt 5.

Both are `wrong #306` in the H100's `cases.csv`, and q73 in Sirius's `sirius.tsv`, until the oracle
accepts a permutation of tied rows. The fix needs the sort keys, which the oracle does not hold.

**Done** by [`opt-identity`](../tasks/opt-identity.md). The positional comparators, DuckDB's and
the device's, take the query's `ORDER BY` keys, read off DataFusion's plan at one partition and
mapped through the projections to output columns, and hold the key sequence row by row and the
rows tied on it as a multiset, NULL keys tying; the run at a sort's `fetch` cut is held by its keys
and count. Re-judged from the committed answers, every `#306` row meets DuckDB and is `ok`:
tpcds q18 and q73 in the H100's `cases.csv`, and q73 in Sirius's `sirius.tsv`.

<a id="t323"></a>
### #323 (missing NULL count) parquet 54.2.1 reads a missing NULL count as zero

parquet 54.2.1 turns a column chunk's missing thrift `null_count` into `Some(0)`
(`parquet-54.2.1/src/file/statistics.rs:128-142`), and two readers trust it.
`planner/parquet_nulls.rs::nulls_possible` decides the `NOT IN` rewrite
([#80](#t80)) and an `IN` refusal ([#250](../tickets/joins.md#t250)): over such
a file a `NOT IN` whose subquery column holds a NULL would be rewritten to an anti join and answer
rows where SQL answers none. `translator/scan_mapping/rowgroup_prune.rs` prunes `c IS NULL` by the
same count and would drop the row groups that hold the NULLs; DataFusion's `ParquetExec`, the cpu
oracle, prunes alike.

Read, not reproduced on corpus data: every file the corpus reads records its NULL counts. DataFusion
56's upgrade guide notes the same parquet change.

The fix (`df-guards`): the footer's thrift `null_count` is read directly, and a chunk without one
counts as possibly NULL. An upstream check tells, on each upgrade, whether parquet still reports
`Some(0)`.

**Corpus queries:** none; a crafted file in the planner tests.

**Done** by [`df-guards`](../tasks/df-guards.md). `planner/parquet_nulls.rs::read_footer` reads a
file's footer once and decodes it twice, parquet's way and as thrift; a chunk whose thrift records
no `null_count` is possibly NULL, and a null entry in the pruning's `null_counts`. A third reader
the ticket missed, DataFusion's file statistics, took the zero as exact and folded `count(c)` into
the row count; `read_table` lists every table through `planner::NullCountParquet`, whose
`infer_stats` leaves such a column's count absent. Over a file written at test time, a `NOT IN`
meeting such a NULL answers no rows and `c IS NULL` every NULL row, at one and four lanes, and
`count(k)` skips its NULLs (the engine's answer at one lane only: four refuse the unfolded
aggregate on [#267](../tickets/complete-coverage.md#t267)). The cpu oracle's own `ParquetExec`
pruning still drops the NULL row groups over such a file
(`translator/scan_mapping/rowgroup_prune.rs`, `RowGroupPruningStatistics`). A red
`parquet_54_reads_a_missing_null_count_as_zero` on an upgrade says only that parquet's own
statistics no longer report the zero, so `nulls_possible` may trust them;
`datafusion_45_file_statistics_read_a_missing_null_count_as_zero` going red says only that
DataFusion's file statistics no longer report the exact zero: `NullCountParquet` goes once they
report such a count as absent, since DataFusion 45 would read an all-null converter answer as every
row NULL, and `count_of_a_column_whose_null_count_is_not_recorded_skips_its_nulls` decides.
`parquet_54_statistics_converter_reads_a_missing_null_count_as_zero` going red retires the
pruning's own counts, since DataFusion builds its `StatisticsConverter` with
`missing_null_counts_as_zero` on.

<a id="t322"></a>
### #322 (sort below a join) DataFusion 45 pushes a sort below a join, so a top-N loses rows and a device answer its order

`EnforceSorting` pushes a sort requirement below a join whose probe order DataFusion keeps: a
`HashJoinExec` (`handle_hash_join`, `physical-optimizer/src/enforce_sorting/sort_pushdown.rs:627`) or
a `NestedLoopJoinExec` (`handle_custom_pushdown`, line 314), for `Inner`, `Right`, `RightSemi` and
`RightAnti`. It carries the sort's `fetch` down with it (line 127), so the probe is cut to its first
rows before it is matched. Without a `fetch` the answer is right on the CPU, but a device join keeps
no order, so the device answers out of order. At four partitions the pushdown fires once
`parallelize_sorts` removes the coalesce between the sort and the join; through a union, `is_union`
(line 244) pushes into each child.

Over tpch sf1:

| query | right | DataFusion, 1 partition | engine, tp1 | engine, tp4 |
|---|---|---|---|---|
| `select * from customer join orders on c_custkey = o_custkey where c_nationkey = 1 order by o_orderkey limit 10` | 10 rows | 0 | 0 | refused |
| `select o_orderkey, o_custkey from orders where o_custkey in (select c_custkey from customer where c_nationkey = 1) order by o_orderkey limit 10` | 10 | 0 | 0 | refused |

Why it is ours: a plain query of this shape answers wrong through the CLI today, and DataFusion at
one partition, the cpu oracle, is wrong alike, so the cpu corpus would agree with it. No committed
plan golden holds a sort below a join, so no committed answer is wrong. A join reorder made inside
DataFusion's rules meets it: tpcds q1, q4, q11, q30, q74 and q81 answer wrong at tp1 once such a
reorder leaves a `HashJoinExec` directly under the `SortExec`.

The fix (`df-guards`): our session puts an identity projection above every such join before
`EnforceSorting`, and `ProjectionPushdown` removes it after. An upstream check tells, on each
upgrade, whether DataFusion still pushes the `fetch` down.

**Corpus queries:** none today; `df-guards` adds six pbench lines of the shape.

**Done** by [`df-guards`](../tasks/df-guards.md). `planner/join_sort_barrier.rs` is a physical rule
ahead of `EnforceSorting`, in the session of the engine and of the oracle: an identity projection
above every such join, which `ProjectionPushdown` removes. pbench's `sort-below-join` and five
`topk-*` lines answer DuckDB's rows at all five modes; no committed golden moved.
`datafusion_45_pushes_a_fetch_below_a_join_without_the_barrier` going red on an upgrade says only
that the `fetch` no longer moves; the rule goes once
`without_the_barrier_each_line_shows_its_fault` also finds no sort below the join for
`sort-below-join`.

<a id="t320"></a>
### #320 (one-row cross join) a cross join with a one-row side walls the cluster, so tpcds q23 crosses its scalar onto the largest join
A `GpuCrossJoin` roots a relation (`optimizer.md`, "Walls"), and DPhyp gets only edges with keys,
so a relation crossed in above a cluster stays where the plan put it.

tpcds q23: `best_ss_customer` reads `FROM store_sales, customer, max_store_sales` with
`HAVING sum(...) > 0.5 * max(tpcds_cmax)`, so the one-row `max_store_sales` is crossed in below
the group-by in both engines. The plan crosses it onto the 2.75M rows of `store_sales ⋈
customer`: 88 MB of cross join per copy, two copies. DuckDB crosses it onto `customer`, 100k rows
(`CROSS_PRODUCT` 2.4 MB), before the hash join with store_sales. At tp4 the translator also
merges the 4-lane join output onto one lane for the cross join (`translator/nodes.rs`, both sides
of a cross join on one lane). About 60 MB less per copy, q23's ratio from about 2.73 to 2.55.

A relation of at most one row reorders freely among inner joins: crossed in anywhere, it adds
its columns to every row, or empties the result wherever it is placed. A per-lane partial
aggregate with no group-by is one row per lane, not one.

Fix: a cross join whose side holds at most one row enters the cluster of inner joins beside it.
That side becomes a relation with an edge of selectivity 1 to every other relation, priced
`rows(S) × width(needed(S ∪ {r}))`, and a join whose only edge is that one is rebuilt as a
`GpuCrossJoin`, the one-row side building.

**Done.** A cross join with a side of at most one row, by the plan's shape
(`multijoin.at_most_one_row`), joins the cluster of inner joins beside it; it stays a wall beside a
non-inner join and where a key or a residual reads its one-row relation. That relation has an edge
to every other, `rows(S ∪ {r}) = rows(S) × rows(r)`, and a set whose larger relations no key edge
connects costs infinity. A join only one-row edges cross is rebuilt as a `GpuCrossJoin` on one
lane, its one-row side building. q23 crosses `max_store_sales` onto customer at every mode: 129.6
MB less per copy at tp1, 128.8 MB at tp4, the final ratio from 2.73 to 2.37. The estimate left out
a 66 MB project per copy that only reordered the hash join's columns for the cross join, now folded
into the hash join's projection. q23 answers as DuckDB does at tp1 and tp4. The rules are
`scripts/exec_model/optimizer.md`, "Clusters" to "Disassembly"; `test_multijoin.py`,
`test_join_order.py` and `test_disassembly.py` hold them.

<a id="t129"></a>
### #129 (26.02 CI leg image) The "26.02" CI leg builds against a 25.10a image
Two unrelated smells in `pipeline.yml`, both found auditing the CI section of
build-test.md. (a) The dataset-matrix matrix leg labelled `cudf: "26.02"` runs
`rapidsai/base:25.10a-cuda12-py3.12`, so the compile-only 26.02 coverage the wiki and
`#94` both rely on is actually 25.10a coverage; the label is the only place 26.02 appears.
Either bump the image or rename the leg — as it stands, "26.02 compiles" is a claim no job
makes. (b) `s3-datasets` explains its fork guard as mirroring "the GPU job's fork guard",
but `gpu-tests` has no job-level `if:` — on a fork PR `secrets.SHAD_GPU_SSH_KEY` is empty,
so Setup SSH writes an empty key and the job goes red on ssh instead of skipping. Moot
while the repo has no forks, which is exactly why it will bite later.

(b) is closed. `gpu-tests` now never runs on a pull_request, so a fork PR gets no GPU job, and
the `s3-datasets` comment says so. Only (a) is open.

**Closed** (containers-only, Task 4). `dataset-matrix` has no `image:` key now. Each leg runs in
the build image of its `cudf:`, `peacockdb-build:cudf-<v>`, and the second leg is `cudf: "25.10"` in
the CI-only `peacockdb-build:cudf-25.10`, built from `docker/conda/cudf-25.10.spec`. So the label is
the image. `ci_images.rs`' `every_cudf_leg_has_a_build_image` fails a leg with an `image:` key or
with no spec. (b) was closed earlier, as above.

<a id="t149"></a>
### #149 — the parquet load must use pinned host memory
**Priority: high**

Nothing in the engine sets a host memory resource for IO, so parquet loads from pageable host
memory — 10.6 GB/s H2D on the H200 against 47.3 GB/s pinned, 2 GiB buffers, 2nd-min of 5.

A discrete GPU's DMA engine transfers by physical address and cannot be handed a page the OS may
move, so a pageable source is bounced through an internal pinned staging buffer: a host memcpy
of every byte, which is what bounds the rate — H200's 10.6 GB/s sits just under its 11.8 GB/s
single-core memcpy, nowhere near its link rate. That is 4.4x on every byte the loader moves, and
the load dominates: 400-690 ms against 19-48 ms of execute on sf40. cuDF exposes
`cudf::io::set_host_memory_resource` and defaults to pageable — [#148](#t148)'s shape one side
over. Condition it on the device: GB10 shows 59.5 vs 59.2 because it has one physical pool, so
`pageableMemoryAccess` is the branch. Tests: compare the existing `[bench] … load_ms=` on both
hosts, asserting the discrete host improves and the integrated one does not regress.

**Done.** On cuDF 25.02 (pinned-loads, 2026-11-05, tpch sf40 tp1-single on nebius-h100) the copy was
already pinned: a path read goes through kvikio, whose compat read `pread`s into a 4 MiB pinned
bounce buffer and copies from it. Nsight, decoded through the export's own `ENUM_CUDA_MEM_KIND`,
puts pageable bytes at 0.01–0.05 % of each `lineitem` load's H2D and finds no `cudaHostAlloc` in a
load, so cuDF's pool was left alone (Decision `NULL_RESULT`). What cost the load was the page-cache
read before each copy: 44–70 % of it. The engine now reads each file from a process-wide pinned
host file cache (`pinned_host_cache_bytes`, default `min(RAM, cgroup) × 3/4`, prefilled by the
benchmark), through `source_info` over the pinned bytes.

Done-when 4's load rates, tpch sf40 tp1-single: `load_us` is Σ `GpuLoadParquet` `total_us`
of the reported run; compressed bytes are what the loads copied (the profiles' `h2d_bytes`, equal
in every configuration); decoded bytes are the batches the loads emitted; each GB/s is
`bytes / (load_us · 1000)`; H2D is bytes-weighted over the query's loads, all of it pinned.
`before` is today's engine before the change, `read_parquet` from the path; `cache` is
`read_parquet` from the cache; `chunked` is one chunk from the path; `all` is the default.

| query | config | compressed bytes (copied) | decoded bytes | `load_us` | compressed GB/s | decoded GB/s | H2D GB/s |
|---|---|--:|--:|--:|--:|--:|--:|
| q1 | `before` | 1693633748 | 18667100168 | 403877 | 4.2 | 46.2 | 26.8 |
| q1 | `cache` | 1693633748 | 18667100168 | 154641 | 11.0 | 120.7 | 46.4 |
| q1 | `chunked` | 1693633748 | 18667100168 | 386539 | 4.4 | 48.3 | 29.0 |
| q1 | `all` | 1693633748 | 18667100168 | 151556 | 11.2 | 123.2 | 46.4 |
| q3 | `before` | 1702160452 | 6603217369 | 425582 | 4.0 | 15.5 | 25.7 |
| q3 | `cache` | 1702160452 | 6603217369 | 198993 | 8.6 | 33.2 | 41.4 |
| q3 | `chunked` | 1702160452 | 6603217369 | 407713 | 4.2 | 16.2 | 27.0 |
| q3 | `all` | 1702160452 | 6603217369 | 198697 | 8.6 | 33.2 | 41.4 |
| q6 | `before` | 237274556 | 1922457600 | 91920 | 2.6 | 20.9 | 26.0 |
| q6 | `cache` | 237274556 | 1922457600 | 53299 | 4.5 | 36.1 | 41.0 |
| q6 | `chunked` | 237274556 | 1922457600 | 88248 | 2.7 | 21.8 | 27.0 |
| q6 | `all` | 237274556 | 1922457600 | 53071 | 4.5 | 36.2 | 41.0 |
| q8 | `before` | 5205698980 | 14304945284 | 609525 | 8.5 | 23.5 | 31.8 |
| q8 | `cache` | 5205698980 | 14304945284 | 413057 | 12.6 | 34.6 | 48.6 |
| q8 | `chunked` | 5205698980 | 14304945284 | 586575 | 8.9 | 24.4 | 32.8 |
| q8 | `all` | 5205698980 | 14304945284 | 415650 | 12.5 | 34.4 | 48.6 |

Copies stay one per column-chunk run (median 0.1–0.8 MiB), so the H2D rate stays under 55.5 GB/s.
The `lineitem` loads drop 62–64 % (q1, q3), 42 % (q6) and 40 % (q8) under the cache; the reader
alone moves them by no more than session noise. The default capacity on the H100 VM (196.6 GiB,
no container limit) is 147.4 GiB. The prefill reads 9.0–15.5 GB per query process at 2.0–2.1 GB/s
from the page cache (91.7 MB/s cold). The L40S list is green with the cache on and off, goldens unchanged.
Integrated: deferred, no GB10.

<a id="t232"></a>
### #232 — the scan reads through `read_parquet`, which is several times slower than the chunked reader

`scan.cpp` loads every row-group batch with `cudf::io::read_parquet`. On GB10 the same bytes
through `cudf::io::chunked_parquet_reader` with one chunk load 5.6x faster.

Measured in `reports/dgx-spark.md` §2 (GB10, libcudf 26.02, CUDA 13.0, 2nd-minimum of repeated
runs, idle host), whole-table q6 load:

| reader | batches | q6 load |
|---|--:|--:|
| `cudf::io::read_parquet` | — | 340 ms |
| `chunked_parquet_reader`, 16 GiB chunk | 1 | 60.3-61.6 ms |
| same, 4 GiB | 4 | 60.7-61.0 ms |
| same, 1 GiB | 15 | 62.5-64.4 ms |
| same, 512 MiB | 29 | 81.3-82.2 ms |
| same, 128 MiB | 115 | 240.1-245.2 ms |

One chunk has the same single-shot semantics, so the gap is the reader, not chunking. Nor is it
the allocator: reserving 60% of memory up front, which makes pool growth impossible, changes
nothing (#148). The host floor says the fast number is right: `dd` reads the 9.0 GB file from
page cache at 23.6 GB/s, so q6's ~1.5 GB of compressed columns needs ~64 ms. `KVIKIO_NTHREADS`
explains part of the gap (1 thread 480 ms, 16 threads 323 ms) and not the rest; the mechanism is
unproven. Load dominates a single query: q6 is 19.2 ms execute against 399.9 ms load
(`reports/benchmark-minimal.md`). A cost, not a wrong answer.

**Corpus queries:** every device scan. The difference shows in the benchmark tree's load
column, not in any corpus cell.

**Fix proposed:** first re-measure on H200, since every number above is GB10 on CUDA 13.0 and
shad-gpu runs CUDA 12.2: `read_parquet` against a one-chunk `chunked_parquet_reader` over the
same row groups, with NVTX ranges to name the mechanism. If it holds, `scan.cpp` builds a
`chunked_parquet_reader` over the call's row groups, sets `chunk_read_limit` above the batch the
plan already sized (one chunk), and concatenates only if it returns several. The read limit is
the plan's, not a second size: 1-4 GiB was the sweet spot and 128 MiB cost 4x, so a batch sized
below 1 GiB wants re-measuring too. Tests: the device tiers stay byte-identical; a benchmark
section for the load.

**Done.** Re-measured on the H100 with cuDF 25.02 and CUDA 12.2 (pinned-loads, 2026-11-05): the gap
does not exist there. A probe over sf40 `lineitem.parquet`, every row group, q6's four columns,
second-fastest of ten: from the path `read_parquet` 390239 µs and one chunk 390298; from pinned
memory 135146 and 135432. q1's seven columns: 395900 / 395530 and 143463 / 143466. Under Nsight
both readers issue the same 5880 copies and the same kernels; only the source moves the time, by
kvikio's 310 ms of reads. In the engine, `cache` (`read_parquet`) against `all` (one chunk), both
from the pinned cache, differ by −2.0 % to +0.9 % on the `lineitem` loads, within the run spread.
The scan reads through a one-chunk `chunked_parquet_reader` anyway (`read_scan_table`,
`kScanChunkReadLimit = 0`), since the GB10/26.02 measurement above stands; `PEACOCK_SCAN_READER=read_parquet`
switches back for a measurement. The L40S list is green on the default reader, the cache on and
off; it was not run under `read_parquet`. The mechanism on GB10 stays unproven.

<a id="t302"></a>
### #302 — the named non-inner join queries' device cells have never run
`tpch/left-join-reorder`, `semi-join-reorder`, `anti-join-reorder` and `left-join-fixed` put a
non-inner join where a reorder may move it. They were planned and answered on the cpu at every
mode, and no device had run one, so a device answer could differ from the cpu's and nothing would
say so.

**Done.** All twenty device cells, the four queries at five modes, ran on nebius-gpu's L40S under
cuDF 25.02 and pass: plan shape and statistics against each mode's `.cpu.txt`, and the answer
against `mini.result.txt`, or for left-join-reorder, over the result cap, against a live cpu run.
Their answers are recorded in `gpu-result.txt`, and each `duckdb_gpu_` case holds them to DuckDB.
The cells are on and no registry row carries the ticket.

<a id="t303"></a>
### #303 — a left or anti join's estimate ignores the key domain, and DPhyp orders on it
`Estimator.equi_join` (`scripts/exec_model/optimizer/cardinality.py`) divides inner rows by the key
domain but takes each matched share as `min(1, other NDV / own NDV)`: where the domain exceeds both
key counts every preserved row counts as matched, so a left join comes out below its own preserved
side and an anti join at 0. The cardinality golden shows it: tpcds q75's six left joins near a tenth
of their rows (2,849.5 against 27,388), q69's two anti joins and q94's at 0.0 against 580, 611, 40.
`SetEstimates` prices non-inner sets the same way, so it picks orders: in q75 at tp1-single the
catalog returns' left join is priced at 14,372 rows against its preserved side's 143,810, and DPhyp
joins the dates above it rather than below, 1–3 % dearer. Fix: both shares over the inner rows'
domain, `other NDV / max(build NDV, probe NDV, domain)`; q75 then estimates 28,513 and keeps the
plan's order in all three channels. It moves the cardinality golden and every non-inner estimate,
so a full `run.py` comes with it. `bug_a_left_join_is_estimated_below_its_preserved_side`
(`test_cardinality.py`) records it.

**Done.** Both shares are the other side's key NDV over the inner rows' own divisor,
`max(build NDV, probe NDV, domain)`, so on either side matched rows times fan-out are the inner
rows; with no wider domain it is the old `min(1, …)`. q75's left joins estimate 28,512.8 (catalog),
57,190.8 (store) and 14,283.5 (web), each within 9 % of its two years' true rows, and DPhyp
keeps the plan's order, 3.6–6.5 % cheaper than with the defect; q69's anti joins are 949.2 and
3,325.1, q94's 4.2. Only a plan holding a non-mark, non-inner hash join reads a share, so
`run.py` re-ran those 39 queries. Pinned in `test_cardinality.py` by
`test_a_left_join_keeps_its_preserved_side_where_the_domain_is_wider_than_both_keys`,
`test_an_anti_join_keeps_the_unmatched_share_where_the_domain_is_wider_than_both_keys` and
`test_a_right_anti_join_keeps_the_probe_s_unmatched_share_where_the_domain_is_wider`.

<a id="t318"></a>
### #318 — two `bootstrap-vm.sh` runs at once can both make the sf1 link, and the second fails
`bootstrap-vm.sh` linked each `testdata/<ds>.sf1` with `ln -sfn` after a check that the link was
missing or pointed into the machine's data dir, under no lock. Two runs at once could both pass
the check, and the second `ln` then failed with `Already exists`. CI's cost-report job failed
`test_two_bootstraps_at_once_generate_once_and_fetch_in_turn` this way on every run from master's
`653def3d`; on a laptop with GNU coreutils 9.4 it passed.

**Done.** The links and the `third_party/cudf` checkout are made under one lock in the clone's git
dir, `peacock-clone.lock`; `test_the_links_and_the_cudf_checkout_wait_for_the_clone_s_lock` holds
it.

<a id="t313"></a>
### #313 — the results line's `tr -s` squeezes `__` in a value, so `test_results_name_version_threads_host` fails at random
`duckdb_minimal.sh`'s `word()` writes each value of the `# ` line of `--results` with
`tr -s ' \t' '_'`. `-s` squeezes runs of `_` too, not only the whitespace it replaced, so a value
that holds `__` is changed. The test's data directory is a `mkdtemp`, whose random part can hold
`__`: `db=` then differs from the directory, and the test fails, about one run in two hundred.
A host or CPU name with `__` is changed the same way.

The fix: squeeze whitespace only, `sed 's/[[:space:]]\+/_/g'`.

**Done.** `word()` replaces each run of whitespace with one `_` (`sed -E 's/[[:space:]]+/_/g'`), so
a `__` in a value stays; `test_a_value_holding_a_double_underscore_comes_through_unchanged` holds it.

<a id="t311"></a>
### #311 (Sirius planning time) Sirius totals include ~130 ms of planning per run, and its GPU part of q6 is 4× peacockdb's
Found on sirius-bench's first sf40 measurement (2026-11-10, H100, Sirius `stable` 8d17afe,
tpch q6, one Sirius process, tables pinned `tier='parquet'`). q6 reports 339.4 ms (runs
336.5–393.0) against peacockdb's 58.8 ms tp1_single total and DuckDB's 252 ms. Sirius's own log
(`testdata/calibration/sirius/tpch.sf40/log/`, info level) splits every timed run the same way:

| part of each run (~360 ms) | time | log lines |
|---|---|---|
| planning: DuckDB parse and bind, then Sirius's physical plan | ~120–140 ms, on every run | `QueryBegin: … SQL:` → `Sirius physical plan generated successfully` |
| GPU execution: scan from the pinned cache, decode, filter, aggregate | ~230–245 ms | `[window] begin` → `[window] end` |

1. **The two totals measure different things.** peacockdb's total is `device_us`, device-side load
   plus execute; planning is outside it. Sirius's total is the harness's wall time around the
   statement and its Arrow fetch, so about a third of it is planning, re-done on every run (no
   plan is reused across statements). Part of it is likely DuckDB binding the `read_parquet` view,
   which reads lineitem's footer: creating that view alone took 40 ms. Unverified.
2. **The GPU part is still about 4× peacockdb's.** Each run reads 894 chunks from Sirius's pinned
   cache (`prefetching_cache` `reads=894 hits=1118` per run, `h2d=0` throughout, which is
   undocumented). If q6's four lineitem columns are a few GB compressed, 235 ms is about 10 GB/s,
   against the 41–49 GB/s peacockdb's pinned loads copy at (`git show d290698f:llm-wiki/tasks/pinned-loads-detail.md`, "Copy
   rate"). Small chunks, Sirius's 4 pipeline threads and per-chunk scheduling are suspects, none
   measured. The readahead manager logs `fell_behind=1` on the warm-up.
3. Logging is not the cause: q6 was 341.0 ms with Sirius's log off and 339.4 ms with it on.

To do:
- **Take planning out of Sirius's total.** Report the `[window] begin` → `[window] end` span of
  each timed run (the log has it for every query) as Sirius's total, keeping the wall time beside
  it in `sirius.tsv` for reference. Re-render the page, the ratio line and `benchmarks.csv`, and
  say in build-test.md what Sirius's total now holds and how it compares with peacockdb's
  `device_us` and DuckDB's CLI wall time.
- **Investigate the slow GPU part.** One nsys capture of q6 (and of one join-heavy query, q9)
  under the same container settings: the copy sizes and rate from the pinned cache, decode and
  kernel time, idle gaps between chunks. Measure what `scan_manager` chunk size, task size and
  `executor.pipeline.num_threads` change. Confirm, from the trace rather than the counters, that
  every timed run copies the pinned bytes host to device, since `h2d=0` says otherwise.
- **Check where planning goes**, if planning stays in any reported number: DuckDB's bind of the
  `read_parquet` view against Sirius's plan generation, and whether a prepared statement or a
  table in place of the view removes the footer read.

**Done.** Sirius is timed by its execution window, `[window] begin` → `[window] end` in its log,
after planning, beside peacockdb's `run_us`. The wall around the statement stays as its total. At
sf40 on the H100, Σ run Sirius / Σ run peacockdb is 0.68 over 35 of 48 tpch queries and 0.61 over
42 of 82 tpcds queries. What was found (`llm-wiki/tasks/sirius-timing-detail.md`):

- The copy from the pinned cache runs at 34–49 GB/s, near or within peacockdb's 41–49. The
  10 GB/s above guessed the bytes (q6 copies 237 MB) and divided them by the whole window.
- Every timed run copies its column chunks from the host; nothing stays on the device. `h2d`
  counts chunks the cache reloads, so `h2d=0` means the pin held.
- The GPU idles for most of the window. The CPU's top frame there is a copy of the parquet file's
  row-group metadata in every scan task, inside Sirius (#317).
- The reads outside the pin cost nothing measurable: served from tmpfs, no run moves beyond its
  spread.
- No setting shortens the run beyond its spread: `executor.pipeline.num_threads`,
  `executor.scan_manager.num_threads`, `operator_params.scan_task_batch_size` and the log level
  were measured. One pipeline thread, 16 scan_manager threads or 512 MiB tasks are slower.
- `parquet_metadata_cache` takes 90–100 ms off q6's total, all of it planning, and nothing off
  its run. It meets the keep rule and is not kept, by choice: DuckDB's timed runs do not set it.

<a id="t174"></a>
### #174 (two clamps, one rule) — two clamps for one rule, and nothing compares them
**Done 2026-10-21 by [`guard-checks`](../tasks/guard-checks.md), on `ENS-guard-checks` (PR #170); awaiting merge.**

A limit's row range was clamped by `RowRange::clamp` on the cpu and by C++ `clamp_row_range` on
the device, each with its own cases, and the driver's mock kept a third copy. Both suites now read
one case table, `testdata/fixtures/row-range-clamp.txt`: the fourteen old cases, deduplicated.
`MockUnload::unload` calls `RowRange::clamp`, so the driver's limit tests run the shipped rule.
The two clamps agree on every case, so no divergence ticket was needed.

<a id="t233"></a>
### #233 (pass-through col count) — the plan validator does not check that a pass-through node keeps its input's column count
**Done 2026-10-21 by [`guard-checks`](../tasks/guard-checks.md), on `ENS-guard-checks` (PR #170); awaiting merge.**

`types_across_the_edge` (`plan/validate.rs`) zipped a pass-through node's fields with its input's,
so a sort declaring three columns over five passed. It now compares the two field counts before
the zip and refuses a mismatch with `PlanError::Invalid`, naming the node and both counts.

<a id="t202"></a>
### #202 — a descending sort key puts its nulls on the wrong end on the device
**Done by [`desc-null-order`](../tasks/desc-null-order.md) (chain K); awaiting merge.**

`sort.cpp` and the merge in `node_session.cpp` mapped `nulls_first` straight onto
`cudf::null_order`, which cuDF applies before it flips a descending key: `DESC NULLS FIRST` came
back nulls last, and `DESC NULLS LAST` nulls first. Both sites now call `null_order_of`
(`sort.cpp`): `BEFORE` when `nulls_first == asc`, else `AFTER`. One function, so the two cannot
drift: a merge reading runs under another mapping than the sort that made them breaks cuDF's
merge precondition and duplicates and drops rows. The five pins assert agreement now
(`a_descending_key_with_nulls_last_agrees` and its four siblings), and the accumulating sort and
the merge gained a `DESC NULLS LAST` case on a nullable key. Six pbench `sort-*` queries sort
`fact` on a nullable key at all five modes on both engines; all 30 of their device cells were
red before the fix. tpcds q34 and q71 run at all five device modes.

<a id="t258"></a>
### #258 — the PR comment had about seven corpus rows of headroom left
**Done by [`desc-null-order`](../tasks/desc-null-order.md) (chain K); awaiting merge.**

`the_pr_comment_fits_under_the_body_cap` holds cost-report's PR comment under GitHub's
65,536-byte body cap. At chain K's tip it was 64,808 bytes, 728 to spare. The human took both
remedies: the comment has no Features column, and pbench is one summary line pointing at the
full report. That made it 37,343 bytes, 28,193 to spare; with the six `sort-*` rows in and
#202's cells gone it is 37,317, 28,219 to spare. Both pages
keep the Features column and every pbench row: cost-report's html, and `testdata/report.html`,
which `ticket_widget.py` builds from `cost-report --widget-md`, the comment's tables whole.

<a id="t56"></a>
### #56 — `duckdb(…, approx)` refuses q2's over-cap device recording
**Done by [`oracle-columns`](../tasks/oracle-columns.md) (chain K); awaiting merge.**

tpcds q2's device answer was right, and its five gpu cells were off because no DuckDB spelling
served both sides. The device prints some `round(…, 2)` cells one ulp longer
([#60](#t60)), so its rendering crosses the 256 KiB cap and `gpu-result.txt` holds a
fingerprint, while the cpu's section holds rows. `duckdb(…)` now takes a last part,
`gpu: fingerprint`, which compares the device's section by fingerprint and leaves the cpu's under
the rest of the spelling; without it a fingerprinted device section fails, and with it one
holding rows does. q2's line is `duckdb(no_sort, exact, gpu: fingerprint)` and
`golden(no_sort, approx_std)`, its five device cells are on, and each mode's float triples are
within 2.48e-14 relative of DuckDB's rows. The registry's `stored` column and the report's
Result stored column say what each side holds.

#56 was first filed for q2's CASE over a string equality inside a partial-phase sum, which the old
Final phase re-evaluated over state, the root of [#55](#t55).
`a_grouped_sum_of_a_case_over_a_string_equality_agrees` proves that shape.

<a id="t168"></a>
### #168 — interval type can not be represented in the fbs ScalarValue
**Done by [`interval-days`](../tasks/interval-days.md) (chain K); awaiting merge.**

The wire's `ScalarValue` had no interval type, so `tpch/mixed-join`, whose residual adds
`INTERVAL '90' DAY` to a column, could not cross to the device at any mode. Now `DataType` ends
in `IntervalMonthDayNano` and `ScalarValue` carries `interval_months`, `interval_days` and
`interval_nanos`; all three DataFusion interval literals cross as that one type. The device
answers a date or naive timestamp ± an interval literal as arrow's `add_month_day_nano` does
(`cpp/src/interval.cpp`). Every other use of an interval is refused at plan time under
[#249](../tickets/complete-coverage.md#t249). The proposed `DurationDays` was not taken: a month
is an ordinary interval, and cuDF can add one. Proof: `IntervalArithmetic.*`
(`test_interval_arithmetic.cpp`), the wire tests in `wire/expr_writer/tests.rs`, mixed-join on at
all five device modes, and six pbench `interval-*` queries on both engines.

<a id="t287"></a>
### #287 — no corpus compare checks the order an `ORDER BY` asks for
**Done by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.**

Every corpus compare sorted both answers' rows first, so a query ending in `ORDER BY` passed
with the right rows in the wrong order. Now a line whose plan ends in a sort (under any limit or
projection) says `no_sort` in its `duckdb(…)` and its `golden(…)`, and a guard holds every line
to it (`every_line_whose_query_ends_in_a_sort_says_no_sort`). Its sections keep engine order.

- The cpu at its authoring mode: its rendering equals the committed section text for text, and
  that section meets DuckDB's row for row.
- The device at every mode on every run, row for row against the cpu's section through
  `golden(no_sort, …)`; and against DuckDB as of the last recording of `gpu-result.txt`.
- Still order-blind: the other four cpu modes (compared through `data_fusion` only) and
  `live_cpu`. A fingerprinted line has no row order.

No tie rule: no corpus answer compared row for row has tied rows (tpch q11 does, and is a
fingerprint). The proposed key-monotonic check was not taken.

<a id="t252"></a>
### #252 — six corpus cases read the checkout, which a remote CPU run never ships
**Done by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** No peacockdb-core
test reads the checkout beyond testdata: `ticket_is_open`, `corpus_lines` and `macro_invocations`
are gone, `test_corpus_goldens` compiles both case lists in, and the refusal-ticket test moved to
cost-report. `no_core_test_reads_the_checkout` (`cost-report --test test_source_formatting`)
holds it. The ticket's push-side fix was not taken.

`ticket_is_open` (`test_support/duckdb_oracle.rs`) resolves `llm-wiki/tickets/` through
`env!("CARGO_MANIFEST_DIR")` with no environment escape, so the four `duckdb_divergent` cases —
`duckdb_tpcds_q17`, `q58`, `q61`, `q66` — look for the ticket files at the build host's path.
`scripts/build-test.sh` ships binaries, goldens and data and never source, and `rust_only_targets`
stages `test_cpu_corpus` among them, so those four go red on verda and pass locally.

`testdata.rs` states the rule the other goldens follow: the compile-time path is the fallback and
`PEACOCK_TESTDATA_DIR` wins, because a binary is built on one host and run on another (#49).
`ticket_is_open` has no equivalent, and an escape variable nobody sets would be a no-op.

Six cases are in the class, not four. `all_modes_expands_to_the_five_in_either_position`
(`tests/test_cpu_corpus.rs`) reads `tests/common/corpus_cases.inc` the same way, through
`corpus::corpus_lines`, and panics in `macro_invocations`' `read_to_string`; and
`every_timed_case_is_enabled_on_a_device` (`tests/test_corpus_goldens/benchmark.rs`) already did
this before the oracle landed. `test_corpus_goldens` is staged too — `rust_only_targets`' second
axis greps only the top-level `tests/*.rs` for `repo_root`, so a `CARGO_MANIFEST_DIR` read inside
a submodule is invisible to it. `test_module_layout` and `test_ci_coverage` read the source tree
as well and are the two that genuinely never ship, excluded by that same rule at the top level.

**Fix proposed:** the push side, carrying both reads — `llm-wiki/tickets/` and
`peacockdb-core/tests/common/` — which is why this is a ticket and not a line in the task that
found it. Measured by reading `rust_only_targets` and its classifier, over
the duckdb-oracle branch; the four `duckdb_divergent` cases were found in that task's review round
3 and the other two in its completeness pass.

<a id="t210"></a>
### #210 — a bare decimal literal on the AST path comes back as a Float64 column
**Done by [`decimal-literal`](../tasks/decimal-literal.md) (chain K); awaiting merge.**

cuDF's AST has no fixed-point literal, so `ast_scalar` (`cpp/src/expr.cpp`) carries a `Decimal128`
literal as a scaled double. `cudf_ast_can_evaluate` accepted a bare one too, so `SELECT 1.5 FROM t`
computed a `FLOAT64` column where the plan declares `Decimal128(2, 1)`, and the export refused it.

The literal arm now refuses a decimal literal, so the column path builds a real
`fixed_point_scalar`. The cast arm keeps one directly under a cast to `Float64` or `Int64` on the
AST, where the scaled double is the value the cast asks for. Proof:
`Literals.EveryWireTypeEitherMakesAnAstLiteralOrSaysWhyNot` and
`Literals.ACastDecimalLiteralStaysOnTheAst` (`test_plan_executor.cpp`), `a_bare_decimal_literal_agrees`
(`gpu_tests/exec_cases.rs`), and `tpcds/q5` on at all five device modes.

<a id="t57"></a>
### #57 — the device refuses a value-form CASE
**Done by [`value-case`](../tasks/value-case.md) (chain K); awaiting merge.**

`build_column_case` (`cpp/src/expr.cpp`) threw `value-form CASE not supported in column path`
for any `CASE x WHEN v THEN …`. The throw rested on a false measurement: the gtest that saw a
wrong answer built every Int64 literal as 0 ([`reports/corpus-fixes.md`, fix 7](../reports/corpus-fixes.md#fix7)).

The value form now folds through the search form's `copy_if_else`, on one `x = v` condition per
WHEN, a literal WHEN through the scalar overload. A NULL never matches, since `copy_if_else` reads
a null condition as false. Proof: `CaseValueForm.*` (`test_plan_executor.cpp`),
`a_value_case_agrees` and `a_value_case_without_else_answers_null` (`gpu_tests/exec_cases.rs`),
and `tpcds/q39` on at all five device modes.

<a id="t216"></a>
### #216 — the device's global aggregate has no Welford arm
**Done by [`welford-device`](../tasks/welford-device.md) (chain K); awaiting merge.**

A keyless `stddev` answers one finished `Float64` on the device where the plan declares the
`[count, mean, m2]` state, so the finalize above it fails; a keyless `var` is refused outright.

`aggregate.cpp`'s grouped path builds the triple through its request builder (`add_requests`);
its keyless path (`keyless_aggregate`) reduces a `stddev` or `stddev_pop` name with
`make_std_aggregation(func->ddof())` whatever the phase — at the init the sample stddev of the
argument, at the merge the stddev of the state's first column, the count — and the finalize
project refuses with `ColumnRef stddev(…)$m2@2 is past the 1 columns its input has`; a `var` name
finds no reduction, `unsupported aggregate function: var`. So `SELECT stddev(x) FROM t` and `SELECT var(x) FROM t`
are refusals on the device in every shape. Pinned in `aggregate_dimension_cases.rs` by the
four `bug_` cases `…welford_init_answers_a_finished_stddev…`, `…keyless_welford_merge…`,
`…global_stddev_finalize_is_refused…` and `…keyless_var_merge_is_refused…`; the init's one
column read at the handle by `aggregate_schema_cases.rs`'s `bug_a_global_stddev_holds_…`.

**Corpus query:** none yet; the simplest is `select stddev_samp(l_quantity), var_samp(l_quantity)
from lineitem;` (tpch).

**Fix proposed:** in `execute_aggregate`, a keyless node with any stddev or var runs whole through
the grouped path on one constant `INT32` key, dropped before return — cuDF has `M2`/`MERGE_M2`
for groupby only. The plan and recipes do not change. Empty input still answers one row, built
per aggregator: a count 0, the rest NULL. The keyless `stddev` arm goes; its tests can assert
`holds_as_declared`.

**Closed.** A keyless node holding a `stddev` or `var` goes to `keyless_welford_aggregate`, which
runs the grouped request builder on one constant `INT32` key and drops it; over zero rows it
builds `empty_state`'s row. The Welford state is never NULL: the init's moments and those
`MERGE_M2` hands back have NULL replaced by 0.0. `tpch/global-stddev` added and pbench's
`empty-dispersion-aggregates` on, both at all five device modes.

<a id="t94"></a>
### #94 — MERGE_M2 count-child type is cuDF-version-specific
**Done by [`welford-device`](../tasks/welford-device.md) (chain K); awaiting merge.**

`merge_m2_input` (`cpp/src/operators/aggregate.cpp`) casts `valid_count` to `kMergeM2CountType`,
INT32 for the 25.02 runtime; 25.06 and later (cuDF PR #18546) accept only INT64 or FLOAT64
(`group_merge_m2.cu`). There is no Final arm. The
26.02 CI leg is build-only so it stays green — this bites at the next GPU-remote cuDF bump.
Switch or version-gate the type then; the comment marks the site.

The plan never sees this type: it declares every `$count` state `Int64`, and so do the columns
between calls. The INT32 lives inside the Merge call alone — cast in before `MERGE_M2`, widened
back to INT64 before it returns. On 25.06 and later the count stays INT64 throughout.

**Fix proposed:** gate at compile time. `cpp/CMakeLists.txt` passes `cudf_VERSION`'s major and
minor as `PEACOCK_CUDF_VERSION_*` defines; `aggregate.cpp` picks one `constexpr` count type from
them — INT32 before 25.06, INT64 from 25.06 — as `kMergeM2CountType`, at the one `MERGE_M2` site. No single type serves
both versions, and each cuDF version is its own build, so no runtime probe. The gate goes when
25.02 does.

**Closed.** `kMergeM2CountType` (`plan_executor_internal.h`) is
`merge_m2_count_type(CUDF_VERSION_MAJOR, CUDF_VERSION_MINOR)` from `<cudf/version_config.hpp>`:
`INT32` before 25.06, `INT64` from it. No CMake define, no runtime probe. Proven on 25.02 by a
device run; the `INT64` branch is built and unit-tested by CI's `cudf 25.10` leg
([#129](#t129)) and not yet run on a device
([#260](../tickets/system-hardening.md#t260)). The INT32 count still wraps past 2^31 on 25.02:
[#289](../tickets/system-hardening.md#t289).

<a id="t164"></a>
### #164 — a column ordinal reaches cuDF unchecked, and a bad one degrades rather than throws
**Done by [`aggregate-arms`](../tasks/aggregate-arms.md) (chain K); awaiting merge.**

The C++ half of [#135](../archive/archived-tickets.md#t135), which the planner
closed on the Rust side by checking a reference's name against the field at its position.

`expr.cpp` ~L349 returns `type_id::EMPTY` for an out-of-range `ColumnRef` instead of throwing,
turning a bad ordinal into a confusing type error further along. The third closure #135 named is
unstarted and belongs here too: a per-node type check in the GPU tiers, the only thing that would
surface a wrong-order subtree before the root. 2026-09-17: chain B's `device-schema-harness` and
`driver-output-hook` are that check for the operator and corpus tiers — every device batch held
to its node's names and `{type_id, scale}`; the C++ item above stands. 2026-10-09: the name-count
half is closed — `register_handle`, the only path to a handle number, refuses a handle whose names
do not number its columns, so the check holds however the handle was built (`refcounted-scatter`).

**Closed.** Every `TableResult` is built through a constructor that refuses names or owners that
do not number its columns. `column_ordinal` / `column_at` (`cpp/src/column_refs.cpp`) resolve
every `ColumnRef` read, refusing an index past the width, a missing name and a name other than
the column's. `infer_expr_type` throws rather than answering `EMPTY`. A union branch named
otherwise is projected (`cast_branch`), and a scan's declared names are checked against the file
at plan time. Every device corpus cell ran under the check; none was refused.

<a id="t225"></a>
### #225 — the device names every Welford state column by the same alias
**Done by [`aggregate-arms`](../tasks/aggregate-arms.md) (chain K); awaiting merge.**

The plan declares a `stddev` or `var` state as `<out>$count`, `<out>$mean`, `<out>$m2`; the
device holds all three under `<out>`, at the init and at the merge alike, the types as declared.

The wire folds the triple into one `AggregateFuncNode` with one `alias` (`plan/aggregate.rs`,
`state_funcs`, `welford: true`), and `aggregate.cpp`'s Partial and Merge arms push each child
under it. No answer is wrong today: the merge packs the triple by offset and the finalize reads
it by ordinal; a reader resolving a state column by name would take the wrong one. The fix is
the three names on the wire, or the suffixes appended in `aggregate.cpp`. Pinned by
`bug_stddev_holds_three_identically_named_columns` (the init) and
`bug_stddev_merge_holds_three_identically_named_columns` (the merge)
in `gpu_tests/aggregate_schema_cases.rs`. 2026-09-17: the corpus's schema validator refuses
`tpch/shuffle-stddev` at its `GpuAggregate` on these names, so its row says
`schema_validation_disabled`; the cells stay enabled and their values match. 2026-10-09: five of
them now, `stale-cells` having turned on the four device modes that a closed #183 still held off.
Validation was off for all five, so that run says nothing about the names and the refusal still
stands at every mode; the row keeps no `225` only because no cell of it is off.

**Corpus queries:** `tpch/shuffle-stddev` and `tpch/distinct-functions` (schema validation
only). distinct-functions reaches this at its DISTINCT lowering's outer init, and only at the
three tp4 modes — at the two tp1 modes that stage finalizes in one node and emits no state — so
its line excuses those three by name and keeps the hook at the other two. `tpcds/q39` at every
mode, refused at its first `GpuAggregate`, its cells off here; `tpcds/q17` at the two tp1 modes,
refused the same way, runs there with the hook masked.

**Fix proposed:** add `state_names: [string]` to `AggregateFuncNode`. `state_funcs` fills it
from the owner's `positions` in the state schema. `aggregate.cpp`'s Partial and Merge arms name
the triple from it; the Final arm, which answers one column, already names it right. Not
suffixes in C++: `$count`/`$mean`/`$m2` is DataFusion's convention, and a second copy drifts. Then both `bug_` tests expect `None`.

In the same append, a `ddof: int8` beside `state_names`, which `state_funcs` fills from
`AggStateColumns.ddof`. `aggregate.cpp` reads it where it now calls `stddev_ddof(func_name)`, and
that helper, which re-derives from the aggregate's name what the planner already holds, goes.
Not wrong today: every name the writer emits maps to the right ddof. It rides along because this
is the wire change it needs (`reports/hacks-audit.md` §5, aggregate half).

**Closed.** `state_funcs` fills `AggregateFuncNode.state_names` from each function's calls'
outputs, three for a Welford, and `execute_aggregate` names every state column from it; `ddof`
rides the wire too and `stddev_ddof` is gone. `tpch/shuffle-stddev`, `tpcds/q17` at tp1 and
`tpch/distinct-functions` at tp4 run with the schema hook on; q39 stays off on
[#57](#t57).

<a id="t280"></a>
### #280 — a `stddev` or `var` under a grouping set answers one column where the plan declares three
**Done by [`aggregate-arms`](../tasks/aggregate-arms.md) (chain K); awaiting merge.**

A `stddev` or `var` under `ROLLUP`, `CUBE` or `GROUPING SETS` is refused on the device; the cpu
answers it.

The wire folds the init's three Welford calls (`Count`, `Mean`, `M2`) into one
`AggregateFuncNode` and sets `mergeable_agg_state`. `execute_aggregate`'s grouped path honours
the flag and emits `[count, mean, m2]` (`aggregate.cpp:615-632`). Its grouping-set path
(`:363-423`) predates it: one request per function node through `make_agg`, which for a stddev
name is cuDF's `STD` and for a var name `VARIANCE`, one finished column per group. The plan
declares three state columns, so the export against the declared schema refuses the node, or the
finalize project above finds `ColumnRef index 2 out of range`; a function after it in the node
reads a shifted column. Found by the 2026-10-08 column-indexing audit; no test reaches it.

**Corpus query:** none: no tpch or tpcds query has the shape. Simplest: `select l_returnflag,
l_linestatus, stddev_samp(l_quantity), var_pop(l_quantity) from lineitem group by rollup
(l_returnflag, l_linestatus);` (tpch).

**Fix proposed:** one request builder for the grouped and grouping-set paths, so the
grouping-set path builds the Welford triple the grouped one does; the query above added as
`tpch/rollup-stddev`. Both in aggregate-arms, chain K.

**Closed.** One request builder, `add_requests`, serves the grouped and the grouping-set paths,
so a Welford under a grouping set emits the triple. `tpch/rollup-stddev` added, on at all five
device modes with the schema hook on.

<a id="t199"></a>
### #199 — a global aggregate over no arrival drops its identity row
**Done by [`keyless-identity`](../tasks/keyless-identity.md) (chain K); awaiting merge.**

`gpu_backend/accumulate.rs:307` answers an empty lane with nothing. The CPU counterpart has a
`!self.grouped` clause and answers with the identity row — `count` is 0, not absent.

So a global aggregate whose lane received no rows disagrees between the engines: the CPU emits one
row and the device emits none. On the device that is a wrong answer, and nothing refuses it.
Shown on a device by `bug_a_global_merge_over_no_arrival_answers_nothing_on_the_device`
(`gpu_tests/aggregate_cases.rs`), which also shows the CPU's row is sum's identity, not count's:
a count merges by sum, so a merged count over nothing is NULL there where SQL says 0. Where the plan
declares that count non-nullable, the cpu refuses the NULL (`cpu_backend/accumulate.rs`,
`mark_done_and_fetch`'s `!self.grouped` clause): "Column 'count(\*)' is declared as non-nullable but
contains null values", filed as #180. The init over a zero-row batch keeps its row on both.

A second site, on both backends: the single-node shortcut (`translator/aggregate.rs:322-339`), a
keyless `GpuAggregate` over a single-batch input. When no batch arrives the node is never called
(`single_partition.rs:192,248-251`) and no row comes out — symmetric, so the cpu-vs-device
comparison cannot see it. A `GpuLimit` keeps its input's single-batch layout, so a limit over a
sort, merge or coalesce feeds it, and #214's dropped batch lands here. The rule for both sites is
one: a keyless aggregate answers one row whatever arrived.

**Corpus queries:** tpcds q96, q88 and q90, and `pbench/scalar-subquery-cross`, at `tp4-single`,
`tp4-rowgroup` and `tp4-sized`: twelve cpu cells refused on the NULL count, their device cells
behind them. And seven device cells whose cpu cells answer: `tpch/q11` and `tpcds/q32` at the three
tp4 modes and `tpch/q22` at `tp4-single`. There the cpu's identity rows reach the `.cpu.txt` section the device
is held to, and the device answers the same rows as DuckDB. An empty lane comes from
tp4-single cutting a table of fewer row groups than lanes into four (q22's customer), or from an
Inner join with no build rows in a lane (q11's one nation, q32's one-lane build). Simplest, per the 2026-09-11 fix report and unconfirmed here: `select count(*) from store
where s_store_name = 'ese';` (tpcds) at `tp4-single`. The device's dropped row and the shortcut
site have no corpus query.

**Fix proposed:** at the init, where both sites start. `GpuAggregate` moves from `Exec` to a new
category, `ExecWithDone`: per-batch calls as now, plus a done call through which a keyless lane
that received no batch emits its identity state row; a grouped one emits nothing. The row comes
from `decomposition()` (`plan/aggregates.rs`), which gains an empty-input value per state column —
`0` for `PlanAgg::Count`, NULL for the rest — so both backends build the same row. The shortcut
finalizes it (count 0, the rest NULL); a merge never meets no arrival, and its count sums to 0,
not NULL. Every aggregate sequence starts with a `GpuAggregate` (`aggregate_sequence`, its only
builder), so the init covers them all. The driver owes the done call to every lane, one that saw
no batch included — today such a lane gets no call. Sources of nothing below the init (#214's
limit and the joins; the cpu's sort and merge stopped being one with [#205](../archive/archived-tickets.md#t205))
need no fix of their own for this; between init and merge a keyless sequence only collapses lanes,
which keeps the one-row batch. The cpu's `!self.grouped` clause, which merges over nothing, goes,
and the twelve #180 cells turn on at the tp4 modes.

**Closed.** Every aggregate init is a batch accumulator: a zero-row batch is released uncalled,
and at done, where nothing went out, the init's seqs run over no input (`AtDoneIfNothingOut`),
the device aggregating `aggr_input_schema`'s zero-row table. The cpu merge's `!self.grouped`
clause is gone, and `bug_a_global_merge_over_no_arrival_answers_nothing_on_the_device` is
`a_global_merge_over_no_arrival_answers_nothing_on_both`. Cells on: q96, q88, q90 and
`scalar-subquery-cross` at tp4 on both engines; q11 and q32 at tp4 and q22 at tp4-single on the
device.

<a id="t282"></a>
### #282 — a scan with no surviving row groups is refused at planning
**Done by [`keyless-identity`](../tasks/keyless-identity.md) (chain K); awaiting merge.**

`SELECT count(*) FROM t WHERE <a predicate every row group's statistics rule out>` does not plan,
on either backend; it should answer `0`. A parquet file with no row group at all does the same:
DuckDB writes an empty table that way. Both ways in are ordinary. A selective filter over real data
reaches it — `WHERE f_id > 1000000` over any parquet table — and so does pbench's `empty.parquet`,
`tiny`'s schema with no rows, in `SELECT e.t_id, t.t_id FROM empty e, tiny t`. DataFusion plans
both and answers zero rows: `CrossJoinExec` over a `ParquetExec` of the empty file.

`partition()` (`planner/translator/scan_mapping/partition.rs:26`) refuses an empty survivor list
("no surviving row groups: what an empty scan means is the caller's decision, not an empty map"),
because the wire reads an empty mapping as one unmapped partition, which reads the whole file.
No caller decides, so the plan fails. Found 2026-10-08 planning keyless-identity; distinct-companions
works around it (`ss_quantity + ss_item_sk < 0` rather than `ss_quantity < 0`). Filed twice: chain
J's pbench branch filed it again as #256, now archived as a duplicate of this one.

Not [#208](../archive/archived-tickets.md#t208), which was this shape at run time: the cpu's cross
join emitting nothing where the device emitted a zero-row batch. That one is fixed, and the corpus
shows the fix only once this closes, because the plan is refused before either backend sees it.

**Corpus queries:** none on tpch or tpcds: no corpus filter prunes every row group. pbench's `empty`
table has none to begin with, so `cross-empty-build` and `outer-on-true-empty` are refused here
before the joins they test. Both rows' plan cells are off on this ticket alone; `cross-empty-build`
was written for #208 and shows that fix once this lifts. Simplest:
`select count(*) from nation where n_nationkey < 0;` (tpch).

**Fix proposed:** a scan with no survivors plans one lane that holds no batch, so its executors
make no call and the lane ends with nothing, the no-arrival case keyless-identity (chain K) makes
every node answer right. In keyless-identity. The mapping has no way to say "no partitions", so
the fix is a representation for an empty scan, not a laxer check; a `GpuEmpty` leaf, which
join-backend added for an `EmptyExec` ([#155](../archive/archived-tickets.md#t155)), is the other one.

**Closed.** The translator maps a scan with no surviving row group to one lane holding no batch,
`[[]]`; `partition()` keeps its refusal for every other caller. `cross-empty-build` and
`outer-on-true-empty` run on both engines at all five modes; `empty-table-count` and
`empty-pruned-count` added.

<a id="t65"></a>
### #65 — the device's grouping-set id is not DataFusion's value or width
**Done by [`grouping-id`](../tasks/grouping-id.md) (chain K); awaiting merge.**

A ROLLUP, CUBE or GROUPING SETS init on the device numbers the id's bits from the other end, and
holds it as `Int32` where DataFusion declares `UInt8` up to 8 keys, `UInt16` to 16, `UInt32` to
32 and `UInt64` beyond. `GROUPING()` over the full key list reads the wrong value, silently: it
plans on 45 as `CAST(__grouping_id AS Int32)` and answers the device's bits.

`aggregate.cpp` sets bit `i` for masked key `i` and builds the column from a
`cudf::numeric_scalar<int32_t>`. DataFusion 45 folds `(acc << 1) | is_null`, first key highest
(`aggregates/mod.rs`), at the width `Aggregate::grouping_id_type` picks: a two-key rollup is 0, 1,
3 there and 0, 2, 3 here. The merge above only needs one id per set, so it is right; every other
reader is not. `GROUPING(k1, …, kn)` over the full key list plans on 45 as
`CAST(__grouping_id AS Int32)` and answers the device's bits, a silent wrong answer. The schema
validator refuses the width. Pinned by four `bug_` cases — two in
`gpu_tests/aggregate_cases.rs`, whose `grouping_sets_as_exported` swaps both the bits and the
type, one in `gpu_tests/aggregate_schema_cases.rs` and one in `wire/gpu_tests/mod.rs`.
`GROUPING()` over a subset or a reordering of the keys is refused on the device (#230). DataFusion
55's duplicate ordinal is #228. Under a DISTINCT the inner stage carries one more key, so there
the device's id is doubled and at 8, 16 or 32 keys the project above the outer stage overflows
the cast; the fix below covers both.

**Corpus queries:** every corpus plan with a grouping-set id: `tpch/rollup-over-join`,
`tpch/rollup-distinct`, tpcds q5, q14, q18, q22, q77, q80, and `pbench/rollup-small-keys`. All but q5 reach it on a device, all five
device cells of each off here, the validator refusing the width at the first `GpuAggregate`; q5
meets [#210](#t210) first. None is off on #189 or #206 any more: the shuffle stopped hashing the
id and the kernel has its boolean arm. The value shows only through `GROUPING()`, and q70 and q86, its corpus users, are
window queries that never run. Simplest (from [`reports/corpus-fixes.md`, fix 14](../reports/corpus-fixes.md#fix14)):
`select n_regionkey, n_nationkey, grouping(n_regionkey, n_nationkey) as g, count(*) from nation
group by rollup (n_regionkey, n_nationkey);` (tpch): 31 rows with g in {0, 1, 3} on the cpu; the
device answers the five subtotal rows with g = 2.

**Fix proposed:** [fix 14 of `reports/corpus-fixes.md`](../reports/corpus-fixes.md#fix14), in C++ alone. A static
`grouping_id_column(gid, nkeys, rows)` in `aggregate.cpp` folds `gid = (gid << 1) | masked` into a
`uint64_t` and builds `numeric_scalar<uint8_t/uint16_t/uint32_t/uint64_t>` by `nkeys` ≤ 8/16/32,
throwing past 64 keys as DataFusion does. No wire change and no golden regenerates: payloads print
masks and names, never an id. The report rejects carrying the id or its type on the wire, a
frozen-surface append and a `recipe-payloads.txt` regen for a value the C++ can compute; that
changes at DataFusion 55, where the width depends on the ordinal (#228). Tests: the four `bug_`
pins flip and `grouping_sets_as_exported` goes; a rollup contract case on both engines; a walk
test running the query above; the exec model's fold (`scripts/exec_model/operators/aggregates.py`)
and its three pins, `{0, 2, 3}` to `{0, 1, 3}`. Cleaner after #189's fix, which stops hashing the
id; independent of it.

**Closed.** `grouping_id_column` (`aggregate.cpp`) folds the mask in key order, the first key
highest, into the width DataFusion declares, and refuses past 64 keys; the exec model folds the
same way. Cells turned on at all five modes: `rollup-over-join`, `rollup-distinct`,
`rollup-grouping`, q14, q18, q22, q77, q80 and `rollup-small-keys`. q5 stays off on
[#210](#t210).

<a id="t262"></a>
### #262 — a DISTINCT under a grouping set has no device cell
**Done by [`grouping-id`](../tasks/grouping-id.md) (chain K); awaiting merge.**

No device has run a DISTINCT under a grouping set: `tpch/rollup-distinct`, the corpus query of
that shape, is off at every device mode.

The rest of the lowering is proven on a device. `tpch/distinct-functions` runs at all five modes
on nebius-gpu (distinct-companions, chain K, which closed
[#62](../archive/archived-tickets.md#t62)): plan shape, per-node rows, batch lists and bytes
match the cpu's sections exactly, and so does the answer bar one ULP of `stddev`. tpcds q28, six
keyless DISTINCT blocks cross-joined, joined it at all five modes on 2026-10-16, once #152 had
closed. So an outer init running merge aggregators over state and a `__distinct_arg` key work on
a device, and the widened `avg(…)$sum` state reached it under the type id and scale the plan
declares. Its *precision* is not part of that: a device holds `{type_id, scale}`, so the
widening stays pinned by a plan test, which is the only reading of it there is.

**Corpus queries:** `tpch/rollup-distinct`, off on #65. Its row names this ticket beside #65,
since it is the record that its device cells are the lowering's last unrun ones.

**Fix proposed:** when #65 has closed, run those cells and enable each one that passes. Then this
ticket is archived. grouping-id, later in chain K, takes it.

**Closed.** `rollup-distinct` runs at all five device modes, `golden_exact`; the two-stage
DISTINCT walk and the eight-key DISTINCT rollup walk are green on nebius-gpu.

<a id="t281"></a>
### #281 — limits' and empty-sorts' device cells have never run
**Done by [`limits`](../tasks/limits.md) and [`empty-sorts`](../tasks/empty-sorts.md) (chain K); awaiting merge.**

empty-sorts and limits were proved on the cpu while chain J held the GPU host, so their device
changes were built and not run, and a device answer could differ from the cpu's with nothing
saying so.

**Closed on nebius-gpu.** limits' four converted source cases and `tpch/scan-limit`'s five cells
passed 2026-10-09; `tpch/nested-limits`' five pass on master's rows-only scan (2026-10-16).
empty-sorts' four accumulate cases passed 2026-10-09, the mixed-lane merge among them.
`tpcds/q17`'s five device cells passed 2026-10-19 and are on, its two tp1 cells with the schema
hook masked on [#225](#t225).

<a id="t205"></a>
### #205 — the cpu's accumulating sort and merge answer nothing over zero-row batches
**Done by [`empty-sorts`](../tasks/empty-sorts.md) (chain K); awaiting merge.**

A `GpuAccumulateBatchesAndSort` or `GpuMergeSortedPartitions` whose only batches had zero rows
emitted no batch on the cpu, where the device emits one of zero rows: DataFusion's `SortExec`
yields nothing over zero rows, and `coalesce_or_nothing` read that as a lane that received
nothing. An empty answer also lost its columns: `tpcds/q17`'s and `pbench/not-in-uncorrelated`'s
result sections were a bare `++`/`++`, and both lines were `duckdb_divergent(205)`.

**Closed.** The sort and merge answer held batches with no row as one zero-row batch
(`sorted_and_cut`, `cpu_backend/accumulate.rs`). A query whose sink received nothing answers one
zero-row batch under the sink's input schema, made by the driver (`Driver::answer`) and recorded
as no node's emission. DataFusion's empty answer gets its columns the same way through
`oracle_answer`, in the corpus and `end_to_end.rs`; `end_to_end/dimensions.rs` and
`join_fixture.rs` still compare against its raw answer, and no zero-row case reaches them. Both
result sections carry their header and both lines are `duckdb_exact`;
the oracle's row-level exemption for a differing column count is gone.

<a id="t186"></a>
### #186 — a limit pushed into the scan: the cpu ignores it, the device refuses it
**Done by [`limits`](../tasks/limits.md) (chain K); awaiting merge.**

`SELECT * FROM lineitem LIMIT 10` answered 6,001,215 rows on the cpu at `tp1-single` and
`tp1-rowgroup`. On the device every mode failed its first read: `row_groups can't be set along
with skip_rows and num_rows`.

One design left half-written. `source()` copied DataFusion's pushed-down cut onto
`GpuLoadParquet.limit` and left each reader to apply it. `CpuSource` never read it. `scan.cpp`
called `set_num_rows` and then set the call's row groups, which cuDF refuses together. And a
per-call limit is right only for a scan of one batch, which the rowgroup and sized modes do not
map. #188 filed the device half and was merged here.

**Closed by limits (chain K), and not the way the ticket proposed.** The fix the ticket argued
for kept the limit in the scan and taught each reader to bound its own call; what landed takes
the limit out of the scan altogether, which is the shape `architecture.md`'s limit lowering rule
already described. Below the root the cut is a `GpuLimit` above the scan. At the root there is no
node at all — `unload_input` hands the cut back and `translate` folds it into the unload's
interval, so the validator's refusal of a limit whose only parent is the sink is never reached.
A limited scan's survivors are trimmed to the shortest row-group prefix reaching `n`, because
satisfying the limit stops the scan being scheduled but at tp1-single, tp4-single and tp4-sized
lineitem is one batch of all 49 groups. `GpuLoadParquet.limit` is gone and `CudfScan.limit` is
`(deprecated)` with no slot moved. The four `bug_` cases became agreement cases and passed on
nebius-gpu 2026-10-09, and `tpch/scan-limit`'s five device cells are enabled against the result
golden. `tpch/nested-limits`' five are on too: the zero-column scan that kept them off was
fixed on master first, so #285 was never filed.

<a id="t234"></a>
### #234 — a mid-plan limit is counted twice, by the driver and by its executor, and nothing compares them
**Done by [`limits`](../tasks/limits.md) (chain K); awaiting merge.**

The driver added each consumed batch's rows to `rows_seen` and `settle_limit` read it to stop
pulling from below, while each backend's `LimitStream` kept its own `seen` and decided per batch
whether to drop, forward or slice. Two counts of one stream against one interval, for two
decisions. They agreed, and a drift would have been a LIMIT returning short or reading more than
it needed, with no test to notice. Found by `reports/hacks-audit.md` §8.

**Closed by limits (chain K), and again not as proposed.** The ticket argued for moving the whole
decision to the driver and making `LimitStream` stateless. What landed moves it the other way:
the executor keeps the only input count and every drop, forward and slice decision, and the
driver counts the rows the limit *emits* — a number the lane outcome already carries. The
driver's figure is then a consequence of the executor's decisions rather than a second
computation of them. Two boundaries fell out and are pinned: `fetch 0` is satisfied before any
read, where it used to pull one batch first, and a limit with no `fetch` is never satisfied.
The unload's interval, which only the driver decides, still counts its input.

<a id="t62"></a>
### #62 — a DISTINCT beside an avg or a count is refused at planning
**Done by [`distinct-companions`](../tasks/distinct-companions.md) (chain K); awaiting merge.**

`avg(x), count(x), count(DISTINCT x)` did not plan: the translator refused any aggregate carrying
DataFusion's DISTINCT flag, on both backends.

DataFusion's `SingleDistinctToGroupBy` removes the flag only when every other aggregate is `sum`,
`min` or `max`, because its outer level re-applies the same function and `avg` and `count` are not
their own merge. So q16, q94 and q95 planned and q28 kept the flag.

**Closed by distinct-companions (chain K).** The restriction was DataFusion's, not the shape's:
this engine already separates init from merge, so the outer level merges each companion's state
with ordinary aggregators instead of re-applying the function. A DISTINCT node now lowers to two
aggregate sequences — an inner stage grouping on `(__distinct_arg, keys)` that dedups the argument
and runs the companions' inits, an outer stage grouping on `keys` that runs each DISTINCT
aggregate's non-distinct twin over the deduplicated argument and each companion's state through its
own merge rule. Grouping sets lower too. Two shapes stay refused by name:
[#261](../tickets/complete-coverage.md#t261) for a Welford companion, whose state has no init-form
merge, and [#144](../tickets/complete-coverage.md#t144) for a DISTINCT over two different
arguments. The wire's `AggregateFuncNode.distinct` went with it, marked `(deprecated)` so no field
slot moved. tpcds q28 runs at five modes and `tpch/rollup-distinct` and
`tpch/distinct-functions` joined the corpus. q28 and distinct-functions run on the device at five
modes too, and rollup-distinct's device cells wait on #65.
[#262](#t262) records that those are the lowering's last unrun ones.

<a id="t155"></a>
### #155 — umbrella: join execution through a wider C and FlatBuffers API
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

Every join ran on the frozen surface, and this ticket weighed what that cost. Joins now run as a
session: four `peacock_join_*` symbols and one `CudfJoin` table replace the three old tables, the
recipe choreography and `join.cpp`. Four of its five costs are gone — the build copy, the probe
copy, the per-batch rebuild, and the resident probe keys with their finish join. The fifth, a
symbol per runtime-varying parameter, stands in `architecture.md` ("What the frozen surface costs").

<a id="t152"></a>
### #152 — GpuHashJoin: the build handle does not survive a streamed probe
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

`execute_node` consumed the build handle on the first probe call, so a build side probed by B
batches was needed B times and existed once, and Left and Full had no device path. The session
owns the build table across calls, so nothing is copied and every probe streams on both engines.
Every registry row that carried it ran on the device in plan task 14; none carries it now.

<a id="t153"></a>
### #153 — equi-join residual filter is applied after the outer gather
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

Left, Right and Full masked the residual after padding, so the ON condition acted as a WHERE.
The session decides the residual per key-matched pair before it pads (`join_residual.cpp`), and
the cpu hands it to DataFusion's join. pbench's `left-`, `right-` and `full-join-residual` answer
as DuckDB on both engines at all five modes.

<a id="t80"></a>
### #80 — Anti-join NOT IN three-valued logic + independent DuckDB result oracle
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

No `null_equality` setting gives `NOT IN` its meaning. The planner's rule (`planner/not_in.rs`)
rewrites a `NOT IN` on a filter's AND/OR spine whose operands can be NULL into anti joins that are
exact there; off the spine a nullable `IN` is refused on [#250](../tickets/joins.md#t250). pbench's
seven rows answer as DuckDB on both engines, but `not-in-uncorrelated` at tp4, refused on
[#267](../tickets/complete-coverage.md#t267). The oracle half was [#235](#t235).

<a id="t59"></a>
### #59 — Nullable-key semantics for semi/anti/mark joins
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

The device hardcoded `EQUAL` for anti and mark joins, so it disagreed with the cpu under the SQL
default. Every join type honours `null_equals_null` on both engines now, and `NOT IN` is the
planner's rewrite ([#80](#t80)). The nine `bug_…null_key…` pins flipped to the right answer.

<a id="t215"></a>
### #215 — a left nested-loop join over a predicate the AST cannot take is refused on the device
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

The cross-then-mask path was written for Inner alone. The session splits the condition, runs the
AST-able conjuncts as a conditional join and masks the rest over chunked index pairs, for every
type. pbench's `nl-left-decimal` answers as DuckDB on both engines at all five modes.

<a id="t208"></a>
### #208 — the cpu's cross join answers nothing over a zero-row build side
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

`CrossJoinExec` ended its stream without a batch over an empty build, where the device answered
a zero-row table. The cpu's join now answers one batch per call, a zero-row one where no chunk
came, as the device does. The node pins flipped. `pbench/cross-empty-build` still meets
[#282](#t282) at plan time.

<a id="t207"></a>
### #207 — both backends drop a cross join's projection
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

`CudfCrossJoin` had no projection field and `CrossJoinExec` takes none. `CudfJoin` carries the
projection for all three plan nodes and the session applies it; the cpu wraps the cross join in
a projection. pbench's `cross-projection` answers on both engines at all five modes.

<a id="t190"></a>
### #190 — the CPU backend drops a nested-loop join's projection
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

The cpu passed `None` for `NestedLoopJoinExec`'s projection. It passes the node's now. tpch q11
and q22, tpcds q24 and q54, and pbench's `nl-inner`, `nl-left`, `nl-projection` and
`nl-left-decimal` answer on both engines. q11's and q22's device cells off at tp4 are
[#199](#t199)'s; `like-column-pattern`'s device cells are
[#246](../tickets/joins.md#t246)'s.

<a id="t63"></a>
### #63 — a zero-column placeholder survives the cross join and shifts every ordinal above it
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

The device's hidden `__rowcount__` reached the cross join's output and shifted every ordinal above
it. The plan declares the marker now: a project of `Int8 0 AS __rowmarker__` where DataFusion has
no column, `CudfScan.rows_only` for a scan of none, and a keyless join drops it through its
projection. Validation refuses a zero-column schema and the device an empty project. tpcds q9
answers on the device at all five modes; `scalar-subquery-cross` at tp1, its tp4 cells on
[#199](#t199).

<a id="t212"></a>
### #212 — a build side that emits no batch at all still refuses Right, Full and RightAnti
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

`without_build` refused a lane with no build batch where the answer owed was every probe row.
Both engines answer `set_build(None)` as an empty build: Right and Full pad every probe row,
RightAnti returns it. `without_build`, `feeds_owing_build` and the driver's scatter-drop exception
are gone. tpcds q77 runs past it, its device cells off on [#65](#t65);
pbench's `sparse-build-*` rows answer.

<a id="t173"></a>
### #173 — a finish whose probe produced no keys refuses what it could answer from the build side
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.** The collapse half
was done 2026-08-25, below.

`finish_without_keys` refused Left, Full, LeftSemi and LeftMark, and answered LeftAnti unprojected.
It is gone: a lane that owes rows is finished through the session whether or not a probe batch
came, and the finish answers from the build side and its matched column. The one-call finishing
joins the ticket left open no longer exist, since every type streams.

<a id="t136"></a>
### #136 — GpuHashJoin: build-side match tracking when the probe side streams
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

"Which build rows matched" never crossed the ABI, so the recipe kept probe keys and ran a second
join at the finish. The session keeps a build-matched column across probe calls, set by the pairs
that passed, and the finish reads it. `test_join_session.cpp` pins it over three probe batches
with a zero-row batch between.

<a id="t137"></a>
### #137 — the planner does not drop null join keys before the shuffle
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

Every NULL key hashed to one lane and matched nothing there. The translator puts
`GpuFilter(<key> IS NOT NULL)` under a shuffled side whose unmatched rows are never emitted,
wherever the data can hold a NULL: 74 tpcds plans and tpch q2 and q15 at the tp4 modes, the
cost rise the board accepted. The two halves the ticket set aside, scattering a preserved side's NULL rows and
an adaptive filter, are not filed: no query needs them.

<a id="t159"></a>
### #159 — RightSemi/RightAnti with a residual filter has no cuDF path
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

No swapped `mixed_*` call exists, so the planner refused the shape. The session calls
`mixed_left_semi_join` with the probe as cuDF's left side, or takes the pairs path; the cpu is
DataFusion's own join. pbench's `probe-exists-residual` and `probe-not-exists-residual` answer as
DuckDB on both engines at all five modes.

<a id="t160"></a>
### #160 — nested-loop join supports Inner and Left only
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.**

A mask over a cross product cannot emit the rows an outer or semi form owes. The session answers
all nine types: conditional joins over the AST-able conjuncts with a matched column, chunked index
pairs for the rest. pbench's seven `nl-*` rows answer as DuckDB on both engines at all five modes.

<a id="t220"></a>
### #220 — the cpu's joins answer several batches per call where the device answers one
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md); awaiting merge.**

The cpu handed up DataFusion's chunks one batch apiece, so every node above a join disagreed with
the device's golden. The cpu's join is one stream per lane whose call concatenates what it reads
into one batch, and `ProbingJoin` returns `Option`, so the rule is in the type on both engines.
Every row that carried it ran on the device in plan task 14.

<a id="t154"></a>
### #154 — join.cpp's exit paths deep-copy their output into a fresh table
**Done 2026-10-14 by [`join-backend`](../tasks/join-backend.md), on [`join-session-cpp`](../tasks/join-session-cpp.md)'s session; awaiting merge.** The other eleven sites went with [`exit-copies`](../tasks/exit-copies.md).

`join.cpp` is deleted. The session moves its gathered columns into its output, and
`JoinSession.AProbeHandsItsGatheredColumnsOverWithoutACopy` bounds the peak and the net both ways.

<a id="t145"></a>
### #145 — Refcounted handles: stop copying every partition out of a scatter
**Done 2026-10-09 by [`refcounted-scatter`](../tasks/refcounted-scatter.md), PR #173; awaiting merge.**

`spark_hash_partition` returns one table whose N partitions are already contiguous, and the
repartition arm deep-copied each range out, because a handle owned its memory alone — so every
shuffle copied its whole input a second time, once per aggregate and once per join side.

`TableResult` is now one `shared_ptr` owner and one `column_view` per column, built by `owning`,
`slice`, `select` or `with` (`cpp/src/table_result.cpp`), and the scatter registers N handles that
are row slices of the partitioned table. The input is dropped as soon as `spark_hash_partition`
returns. No ABI change: a handle is still a `u64`. Measured on the card, a four-lane scatter of a
fixed-width table asks the allocator for exactly one input's bytes fewer and peaks at the cost of
partitioning alone (6,973,648 to 4,962,592 bytes); over a string column the peak does not move,
because cuDF's gather inside `cudf::partition` already costs more than the copies did
(`llm-wiki/tasks/refcounted-scatter-detail.md`). The cost taken on: an undrained lane keeps the
whole partitioned table alive, worse under skew, and the driver's model under-reports that
([#265](../tickets/memory.md#t265)).

<a id="t197"></a>
### #197 — the repartition arm still concatenates a child it can only be handed one of
**Done 2026-10-09 by [`refcounted-scatter`](../tasks/refcounted-scatter.md), PR #173; awaiting merge.**

The Hash-repartition arm concatenated `child[0]`'s handles before scattering, and the planner puts
a `GpuCoalesceAllBatches` above the merge feeding an emit, so it is only ever handed one.

The ticket's reason was wrong — the guarantee is the emitter sending one batch a call
(`gpu_backend/emit.rs`), not a coalesce below every emit — and so was its cost: with one handle
the old code moved the table rather than copying it, so the dead branch cost nothing. It is
deleted either way, and the arm now refuses any count but one by name.

<a id="t201"></a>
### #201 — the murmur gate proves a copy of the lane rule, not the rule
**Done 2026-10-09 by [`repartition-keys`](../tasks/repartition-keys.md), PR #169; awaiting merge.**

`murmur_conformance.rs` re-derived the lane rule (seed-42 pre-fill, comet murmur3, `pmod`) in its
own `cpu_partition_ids`, so only that copy was ever held against the device. A drift in the
production copy — a seed, a `%` for `pmod`, a key cast — left the gate green while every cpu lane
assignment moved off the device's and the goldens'.

The gate now calls production `rows_per_lane` (`production_partition_ids`) over the same columns
and compares lane by lane, the local helper is gone, and `pmod_handles_negative_hashes` tests the
production `pmod`. Every key type the task added was proved against the real rule, which is what
made the three deliberate divergences safe to take. `architecture.md`'s "Rehash and the comet
hash" carries the invariant and what breaks it.

<a id="t206"></a>
### #206 — a float or boolean partition key is refused on the device
**Done 2026-10-09 by [`repartition-keys`](../tasks/repartition-keys.md), PR #169; awaiting merge.**

`spark_hash_partition.cu`'s key switch took STRING, INT8-64 and DATE32 and failed at its `default`
on everything else — `unsupported key column cuDF type_id=10` for a double, `11` for a boolean.
Spark hashes a double as its long bits and a boolean as an int, and comet's
`create_murmur3_hashes` does both, so the cpu's lane was defined and the device's was a refusal at
every mode above one lane.

The kernel now has both arms, each proved by a live gate red before it, and the float arm
canonicalizes NaN on both engines rather than hashing its raw bits as comet does —
`architecture.md`'s "Rehash and the comet hash" carries that rule and why.

**Corpus queries:** `pbench/bool-key-group`, all five device cells on. The two float rows
(`float64-key-group`, `float32-key-group`) are commented out on [#243](../tickets/joins.md#t243),
which is the cpu's float equality and not this ticket. `pbench/rollup-small-keys` hashes a boolean
second key and its device cells are off on [#65](#t65), the
grouping-id width.

<a id="t240"></a>
### #240 — a timestamp partition key is refused on the device
**Done 2026-10-09 by [`repartition-keys`](../tasks/repartition-keys.md), PR #169; awaiting merge.**

`spark_hash_partition.cu`'s key switch had no
`TIMESTAMP_{SECONDS,MILLISECONDS,MICROSECONDS,NANOSECONDS}` arm and failed at its `default`, while
Spark and comet hash a timestamp as its `i64` value, so the cpu's lane was defined and the
device's was a refusal. The kernel's own comment claimed timestamps were covered and the switch
said otherwise.

Both halves landed: the wire carries the four `Timestamp` variants (an fbs append) and the kernel
bit-casts each unit to `INT64` under a live gate.

**Corpus queries:** `pbench`'s `timestamp-ms-key-group`, `timestamp-us-key-group` and
`timestamp-ns-key-group`, all five device cells on each — which is what proves the key itself
hashes. `timestamp-s-key-group` is off on [#264](../tickets/complete-coverage.md#t264): it reaches
the aggregate through `arrow_cast`, and the device refuses a group key that is not a bare column.
`ts-key-join` is off on [#152](#t152) and [#220](#t220).
tpch and tpcds have nothing here; they use `Date32`.

<a id="t95"></a>
### #95 — a decimal partition key is refused on the device
**Done 2026-10-09 by [`repartition-keys`](../tasks/repartition-keys.md), PR #169; awaiting merge.**

`spark_hash_partition.cu`'s key switch failed with `unsupported key column cuDF type_id=27`, while
the cpu's comet hasher took the decimal — a refusal on one side only.

**The fix is not the one this ticket used to propose.** Threading logical precision through the
partition FFI was rejected by decision D2: cuDF's `data_type` carries no precision and the loader
widens every decimal to Decimal128, so the kernel cannot pick comet's width itself. Instead **both
engines hash 16 little-endian bytes of the unscaled value** — `rows_per_lane` casts each decimal
key to `Decimal128(38, s)` before calling comet, and the kernel hashes the same 16 bytes of the
`__int128_t`. No wire field, no `partitioning.hpp` change, no FFI change, and a decimal's lane no
longer matches Spark's at precision ≤ 18, deliberately.

**Corpus queries:** `pbench/decimal15-key-group` and `decimal38-key-group`, all five device cells
on; `decimal15-key-join` is off on [#152](#t152) and
[#220](#t220), not on this. Eight tpch and tpcds rows carried `95` and no
longer do — `tpcds/q24`, `q37`, `q75`, `q82` and `tpch/q2`, `q10`, `q15`, `q18`. On six of them
`95` could never have been the blocker: `q24`'s cpu side is off on #190 so no device cell is
declarable, and the other five have `gpu_tp1_single` off too, where one lane hashes nothing. On
`tpcds/q37` and `q82` it was real, at the three tp4 modes — both group on a decimal
`i_current_price` — and is not now. Every one of the eight keeps a ticket that does explain its
off cells; dropping the tag is not a claim that any of them passes.

<a id="t189"></a>
### #189 — the shuffle cannot hash a rollup's grouping-set id
**Done 2026-10-09 by [`repartition-keys`](../tasks/repartition-keys.md), PR #169; awaiting merge.**
All 24 cells are on and no registry row carries this ticket.

A ROLLUP, CUBE or GROUPING SETS aggregate that shuffled was refused on the cpu — `Unsupported data
type in hasher: UInt8`; the tp1 modes do not shuffle and always passed. `shuffle_below` copied
DataFusion's `FinalPartitioned` hash keys, `__grouping_id` among them, and comet's murmur3 had no
unsigned arm. Hashing the id was wrong in itself: the two engines' ids differ in type and bits
([#65](#t65)), so a subtotal row would have landed in different
lanes.

Two independent fixes, and the ticket needed both. `drop_grouping_id` takes the id's ordinal out
of `Shuffle::ByHash`'s keys where the aggregate has grouping sets, so each (keys, id) group stays
whole in one lane — hash keys a *subset* of the group columns, the merge still grouping on the id.
That turned on 18 cells over `tpch/rollup-over-join`, tpcds q5, q18, q22, q80 and
`pbench/rollup-small-keys`. The other 6, `pbench`'s `uint-key-group` and `uint-key-join`, reached
the same refusal by a plain unsigned user key and wanted the unsigned arm itself, which the same
task added. tpcds q77 never met this ticket: [#212](#t212) is all that holds
it.

<a id="t259"></a>
### #259 — pbench landed with every device cell off, and nothing owns running them

[`pbench`](../tasks/pbench.md) committed a third dataset and 56 corpus lines with **no gpu cell
enabled and not one run** — correct at the time, because shad-gpu was off the network for the whole
task and the plan isolated the device work into a step that never happened. What is missing is an
owner for that step. The recipe lives in `pbench-impl.md` and `pbench-detail.md`, and the archive
rule deletes both at merge, so without this ticket it goes with them.

Three pieces, and the first is the one that otherwise never lands:

- **`int8-key-group` does not exist at all** — no `.sql`, no registry row, no corpus line, no
  ticket. It was held back because it is the one row the table expects to pass, so landing it with
  its cells off would have had to name a ticket that does not exist (the registry requires one for
  an off cell). It arrives with the cycle that proves it.
- **16 tp1 gpu cells nobody turns on.** [`repartition-keys`](../tasks/repartition-keys.md) says
  "pbench's key-type rows' **tp4** device cells turn on where they pass", so the tp1 cells of
  `bool-key-group`, `decimal15-key-group`, `decimal38-key-group`, the three `timestamp-*-key-group`
  rows, `rollup-small-keys` and `uint-key-group` sit off under a tag that task will leave in place.
  That is exactly the condition [`stale-cells`](../tasks/stale-cells.md) exists to clear, recreated
  behind it.
- **The rest of the gpu cells**, which the later tasks do own: `join-backend` for the join rows,
  `repartition-keys` for the key-type rows at tp4.

**Fix proposed:** one `build-test-shadgpu.sh` cycle filtered to `gpu_pbench_`, plus
`PCK_WRITE_GPU_RESULT=1` so the answers reach `gpu-result.txt` and meet DuckDB. Each cell is then
enabled if it passes, or carries the ticket it fails on. The same card closes
[#235](#t235)'s last step and [`stale-cells`](../tasks/stale-cells.md)'s 16 cells, so one visit
settles three things. The record that nothing was run is durable in the section comment at the head
of pbench's block in `corpus_cases.inc`; this ticket is the part that says whose job it is.

**Closed 2026-10-08.** One cycle on nebius-gpu's L40S under cuDF 25.02 ran every runnable pbench
gpu cell with `PCK_WRITE_GPU_RESULT=1` and settled each on what it measured: 30 on, 98 off with
the ticket each failed on, 157 never runnable because a gpu cell needs a cpu cell at its mode.
`int8-key-group` landed and passes at all five. Fourteen of the sixteen tp1 cells are on; the two
of `rollup-small-keys` are off on [#65](#t65), the first corpus cell to reach
that ticket on a device. `gpu-result.txt` is golden 18 of 18 and every section of it agrees with
DuckDB. The rest belong to `join-backend` (#152, #220, #63) and `repartition-keys` (#95, #206,
#240, #189), as this ticket said.

<a id="t237"></a>
### #237 — a mark or right-semi join's projection prints under the wrong names
`projection_field` (`plan_text/node_text.rs`) names each ordinal from build++probe, but a join
projects its type's own output: build and `mark` for LeftMark, probe alone for RightSemi and
RightAnti. The ordinal is right and the name beside it is not.

Seen in tpcds q10, q35, q45 (LeftMark: `mark` printed as a probe column) and q58, q83 (RightSemi:
probe columns printed as build ones) — 80 fields over the 5 `plans.txt` goldens. No answer is wrong; a
reader resolving a column by the name it is printed under takes the wrong one. The fix is to name
them from the join's own output schema, then regenerate.

**Done.** `projection_field` names each ordinal by the output column it becomes — the node's own
schema at that position — so no join type's emitted table is re-derived in the renderer.
`plans.txt` and the `cpu.txt` sections regenerated (q10, q35, q45, q58, q83; names only). Pinned
by `plan_text::tests::a_mark_join_names_its_mark_in_its_projection` and, over every golden, by
`planner::tests::join_projection_names`, which rebuilds each join's output from its children.

<a id="t236"></a>
### #236 — a null decimal literal renders as `None,23,8` in the plan text
`literal_text` (`plan_text/expr_text.rs`) handles `Decimal128(Some…)` and `Decimal256(Some…)`
only; a null one falls to DataFusion's `Display`, which prints `{v:?},{p:?},{s:?}`. Every
other null prints `NULL`.

Seen in tpcds q90 (`` CASE WHEN pmc@1 = 0 THEN `None,23,8` … ``), 5 `plans.txt` and 2 `cpu.txt`
goldens. No answer is wrong; a reader of the text cannot tell the value is null. The fix is a
`None` arm printing `NULL`, then regenerate.

**Done.** `literal_text` prints a null `Decimal128`/`Decimal256` as `NULL`; `plans.txt` and the
`cpu.txt` sections regenerated (q90). Pinned by
`plan_text::expr_text::tests::a_null_decimal_literal_prints_as_null_at_either_width` and
`plan_text::tests::a_null_decimal_literal_prints_as_null`.

<a id="t235"></a>
### #235 — no independent oracle checks the result goldens

Every answer the corpus checks is checked against DataFusion or against our own goldens, which
our cpu engine wrote. A defect DataFusion shares with us — a limit it drops (#166), `NOT IN` over
NULLs (#80) — passes every tier. DuckDB answers exist only for the hand-written bare-cuDF
gtests at sf40 (`testdata/gen_duckdb_goldens.sh`, `cpp/tests/gpu/test_tpch.cpp`), never for the
engine's corpus.

**Corpus queries:** every section of `testdata/goldens/{tpch,tpcds}.sf1/mini.result.txt`: 120
queries, 4 of them a fingerprint over the 262144-byte cap and 4 not enabled.

**Done 2026-10-08 by [`duckdb-oracle`](../tasks/duckdb-oracle.md), PR #167; awaiting merge.** A
DuckDB golden sits beside each result golden and a Rust case per corpus line compares them. The
generator and both `duckdb-result.txt` files landed 2026-09-28; the `duckdb_oracle` argument, the
comparator, the over-cap fingerprint, the helpers' negative tests and the three `ALL` tests landed
with the task. The device cycle ran last, on nebius-gpu rather than shad-gpu — both hosts were
down while the task was built, and the human's host override routed it — so it used a plain
`rsync` to bring the files home rather than `--pull-results`, which ssh-es to shad-gpu. It
recorded 26 sections at cuDF 25.02 into `testdata/goldens/{tpch,tpcds}.sf1/gpu-result.txt`, and
every one compared green: 13 cells on `duckdb_exact`, 12 on `duckdb_approx`, 1 on
`duckdb_fingerprint`, none declining to compare. No divergence, so none is owed a ticket.

Measured by the first run (2026-09-28), over every section both files hold: no row count, string
or NULL differs. tpch 39 queries: 22 identical, 6 differ in column names only, 5 in float or decimal
digits, 6 not compared. tpcds 99: 53 identical, 12 names only, 3 formatting only, 10 digits, 1
empty answer, 2 not compared, 18 answered by DuckDB alone. `round(x, 2)` (q2) agrees on the cpu;
no tie under a LIMIT and no NULL-order difference appeared; turning DuckDB's integer division off
changes only the typing of two decimal divisions (q2, q61), no value.

The divergences, and the oracle each line carries:
- **Column names** (18 queries). DataFusion names an unaliased expression by its qualified text
  (`sum(lineitem.l_quantity)`), DuckDB by its own (`sum(l_quantity)`). Compared by position.
- **Decimal `avg` and division truncate at a fixed scale.** We follow DataFusion's rule, a decimal
  cut (not rounded) at its declared scale; DuckDB answers a double. On its own it is formatting
  and `duckdb_approx` covers it — tpch q1's `avg_qty` is `25.522005` against `25.522005853…`.
  Inside an expression the truncated intermediates compound past that tolerance, which is
  **#251**: tpcds q58, q61 and q66, each a `duckdb_divergent(251, …)` line.
- **Float last digits.** Floating sums and Welford `stddev`/`var` reassociate: tpch q14 and
  shuffle-stddev, tpcds q39, below 1e-13.
- **An empty answer.** `tpcds/q17` renders with no header on our side, the cpu emitting no batch
  (#205), so its column names and types go unchecked; DuckDB prints them. Equal as zero rows, so
  the line was `duckdb_divergent(205)` — no positions, a row-level divergence — and went back
  to `duckdb_exact` when empty-sorts closed [#205](#t205).
- **Queries only DuckDB answers** (18, tpcds): the window queries our planner refuses (#143),
  q27 and q72 (#23), q28 (#62). Not compared.
- **Queries over the cap on both sides** (4): tpch q16, anti-join, filter-project, semi-join.
  Both writers hold a fingerprint instead of the rows and the line says `duckdb_fingerprint`;
  measured identical on both sides, hash included. **Not enabled on ours**: tpch q11 and q22,
  tpcds q24 and q54 (#190), each `duckdb_none` until the task that turns their cells on.
- **A real divergence** is a ticket, and its line in the declared list names it.

<a id="t191"></a>
### #191 — the device exports Int16 for an extracted year the plan declared Int32

`tpch/q8` at `tp1-single`: `the exported stream is not the sink's rows: expected Int32 but found
Int16 at column index 0`. That column is `o_year`, an `extract(year from o_orderdate)` — DataFusion
types it `Int32` and the device answers `Int16`.

**Not [#187](../archive/archived-tickets.md#t187), and merging them would lose the distinction.** That one is the
device *widening* a decimal, to 38 whatever the declaration says. This is the device *narrowing* an
integer, to the natural width for a year rather than to a maximum. Opposite direction, different
type family, and a fix for either says nothing about the other.

Not new behaviour either, only newly reached: `extract_year -> INT16` was already on record as a
place where the DataFusion type is an imperfect proxy for the cuDF one. What is new is a corpus
query whose unload sees it.

**Done 2026-09-17 by `date-part-return-type`, PR #161; awaiting merge.** The `date_part` arm of
`build_column_scalar_fn` (`expr.cpp`) casts cuDF's component to the wire's `return_type` when
the two differ, and refuses a non-integer one by name. Three plan-executor cases
(`ProjectDatePart{Year,Month,Day}IsInt32`), three node-level schema cases
(`a_date_part_{year,month,day}_holds_the_int32_the_plan_declares`, `exec_schema_cases.rs`) and
`a_date_part_answers_in_its_declared_type` (`exec_cases.rs`) hold it. `tpch` q7, q8, q9 at
`tp1-single` now run the whole device plan and stop at [#220](joins.md#t220); `191` is on no
registry row. The alternative — DataFusion declaring what cuDF produces — is
[#239](complete-coverage.md#t239).

<a id="t181"></a>
### #181 — the GPU backend reaches `unreachable!` on every Inner join

`gpu_backend/backend.rs:136` calls `per_call_join_type` for every `NodeRef::Join`, and that
function is total only over the streaming family, so an Inner join lands on
`unreachable!("Inner needs no finish pass")` at `nodes/join.rs:586`.

The CPU backend does not, and the difference is one guard: `cpu_backend/join.rs:76` returns on
`capability.answers_in_one_call()` before asking which per-call type a finish pass would need. A
join that answers in one call has no finish pass to type, so asking is the bug rather than the
answer being missing.

It is why no ordinary join runs on a device in this mode: 72 of T18's 88 device cases, over 15
queries at all five modes — tpch q3 q10 q12 q14 q15 q19, tpcds q3 q15 q37 q42 q43 q52 q55 q82
q96. Those rows carry `#181` on their gpu columns.

**Done 2026-09-28, found already fixed.** `gpu_backend/backend.rs` now reads
`answers_in_one_call()` first and asks `per_call_join_type` only for a join that has a finish,
the same guard as the cpu's. Inner joins run on the device: tpcds q37, q82, q84, q85 and tpch
q17, q19 are enabled at `gpu_tp1_single`.

<a id="t45"></a>
### #45 — q24 GpuHashJoin: 'Unary cast type must be fixed-width'
A join-key cast targets string; cuDF's unary cast rejects non-fixed-width. Diagnose the
emitted cast and handle string keys by hashing rather than casting
(`cpp/src/operators/join.cpp`).

**Done 2026-09-28, found already fixed.** The cast was q24's residual filter, never a join key,
and `expr.cpp`'s cast arm returns a string→string cast unchanged. Since utf8-everywhere, q24's
residual (`c_birth_country != upper(ca_country)`) carries no cast at all. q24 stays off on #190
and #95.

<a id="t192"></a>
### #192 — tpcds/q64 needs 13 GB of host memory and no budget stops it

ONE mode measured — 11.2, 12.3, 12.7, 12.9, 13.1 GB on a 15 GiB host, alone at `--test-threads=1`,
stopped rather than finished, and which mode is not recorded. All five are disabled by decision
rather than by measurement, and not re-run.

Context rather than the reason for that scope: the plan is the corpus's largest at 399 nodes and 102
`GpuCoalesceAllBatches` over 37 Inner joins, and its `estimated_max_resident_size` sums per mode to
35.5 and 35.9 GB at the tp1 modes against 64.8 to 65.4 GB at the tp4 ones. That model counts
DEVICE-resident bytes where 13.1 GB is host RSS from a `CpuBackend` run — not the same quantity.

Nothing refused it because the corpus tier passes no budget: `run_cpu` calls
`executor::run(tree, &ctx.task_ctx(), None)`. Enabling it is a decision about every run
of that tier — 13 GB SIGKILLs a runner as an infrastructure failure, not a test failure.

**Done 2026-09-28, by `utf8-everywhere` (#183), merged 2026-09-21 as PR #158.** The fix report
(`reports/bugfix-proposals/192-proposal.md`, `-review.md`) traced the 13 GB to arrow 54's
`Utf8View` buffer lists: each `take` copies a column's buffer list and each `concat` sums them,
along q64's seventeen-join build chain. The columns were views only because DataFusion's
`schema_force_view_types` declared them so; utf8-everywhere turned it off. Measured on the cpu
under a 12 GB cap: every mode matches DataFusion exactly, peak RSS 277 MB to 874 MB, 5 to 6 s.
q64's cpu cells are enabled at all five modes with their goldens written.

<a id="t183"></a>
### #183 — the device exports Utf8 where the sink declares Utf8View

`GpuUnload lane 0: … column types must match schema types, expected Utf8View`: DataFusion's
parquet option `schema_force_view_types` (default on) declares every string a view; cuDF has none.

**Done 2026-09-16, by `utf8-everywhere` on branch `ENS-utf8-everywhere`; merged 2026-09-21 as PR #158 (`9f678e9d`).** The `ParquetFormat`
in `read_table` (`lib.rs`) has `with_force_view_types(false)`, and `plan/validate.rs` refuses any
view type in a node schema, a literal, a cast target, a binary's type or a scalar function's
return. The 76 string-class queries of
[`reports/sink-divergence.md`](../reports/sink-divergence.md) were re-run at `tp1-single`: no
sink showed a string, three cells are enabled (`tpcds/q84`, `tpch/nested-loop-join`,
`tpch/shuffle-stddev`), four ran the whole device plan clean but have no cpu cell (#163), and
the rest fail on the next thing in line — #187 (41), #191 (2), #185 (13) and #220 (13), opened
here. `183` stays on a row only where the other four modes have no ticket yet.

<a id="t213"></a>
### #213 — a golden regeneration can publish a file missing another writer's section
`corpus_golden::merge_section` locks the inode it opened and `publish` renames a staged sibling
onto the path, so a writer that opened before another's rename holds a lock on the old inode,
reads stale text, and publishes without the other's section.

Seen once on `ENS-empty-build`: a whole-corpus `UPDATE_CANONICAL=1` run published
`tp4-single-mini.cpu.txt` without q16's section while its `.cost.txt` kept it; refilled with
`PCK_UPDATE_SECTIONS=1 … --exact cpu_tpch_q16_tp4_single`. The doc on `merge_section` says the
read inside the critical section prevents exactly this, which holds only while the path keeps
one inode. A fix is a lock on a sibling lock file rather than on the file the rename replaces,
or an open-after-lock. Test infrastructure, not the engine: no cell, no golden's content is
wrong once the regeneration is re-read, which is why the rule to read a regeneration's diff exists.

**Done 2026-09-25.** `merge_section` now locks the golden's directory, which the rename never
replaces, and reads the file under that lock. The same lock serializes `publish`'s staged sibling,
whose name carries only the process id. Held by
`concurrent_merges_into_one_file_keep_every_section` (`test_support/corpus_golden/tests.rs`):
sixteen writers into one file over twenty rounds, red before the fix (15 of 16 sections lost in
round 0) and green after.

<a id="t187"></a>
### #187 — the device widens a decimal the plan declared narrow

`expected Decimal128(15, 2) but found Decimal128(38, 2)` at the unload: cuDF's type is
`{type_id, scale}` and carries no precision, so `to_arrow_schema` wrote the width's maximum, 38,
whatever the plan declared.

**Done 2026-09-17 by `decimal-precision-at-export`; merged 2026-09-21 as PR #159 (`813acc18`).**
`peacock_result_from_handle` now takes one `int32` precision per column; `unload` fills it from
the sink's `Decimal128(p, _)`; `export_table_to_ipc` writes it onto the imported Arrow schema
before the batch is imported, on cuDF 25.02 and 26.02 alike. No cast, no relabel on the Rust
side. A fixed_point that is not DECIMAL128 at export is a refusal naming the column.

Rolled out at `tp1-single` over the survey's 53 decimal queries: five enabled
(`tpch` aggregate-groupby filter-project shuffle-additive, `tpcds` q37 q82); the rest reach the
next cause and carry it — #185 (24), #220 (10) or #163 (14, cpu off). `187` stays on
`tpch/filter-project` alone, whose other four modes were never run and have no other ticket.

<a id="t163"></a>
### #163 — `avg` declares its count state UInt64 and both engines produce Int64 — nowhere is a declared type derived from its producer

`decompose` typed each state column from DataFusion's `state_fields()`, the layout of an
accumulator this engine does not run: `avg` and Welford declared their count `UInt64` where both
engines' `count` is `Int64`, and `avg`'s `$sum` at the input type where `sum` widens a decimal.
On the cpu `check_state_layout` refused at construction, which is what kept 23 corpus rows off
both engines. The finalize had the same gap from the other side: arrow typed the decimal `avg`
divide wider than the declared output and `declared_as` refused it.

**Done 2026-09-17, by `aggregate-state-types` on branch `ENS-aggregate-state-types`.** State
columns are typed by `PlanAgg::state_type` (`plan/aggregates.rs`); the cpu's Welford init casts
DataFusion's `u64` count to `Int64` in a second stage; `merge_m2` reads and emits `Int64`; the
decimal `avg` finalize divides the sum at its own scale and casts the quotient to the declared
type. Pinned green by `plan::aggregates::tests`, `cpu_backend::tests::state_types` and the three
former `bug_` cases in `gpu_tests/aggregate_cases.rs`.

<a id="t49"></a>
### #49 — Test crates bake CARGO_MANIFEST_DIR for testdata
**Priority: low**

Some tests read testdata through `env!("CARGO_MANIFEST_DIR")` instead of `testdata_root()`,
so they only find their data where the build tree stood.

It matters because a test binary is built on one host and run on another: remote CPU runs ship
binaries, goldens and data but never source, so a compile-time path is a path the remote does
not have. `tests/common/mod.rs testdata_root()` solves that by honouring `PEACOCK_TESTDATA_DIR`
first, which `build-test.sh` sets for remote runs. The residual is the crate's own unit tests
— five files under `peacockdb-core/src/` reaching `tpch.minimal`: `planner/memory_estimation.rs`,
`scan_mapping/parquet_meta.rs`, `plan_text/tests.rs` and `translator/{tests,schema_tests}.rs` — which is
exactly why a remote CPU host needs a `/media/data/peacockdb` symlink and why `--gpu` runs,
which set the env var, do not.

The sweep is not the one the integration tests got: a unit test cannot reach
`tests/common/mod.rs`, so the fix is a `#[cfg(test)]` helper in `src` honouring
`PEACOCK_TESTDATA_DIR` with the same fallback, and the two spellings then have to be held to
each other or they are the drift this ticket is about one layer down.
`test_ci_coverage.rs` and the wiki reader in `planner/tests/plan_goldens.rs` are not this: their
`CARGO_MANIFEST_DIR` resolves the repo root to read committed source, not testdata, and no env
var should redirect that.

**Done 2026-09-11, by task 4 of chain `ENS-drop-mode-name` (`test-layout.md`, slice 3).** The
crate has one testdata root, `test_support::testdata_root()`, honouring `PEACOCK_TESTDATA_DIR`
with the compile-time fallback; the five `src` files call it and `tests/common/mod.rs`'s
`testdata_root()` delegates to it, so there is no second spelling to drift. `git grep
CARGO_MANIFEST_DIR -- peacockdb-core/src` finds nothing. `cost-report`'s four testdata sites stay
as they are: that crate's tests run where the source is and are never staged, which is the case
this ticket was about.

<a id="t198"></a>
### #198 — a typed NULL inside an AST expression is a typed zero on the device

`ScalarValue.is_null` is read in `build_scalar` (`expr.cpp:456`) and assumed `true` in
`build_expr`'s ten literal arms (`:158`), so which answer a literal gives depends on which
path evaluated it.

`CASE` and `LIKE`, which `is_ast_able` refuses, reach `build_scalar` and are null. A bare
literal is null only where `build_column` sees it first: a project asks `is_ast_able` before
`build_column`, so `NULL::BIGINT` in a select list is a column of zeros. `col <op> NULL::T` for
a numeric `T` matching the column reaches the bug too. In arithmetic that is a wrong value; in a
comparison it is a wrong **row count**, since `col = NULL` is true wherever `col` is 0 and SQL
says the row does not survive.

No cell was disabled against this — it was a wrong answer inside cells that pass. Fixed by
`tasks/typed-nulls.md`, which removed the second scalar builder rather than correcting it;
that spec's premise that a bare literal short-circuits to null was false, as the second pin
showed. The two `bug_` pins in `gpu_tests/exec_cases.rs` went red on the device once
`build_expr` delegated to `build_scalar`, and were deleted in that change; the gtests
`Literals.*` in `test_plan_executor.cpp` assert the right answer in their place.

**Done 2026-09-12, by task 11 `typed-nulls` on branch `ENS-typed-nulls`** (commits `097148f8`
and `4bc848a5`). `build_expr`'s literal arm delegates to `build_scalar` through
`ast_scalar` and a `cudf::type_dispatcher` downcast; `literal_is_valid` is the one reader of
`ScalarValue.is_null`. Pinned green by the seven `Literals.*` gtests in
`cpp/tests/gpu/test_plan_executor.cpp`.

<a id="t175"></a>
### #175 — an empty build side leaves three join types owing rows they cannot make
`empty_build_answers_nothing` decides what a lane answers when its build side produced no batch.
Six types owe nothing and end the lane; Right, Full and RightAnti owe their probe side.

The route the corpus took here was the scatter: `driver/partitioned.rs` dropped every empty
scatter output, and one lane later the join was told its build side did not exist. Answered on
`ENS-empty-build` — the index marks the lanes that feed the build child of a join whose type
owes rows, the scatter keeps their typed zero-row table, and the join computes the pad or the
probe rows over it (`join.cpp` on the device, DataFusion's join on the cpu). Corpus reach was
tpch q16 and tpcds q77, never q21: q16's three tp4 cells are enabled, and q77's stay disabled on
[#212](../tickets.md#t212), because its Right outer's build side emits no batch at all rather than an empty
one. No registry cell names this ticket now. The three `without_build` pins moved to #212.

**Done 2026-09-12, by task 12 `empty-build` on branch `ENS-empty-build`** (commits `943eb21e`
and `04688b03`). Proved on the cpu against DataFusion by
`a_right_join_with_an_empty_build_pads_every_probe_row` and its RightAnti sibling
(`tests/end_to_end/dimensions.rs`), and on the device by
`right_over_a_zero_row_build_pads_every_probe_row` and
`right_anti_over_a_zero_row_build_keeps_every_probe_row` (`gpu_tests/join_cases.rs`, run
`20260912T140917-414448`); tpch q16 enabled at its three tp4 cpu cells.

<a id="t194"></a>
### #194 — the cost gate's git baseline ignores which section it was asked for

`base_total` (`cost-report/src/main.rs:1623`) reads a base-side total two ways. The directory arm
passes `section` to `entry_total`; the git-ref arm — the one every PR uses — calls
`read_total_str` on the whole file and drops it. `read_total_str` returns the FIRST
`peacockdb_cost=` in the text, so every section of a per-mode `.cost.txt` is compared against
whichever query sorts first in that file.

Legacy goldens are one file per query, so `section` is `None` and the two arms agree. The
batch-partitioned per-mode files hold ~60 sections each, and there the gate is comparing unrelated
queries. On `tpcds.sf1/bp-tp1-single-mini.cost.txt` the reported deltas run -99.6% to +341.3%
against `q2`'s 737,382,823 — three below -90%, three above +200%, none of them a cost change.

Every bp row on PR #135's cost widget is this. The new-side totals are correct; only the baseline
is wrong, so nothing is mis-measured in the goldens themselves.

Fix: the git arm takes the same `entry_total(text, section)` path as the directory arm. A test that
the two arms agree on a multi-section file is what would have caught it.

**Done 2026-09-08, by commit ca5c34d2.** Both arms take `entry_total(text, section)`, and
`both_base_arms_read_the_same_section_of_a_multi_section_file` builds a two-section golden and
asserts the directory arm and the git arm return the same number for the section that is not
first. Archived here when the ticket was found open with the fix already in the tree.

<a id="t110"></a>
### #110 — Retire the all-at-once GPU executor
Remove `executors/all_at_once_gpu_executor.rs` → `peacock_execute` FFI (whole-plan, no
per-node stats), migrate or drop its 5 smoke tests plus the lifecycle test, and drop the
FFI symbols from `cpp/include/peacock_gpu.h` / `cpp/src/gpu_executor.cpp` (and
`execute_plan.cpp`). Its stated blocker — a common `Executor` trait — has landed, so this
is unblocked pending full_table/partitioned covering all needs.

**Done 2026-09-08.** The all-at-once executor, `peacock_execute`, `execute_plan.cpp` and
the recursive arm of `execute_node` are gone with the other five legacy modes; `execute_node`
is now only the resolver that hands an operator its next already-resident input.

<a id="t103"></a>
### #103 — GPU SIGSEGV: shuffle_stddev tp8-standard (Welford N-way merge)
`gpu_partitioned_tpch_sf1_shuffle_stddev_partitioned_tp8_standard` segfaults (139) or fails as a contained
`vector::reserve` Err on shad-gpu. Nondeterministic; reproduces at 12 GiB and 120 GiB, so
not budget-related. Inside `execute_instrumented`, upstream of golden compares; tp1 never
crashes. Suspect the 8-way Welford M2 merge (`cpp/src/operators/aggregate.cpp`).
**Fixed and the test is back**, 2026-08-21. The cause was `OutBuild` in
`cpp/src/operators/aggregate.cpp` carrying default initializers on its last fields only: the
Final-mergeable arm filled the struct by name and left `res` — an index into the results vector —
uninitialized, so it read whatever the stack held. That accounts for every symptom: two
signatures from one input, a budget that changed nothing, and tp1's immunity, since tp1 plans
`Single` and never enters that arm. Found when a new merge arm wrote the same shape and turned
the latent read into a segfault on its first call.

`gpu_case!(tpch, 1, shuffle_stddev, partitioned_tp8_standard, golden_approx_std)` is enabled
again after 20 consecutive green runs on shad-gpu, and `common/gpu_cases.inc` names this ticket
beside it: if it flakes again, reopen this rather than filing a new number.
<a id="t151"></a>
### #151 — the per-node benchmarks measured the engine with no RMM pool

`peacock_gpu_benchmarks` times the engine through the FFI, and the engine installs no device
resource ([#148](../tickets.md#t148)) — so every intermediate it allocated was a
`cudaMalloc`/`cudaFree` round trip, and a node's `time_us` included that. The C++ gtest binaries had stopped
measuring it, so the two families of numbers in the tree were taken under different
allocators, and the per-node records charged a node for the default resource — worst exactly
where its output is largest.

**Landed as the fallback, not the fix.** [#148](../tickets.md#t148) stays open on its own
terms: it also makes a shipping query faster, and it carries a second decision about
`gpu_memory_limit`. Instead:

- The sizing rule moved to `cpp/include/peacock/rmm_pool.hpp`, shared rather than copied —
  `multi_gpu.cpp` takes its 85/95 from the same constants. Header-only, because four gtest
  targets link `cudf::cudf` and gtest but not `peacock_gpu`.
- `peacock_install_rmm_pool` reports the OUTCOME, not success: a pool, or a pool that could
  not be built. Before it a failed reservation was indistinguishable from an ordinary run.
- It lives in `libpeacock_gpu.so` though no shipping query calls it. A test-only shim DSO
  would leave production untouched, but the build sets no `-fvisibility=hidden`, so rmm's
  current-device-resource state could be duplicated across DSOs — a green run that fixes
  nothing.
- Idempotency is in C++ alone, not a Rust `OnceLock`: one guard, on the side that owns the
  resource. Rebuilding would drop a resource live allocations still point into, and 127
  `#[test]`s in one process is the shape that finds it.
- Records carry `allocator=` beside `build_profile=` and `sync_floor_us=`, and the harness
  asserts both before it measures anything: a time taken without a pool, or from a
  non-release build, is an invalid comparison, so it is refused rather than written.

**Re-swept, all 127 records, every one faster**: median -9.6% on `total_us`. The move is not
uniform, which is the whole point — `GpuScanExec` -5.3% (parquet read, few intermediates)
against `GpuProjectExec` -53%, `GpuHashJoinExec` -51%, `GpuFilterExec` -46%,
`GpuAggregateExec` -30%. The old records were wrong about the SHAPE of a plan's cost, not
only its scale.

They were also stale for the smaller second reason this ticket carried — measured before the
scatter stopped opening a timed region of its own — so a part of that move is not the
allocator. Measured then at -2.5% median on repartition nodes and -0.6% on whole records, it
cannot account for -50% on joins. Both halves are now settled by one sweep.

**Done.** The pool is now the only way the benchmarks run — there is no switch to turn it
off and no outcome but a pool that the harness will record.

### #173 (done half) — a collapse of nothing answers with a table that has no columns

The finish half is done too, as [#173](#t173) above, which holds the anchor.

`GpuCoalesceAllBatches` over a lane that received no batch returns a handle whose table carries
zero columns, so the export decodes a batch whose first column is out of bounds.
`cudf::concatenate` of an empty view list has no schema to preserve, and the node's declared one
is not reachable: `PlanNode.output_schema` exists on the wire but the recipe writer leaves it
`None` (`recipe/writer.rs:102`, `:131`), which `WRITER_DIFFERENCES` records with the reason that
nothing on the C++ side reads it.

Decided rather than filled in: an empty lane emits nothing, on both backends, so the arm is
unreachable from a correct driver and `node_session.cpp:302` throws on a zero-input collapse
instead of answering with a schemaless table — the same shape as `execute_one`'s
consumed-equals-provided check. Putting the schema on the wire for this one arm would move all 16
digests in the payload golden to serve a case that no longer happens.

Closes when the throw is in, a device test proves it goes red, the CPU executor emits nothing for
an empty lane as the GPU one does, and the `WRITER_DIFFERENCES` reason says the arm that would
have read a schema is now a refusal.

**Done 2026-08-25**, by 462e018: the zero-input collapse throws, a device test constructs it
through the ABI and shows it red, the CPU executor emits nothing for an empty lane as the GPU one
does, and `WRITER_DIFFERENCES` records that the arm which would have read a schema is now a
refusal.

<a id="t135"></a>
### #135 — Column ordinals are enforced only by cuDF's `at()` and the final result
Every column reference in the IR is an ordinal into the child's output table, and almost nothing
checks them. Two concrete gaps.

(a) `TableResult` is a `cudf::table` plus a name vector with no invariant that the two have the
same length, and the six sites indexing names use `operator[]` — so a short vector is undefined
behaviour, not an exception. `filter.cpp` ~L42 reads `fv.column(idx)` and
`input.column_names[idx]` in one iteration and only the first is checked; it happens to run
first. Assert `num_columns() == column_names.size()` where `TableResult` is built. (b) Nothing
checks a child produced its columns in the order the plan assumed. Per-node bytes come from the
plan's schema on both engines by design (`logical_size_from_schema`, single-sourced so they
cannot drift), so a node emitting the right count in the wrong order yields identical numbers
everywhere and surfaces only at the root; a per-node type check in the GPU tiers closes it. Also
there: `expr.cpp` ~L349 returns `type_id::EMPTY` for an out-of-range ColumnRef instead of
throwing, turning a bad ordinal into a confusing type error further along.

Closed 2026-08-19. The batch-partitioned planner now checks every column reference's name against the field at its position, so the class is caught at plan time for that mode; the C++ items above are carried by [#164](../tickets.md#t164).

<a id="t115"></a>
### #115 — q38/q76/q87 set-op & union-count divergences — retriage
q38 (INTERSECT ×3), q76 (UNION ALL + IS NULL filters + grouped `count(*)`) and q87 (EXCEPT ×2)
diverged on the GPU historically, and the ticket's instruction was to rerun on an H200, enable
what passes, and root-cause the rest.

**Done 2026-08-19.** All three rerun on shad-gpu in `golden_exact` — per-node rows and cost
against a freshly generated `.cpu.txt`, plus the whole result. None diverges in any way: not a
row count, not a value, not a per-node mismatch. q38 answers 107, q87 47298, and q76 matches
its 103-line grouped output exactly. Whatever the bucket-I triage saw was fixed somewhere
between it and today; q87's named suspect — anti/EXCEPT null handling overlapping
[#80](../tickets.md#t80) — was never the cause, since `EXCEPT` wants the `EQUAL` that anti
hardcodes.

**The three stay disabled in the legacy modes deliberately**, which is why this is closed
rather than acted on: they are `full_table_gpu=na` by choice now, not by defect, and the
registry keeps `115` in their `tickets` column so the widget still says which decision the
cells rest on. The batch-partitioned mode plans all three.

<a id="t77"></a>
### #77 — Cost report: publish per-SHA history on master
Pages deploy overwrites the latest report each run — no history, no trend. Deploy under
`/<sha>/`, keep `/index.html` as latest, add a lightweight index + `history.json`. Open:
retention policy, gh-pages branch vs deploy-pages artifact model.

**Done 2026-08-05.** Implemented and labelled as such in the code
(`cost-report/src/main.rs`, "page-per-sha Pages site (ticket #77)"): `<dir>/index.html` is
the latest report, `<dir>/<sha>/index.html` the same run addressable by commit,
`history.tsv` the newest-first manifest and `history.html` the rendered index, with the
report footer linking *latest · all reports*. The Pages deploy replaces the whole site, so
the CI step curls the prior manifest and each prior `<sha>/index.html` forward from the live
site before generating. Both open questions resolved: the deploy-pages artifact model (not a
gh-pages branch), and retention = whatever the manifest lists.

<a id="t27"></a>
### #27 — TPC-H q11/q22 scalar-threshold NLJ → broadcast filter
Likely stale: q11 and q22 now run full_table_gpu at tp1-standard and
nested-loop/cross-join operators exist. The 1×N broadcast-filter rewrite may still be a
perf win — verify, then close or rescope as an optimization.

**Done 2026-08-05.** The blocker is gone: tpch q11 and q22 both run
`full_table_tp1_standard` on the GPU (`test_gpu_full_table.rs` — q11 as `oracle` because its
result exceeds the golden size cap, q22 `golden_exact`), and both plans carry NestedLoopJoin
nodes that execute there. What remains is a pure optimization — rewriting the 1×N
scalar-threshold nested-loop join into a broadcast filter — and that belongs under the CBO
umbrella (#73) or runtime filters (#16), not as a standing blocker on two queries that
pass.

<a id="t18"></a>
### #18 — Add DuckDB cost estimates to canonical plan goldens
Appears delivered: `*.duckdb_cost.txt` goldens exist under `testdata/goldens/*.sf1/`,
generated by `gen_duckdb_cost.sh` / `duckdb_cost.py`. Verify the remaining checklist
items (regeneration wiring, diff display), then close.

**Done 2026-08-05.** The `*.duckdb_cost.txt` goldens exist for the whole corpus
(22 tpch + 99 tpcds under `testdata/goldens/*.sf1/`), `gen_duckdb_cost.sh` regenerates them
in two modes (`--gen` needs DuckDB 1.5.4; `--extract-only` rebuilds from the committed
profiles), and the cost report renders peacock Σout against duckdb Σout with the ratio
bucket. Nothing on the original checklist is outstanding.

<a id="t4"></a>
### #4 — Make the build process more understandable and transparent
Empty-body stub from project start. Largely answered by `llm-wiki/build-test.md`; fold
the rest into #13 or close.

**Done 2026-08-05.** Answered by `llm-wiki/build-test.md`, which now carries the local
build workflows and their separate cargo/C++ target dirs, what `rust-only` selects, the CI
job graph, and the remote hosts. The hermetic-build remainder it also gestured at is #13.

<a id="t3"></a>
### #3 — CI is too long
Empty-body stub from project start. Superseded by the tiered pipeline; close or re-file
with concrete targets.

**Done 2026-08-05.** Superseded by the tiered pipeline: cpp-cpu (two cuDF legs),
cpp-build-2502, gpu-tests and cost-report run as independent chains, the GPU leg ships
prebuilt binaries to shad-gpu rather than building there, and the golden/meta tier runs
under `rust-only` with no C++ at all. Re-file with concrete time targets if CI length
becomes a problem again.

<a id="t119"></a>
### #119 — Unchecked cudaMemcpy in peacock_spark_partition_ids
`cpp/src/gpu_executor.cpp` (~L250): the device→host `cudaMemcpy` return value is
discarded, so a failed copy still returns success with `out_pids` holding garbage. Check
it and surface the error.

**Done 2026-09-22.** The copy's `cudaError_t` is checked: a failure prints `cudaGetErrorString`
to stderr and returns 1. A test-only conformance hook; its one caller is `murmur_conformance.rs`.

<a id="t120"></a>
### #120 — peacock_spark_partition_ids' documented error path is unreachable
`cpp/include/peacock_gpu.h` documents retrieving the failure message via
`peacock_last_error(NULL)`, but `gpu_executor.cpp` returns `""` for a null executor and
the implementation only `fprintf`s to stderr — the message cannot be obtained through the
documented API. Either store it where `peacock_last_error(NULL)` can return it, or fix
the doc.

**Done 2026-09-22.** The doc was fixed, not the path: `peacock_gpu.h` now says the hook has no
executor to hold the message, so `peacock_last_error(NULL)` returns `""` and the reason goes to
stderr.

<a id="t127"></a>
### #127 — Unowned testdata dirs on shad-gpu
shad-gpu carries `testdata/plans.sf1` (10 files) and `testdata/plans` (3) that no local
checkout has, that the git-derived fixture sweep does not produce, and that nothing in
the test suite references. Same shape as the binary orphans that `--delete` just closed:
state on a remote host no provisioning path owns, so nobody can say whether it is stale
or load-bearing. Not deleted, because something outside this repo may read it. Establish
what wrote them and either bring them under the sweep or remove them.

**Done 2026-09-22.** They were the pre-June plan goldens: `testdata/plans.sf1/` and
`testdata/plans/`, tracked in git until `9c0979f3` (2026-06-17) moved the goldens to
`testdata/goldens/`. shad-gpu's copies under `/home/info/peacockdb/testdata/`, dated 2026-04-15,
outlived the move because the sync never deletes. Nothing in the tree read them; both removed.

<a id="t113"></a>
### #113 — Provision GPU-host testdata by sweeping git-tracked files
Hand-maintained rsync lists (`pipeline.yml` gpu-tests, `scripts/build-test-shadgpu.sh`)
bit four times during the refactor. Fix: sweep
`git ls-files --cached --others --exclude-standard testdata`. Lessons from the parked
draft: `--exclude=*.parquet` is wrong (tpch.minimal commits 5 needed .parquet files);
tracked-only misses new uncommitted fixtures. Needs its own clean verification run.

Bit a fifth time in T19: the script pushed no query directory where `pipeline.yml:461` rsyncs both,
so a T17 query was absent on the host. An absent file is loud; a stale one runs old text and writes
cells describing a query the repo does not contain, with nothing red.

**Done 2026-09-22, partially.** `scripts/build-test.sh` sweeps git: `sync_fixtures` pushes
`git ls-files --cached --others --exclude-standard testdata` less the goldens, which
`sync_goldens` mirrors with `--delete`. Still hand lists: `scripts/build-test-shadgpu.sh`
(goldens, `cost-registry.csv`, the two query dirs) and `pipeline.yml`'s gpu-tests push (which
adds `tpch.minimal`, `tpch-vec-queries`, `generate_testdata.sh`), so the two already disagree.
No clean verification run is on record.

## Stale or obsolete

<a id="t227"></a>
### #227 (schema nullability tests) — Check schema nullability in tests

Column nullability is maintained tin node's output_schema, but not tested anywhere. Start testing
it in the CPU engine, by adding this logic to declared_as() - if not null constraint is set in the
schema, check that every record batch produced does not have any nulls.

**Half landed in [`pbench`](../tasks/pbench.md), and the half that is left is the device's.**
`nulls_where_none_declared` sits beside `device_divergence` in `test_support/schema_validation.rs`
and `held_to_declaration` runs both; which half runs is the explicit argument
`NullsHeld::{Unread, PerColumn(&[usize])}`, the cpu flavour passing counts read off the arrow
batch and the device flavour `Unread`. Nothing exports the device's count today:
`peacock_handle_schema` carries the schema message alone. cuDF does hold it —
`column_view::null_count()` is a stored member, and this repo's C++ already reads it in
`expr.cpp` and `aggregate.cpp` — so the rest of this ticket is plumbing, not a new capability.
Two routes: a null-count entry point beside `peacock_handle_schema`, or materialising through
the existing `peacock_result_from_handle` and counting in Rust. The first is worth the C++
because the second copies a resident table to count its nulls, and the gpu hook already holds
both arguments it would need. Either way the device flavour then passes `PerColumn` and nothing
else changes. Not type-checkable without cuDF, so it wants a host with a card.

**Obsolete 2026-10-23.** Dropped by the human.

<a id="t217"></a>
### #217 (sort fetch 0) — a sort with `fetch 0` keeps every row on the device

`GpuSort` with `fetch: Some(0)` answers zero rows on the cpu and the whole batch on the device.

`sort.cpp` applies its slice under `sort->fetch() > 0`, and the wire writes `-1` for no fetch
(`node_writer.rs`, `fetch_of`), so zero is a fetch the device reads as none. The merge in
`node_session.cpp` tests `>= 0` and is right. `LIMIT 0` under an `ORDER BY` is the SQL shape;
DataFusion usually plans it away, so no corpus cell reaches it. Pinned by
`bug_a_fetch_of_zero_keeps_every_row_on_the_device` (`gpu_tests/exec_cases.rs`).

**Corpus query:** none, and likely none possible: `select l_orderkey from lineitem order by
l_orderkey limit 0;` (tpch) is the shape, but DataFusion is expected to turn `LIMIT 0` into an
empty relation before a sort exists. Unconfirmed; a plan-golden run of that query settles it.

**Fix proposed:** `sort.cpp:54` tests `sort->fetch() >= 0`, as `node_session.cpp`'s merge does.
Safe: every `CudfSort` writer sets `fetch` explicitly — `fetch_of`'s `-1` for none, the
accumulating sort's `-1`, and the three C++ tests. The `bug_` pin flips to a green case.

**Obsolete 2026-10-23.** Dropped by the human.

<a id="t214"></a>
### #214 (limit drops empty batch) — a limit drops a zero-row batch on both backends
A `GpuLimit` handed a batch of zero rows emits nothing for it, on the cpu and the device alike.
Both `LimitStream`s cut with `RowInterval::range_of` (`plan/interval.rs`), which answers `None`
when `start < stop` is false — always, at `n_rows == 0` — so the batch is released as if outside
the interval. Joins read no batch as an empty side, so what still sees the difference is #199's
keyless aggregate: `limit → global aggregate` over zero survivors loses its identity row.

**Stale 2026-10-23.** Not a defect of its own. Dropping a zero-row batch changes no output row,
which is what `architecture.md` requires of a node ("a zero-row batch and no batch are the same
arrival"). The one wrong answer it led to is [#199](#t199)'s: a keyless
aggregate owes one row whatever arrived, and #199's fix covers a limit that sends nothing. Its three
`bug_` pins in `gpu_tests/harness_cases.rs` were dropped with it.

<a id="t251"></a>
### #251 — a decimal quotient truncates at its own scale and later arithmetic carries the error up
**Stale by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** Replaced by
[#288](../tickets/scalars.md#t288) (decimal division digits); its three lines are `rel(1e-5, …)`.

DataFusion cuts a decimal division at the scale it declared for the result rather than rounding,
and we follow it. The truncated value then feeds the rest of the expression, so the answer is
wrong in digits it printed.

Two shapes, measured against DuckDB by #235's comparison. `(x / y) * 100` multiplies the
truncation by a hundred: tpcds q58's `ss_dev` is `103.719200` against `103.71926462…`, and q61's
ratio `51.82319100` against `51.82319145…` — 45 to 97 units in our last rendered place.
`sum(x / y)` adds one truncation per row: q66's twelve `*_per_sq_foot` columns are 1 to 2 units
short. A quotient nothing consumes stays inside its scale — tpch q1's `avg_qty` is `25.522005`
against `25.522005853…` — so it is the expression around the division that loses the digits.

**Corpus queries:** `tpcds/q58` (columns 2, 4, 6), `tpcds/q61` (column 2) and `tpcds/q66`
(columns 20-31), each `duckdb_divergent(251, ...)` in `corpus_cases.inc`.

**Fix proposed:** round the quotient at its declared scale, or widen the scale a division
declares so the next operand has digits to spend. Either departs from DataFusion's convention,
so the decision comes before the code.

<a id="t263"></a>
### #263 — a tickets-only commit can turn the rust tier red while CI skips the pipeline
**Stale (won't fix) by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** Both
halves. The first is gone with `ticket_is_open`: no test reads `llm-wiki/` at run time. The second
(a PR head left unbuilt after docs pushes) stays, and its workaround stands: close and reopen the
PR to force a real run.

`ticket_is_open` (`test_support/duckdb_oracle.rs`) reads `llm-wiki/tickets/` at test run time, so
the open-ticket set is now a test input. `pipeline.yml`'s two skip layers both still class the
whole of `llm-wiki/` and every `.md` as inert: `paths-ignore` at the top, and the `changes` job's
`grep -qvE '(\.md$|^llm-wiki/)'`. The file's own comment states the condition this breaks — "a doc
file that ever becomes an input has to come off this list".

So a commit that only moves a ticket between `llm-wiki/tickets/` and
`llm-wiki/archive/archived-tickets.md` can break `--lib` and no run reports it. Two cases are live:
`an_archived_ticket_is_not_open_and_a_listed_one_is` asserts `ticket_is_open(251)` directly, and
every `duckdb_divergent(<n>)` line goes red when `<n>` is archived. The helper's
post-merge protocol guarantees the shape: it archives task specs in a master-only commit carrying
nothing else. Master then goes red on the next unrelated code push, with the cause several commits
back.

Not [#252](#t252), though they share a cause. That one is a staged binary not receiving the
checkout on a remote CPU host; this one is CI declining to run at all.

2026-10-09: an adjacent instance of the same mechanism, filed here rather than as its own ticket
because the second fix below ends both. The `changes` job classifies the push it reacts to, not
the pull request's diff, so a code commit followed by documentation pushes leaves the PR head
unbuilt while GitHub reports the PR green. Found on PR #175, where four runs followed the code
commit and all four skipped every job. A close and reopen forces a real run on a mergeable PR,
which is the workaround until a fix lands.

**Two fixes, and the choice is a cost decision rather than a technical one.** Excepting
`llm-wiki/tickets/` is not expressible in `paths-ignore` — GitHub Actions has no negation there —
so the first shape is to drop the doc patterns from `paths-ignore` and let the `changes` job carry
the whole rule, where a grep can hold the exception. That costs a `changes` job per docs commit,
and the job currently answers "run everything" for any `push` event, so the push trigger needs the
same logic before it is safe. The second shape is to move the open-ticket set out of the docs tree,
which ends the class and also closes #252. Until one lands, `build-test.md`'s CI section says to
run `--lib` by hand after a tickets-only commit.

Found by the completeness analyst on the `duckdb-oracle` branch, 2026-10-08, which is the branch
that made the wiki an input.

<a id="t266"></a>
### #266 — the registry accepts an archived ticket as a reason to keep a cell off
**Stale by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** Its fix leaned on
`ticket_is_open`, which is gone: no core test reads the ticket files.

**Priority: low** — no answer is wrong; the cost is coverage that silently stops being measured.

`registry.rs`'s rule for a row with disabled cells is `off == 0 || !tickets.is_empty()`, which asks
only that *some* number sit in the `tickets` column. It does not ask whether that number names an
open ticket. So a ticket closes, its rows keep their tag, and their cells are never run again —
which is exactly what happened to sixteen tpch device cells under #183 and #187 for the months
between those tickets closing and [`stale-cells`](../tasks/stale-cells.md) running them. All
sixteen passed, so the engine was right the whole time and nobody could have known.

**Corpus queries:** none fails. The failing state today is `tpch/nested_loop_join`: four device
cells off under a lone `183`, archived, with no live blocker — assigned to `join-backend`. The
fourteen tpcds window rows under #32 and #143 are the same shape but not the same problem: the
capability is genuinely absent and the live pages say so.

**Fix proposed:** the rule asks for at least one *open* ticket. `ticket_is_open`
(`test_support/duckdb_oracle.rs`) already reads `llm-wiki/tickets/` for exactly this question and
is already used by `duckdb_divergent`, so this is wiring rather than new machinery. A row whose
every tag is archived goes red and is either run or re-tagged. The tpcds window rows need an
answer first — an open capability ticket to point at, or an exemption the rule names — since they
would go red on day one and their cells genuinely cannot run.

<a id="t254"></a>
### #254 — `data_fusion_subset` is the one cpu oracle no test can show failing
**Stale by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** One line uses it; not worth
a split harness.

[#235](#t235)'s harness item was that the corpus helpers are proven to fail on a wrong answer,
and `duckdb-oracle` delivered it for two of the three `CpuOracle` variants: `results_match` and
`result_matches` were split out of their panicking wrappers and are driven by negative cases.
`CpuOracle::DataFusionSubset` routes to `assert_subset_of_unlimited` (`test_support/corpus.rs`),
which runs a live DataFusion query and takes no injectable answer, so nothing hands it a wrong
one and `every_oracle_variant_is_named_by_some_line` is all that holds it.

One corpus line uses it — `tpch/scan-limit`, an unordered `LIMIT` over lineitem whose row set is
not determined — so the exposure is small and the fix is the same shape as the other two: split
the comparison from the query, and hand the split a doctored answer that is not a subset.

<a id="t253"></a>
### #253 — the DuckDB oracle cannot record a divergence it finds on two of its paths
**Stale by [`oracle-cleanup`](../tasks/oracle-cleanup.md) (chain K); awaiting merge.** Superseded by its oracle grammar;
no line needs it.

`duckdb_divergent(<ticket>, <positions>)` is how a corpus line records a difference the oracle
found and a ticket explains. It reaches the per-line cpu comparison and nothing else, so two
paths can find a divergence and have no way to say so. Both block tasks already on chain J's
board.

**A device answer that differs from DuckDB while the cpu's matches.** One `duckdb_oracle` per
line serves the cpu case and every `duckdb_gpu_<query>_<mode>` case, and the two values a
developer has both go red: `duckdb_exact` fails the device case, and `duckdb_divergent` fails
the cpu case, because `compare_sections` reports a named column that *agrees* as "stopped
diverging". An empty position list does the same at the row level. So the only green options are
to leave the device cell off or to change the harness. This is the shape `gpu-result.txt` is
keyed by mode for in the first place — a lane split or a shuffle defect shows per mode.

**An over-cap section whose fingerprints differ.** `duckdb_fingerprint` takes no ticket and no
column list, and `compare_sections` routes a fingerprinted section under `duckdb_divergent` to
"declare `duckdb_fingerprint`" — the error text at `test_support/fingerprint.rs` says
`duckdb_divergent does not reach this path`. So an over-cap answer is all or nothing: one
SHA-256 over the rendered rows either matches or the line cannot be green at all.
[`join-backend`](../tasks/join-backend.md) turns tpch q11's cpu cells on, and DuckDB's side of
q11 is already a 27,604-row fingerprint with no approximate column, so that task is the first to
hold a fingerprint nobody has compared.

A third shape reaches the same door: the two writers classing one column differently — a decimal
on our side against a double on DuckDB's, which the [`duckdb-oracle`](../tasks/duckdb-oracle.md)
spec's step 3 asks to be approximate and which cannot be, since neither writer can see the
other's declared type and a fingerprint no longer holds the rows to rehash. Today that is a hard
error naming both classifiers. No committed section has the shape.

**Fix proposed:** give `duckdb_divergent` a side — which of the cpu and the device diverges — and
give `duckdb_fingerprint` the optional ticket and column list `duckdb_divergent` already has, so
a triple or a per-column exemption can carry a known difference while `rows` and the remaining
columns stay checked.

**2026-10-09: `stale-cells` ran and produced no instance.** It was named here as the first task
that could, and its sixteen device cells all matched DuckDB, so the first half is still a shape
nothing has exhibited. The harness was deliberately not widened there: the task's restriction was
the sixteen cells, and a device-only divergence would have stayed off under this ticket.

**pbench moved the deadline, and widened both halves.** pbench landed ahead of `stale-cells`,
and the next task to build was `repartition-keys` — which owns `uint-key-group`, a
`duckdb_fingerprint` line over a 19,848-row answer whose cpu tp4 cells and gpu cells it both turns
on. So the decision is owed before that task, not before `stale-cells`. pbench also took the
fingerprint lines from 4 to 14, ten of the new ones its own rows whose device comparison is
`live_cpu` because the answer is over the cap; and the first half — a device answer diverging
while the cpu's matches — now has 27 pbench rows in reach, all of them DuckDB-green on the cpu
already, in a dataset that exists to make the device differ.

**Decided, 2026-10-08, so that whoever implements it need not re-litigate it.** Two changes, both
additive, neither touching a line that is green today:

- **`duckdb_divergent` gains a side**, written as a trailing non-numeric component:
  `duckdb_divergent(<ticket>, <positions…>[, <side>])` where the side is `both`, `cpu` or `device`.
  Positions are variadic — `duckdb_oracle.rs`'s `divergent` maps all of `args[1..]` through
  `number`, and `corpus_cases.inc:178` writes thirteen components — so the side cannot be the third
  one. A last component that parses as a number, or no last component at all, means `both`, which
  is today's meaning and leaves every existing line alone. The named columns must still differ **on the side
  named** and must still agree on the other, so a cell that stops diverging on the device fails
  exactly as one that stops diverging on the cpu does today. That is what makes the variant worth
  having: it narrows the claim rather than waiving it.
- **`duckdb_fingerprint` gains the optional ticket and column list** `duckdb_divergent` already
  carries: `duckdb_fingerprint(<ticket>, <positions>)`. `rows` and every column not named stay
  checked — the `nonnull` counts, the triples, and the hash recomputed over the exact columns the
  line does not except. A hash cannot be recomputed from a fingerprint, so an excepted column
  means both writers must leave it out of their hash, which makes the exception a property of the
  section rather than of the comparison: the writers read the line's exceptions. That is the part
  that costs work, and it is why this is a ticket and not a line edit.

Rejected: a tenth `corpus_query!` argument for a separate device oracle. It doubles the oracle
column on all 176 lines to express something four or five of them need, and a line's coverage
stops reading off the line. Also rejected: classing every decimal approximate so the fingerprint
needs no exception — it takes 1.5M rows of `o_totalprice` out of row-for-row checking, which is
the thing the fingerprint exists to do.

<a id="t60"></a>
### #60 — `round(x, p > 0)` on the device differs from DataFusion by one ulp
**Stale (won't fix) by [`round-tolerance`](../tasks/round-tolerance.md) (chain K); awaiting merge.**

The device rounds a float to `p > 0` places with two roundings where DataFusion uses one, so some
values come back one ulp off: `2.7800000000000002` for `2.78`. At two places that is about one
value in twenty between 1 and 10, and none from 10 to 1000.
`expr.cpp` calls `cudf::round(col, places, HALF_UP)`. cuDF's kernel takes `modf` and computes
`ip + round(fp·10^p)/10^p`; DataFusion computes `(x·10^p).round()/10^p`.

**Won't fix.** A bit-identical answer needs three cuDF passes and two temporary columns, or a
custom kernel ([fix 6 of `reports/corpus-fixes.md`](../reports/corpus-fixes.md#fix6)). Neither is
worth one ulp. The engine keeps `cudf::round`, the comment at `round` in `expr.cpp` says so, and the
corpus compares such a query within 1e-11 relative (`golden_approx_std`, `duckdb_approx`).

**Measured on an L40S (2026-10-21).** tpcds q78 at all five device modes, all five recordings
identical: 5 of its 1000 cells differ from the golden, all in `ratio`, and every other cell
(integer and decimal columns included) matches as text. Each is exactly one ulp: `2.78`, `1.36`,
`2.53`, `1.64` and `1.91` come back as `2.7800000000000002`, `1.3599999999999999`,
`2.5300000000000002`, `1.6400000000000001` and `1.9100000000000001`. The largest relative gap is
1.76e-16, at `2.53`. q78 is on at all five device modes. tpcds q2 meets the
golden within 1e-11 at all five modes too, but stayed off on [#56](#t56) until
`oracle-columns`: the one-ulp cells widen its recording past the result cap, and its DuckDB check
could not take the fingerprint that leaves. `round` over Float32 is #221.

<a id="t55"></a>
### #55 — q66: two-phase decimal aggregate ignores the partial-phase divisor cast
**Stale, proven by [`grouping-id`](../tasks/grouping-id.md) (chain K); awaiting merge.**

Filed against the old executor. DataFusion casts `sum(decimal / int)`'s divisor to Decimal128 in
the Partial phase only. The device's Final aggregate evaluated the argument again, over the
partial state, where the cast column does not exist, and cuDF failed the cast.

Most likely stale. The wire has no Final aggregate any more: `aggregate_writer.rs` writes `Init`
as `Partial` and `Merge` as `Merge`. The division runs once, in `Partial`, where `arg_col`
(`cpp/src/operators/aggregate.cpp`) builds a computed argument over the original input. A merge
reads state columns by reference. q66's five cpu cells, which run the same translated expression,
are green. What is missing is a device run: nothing has put a summed quotient on a device.

**Corpus queries:** `tpcds/q66` — twelve `sum(<month>_sales / w_warehouse_sq_ft)` over a two-branch
union. Its five gpu cells are on since join-backend's task 14, which ran them on an L40S under
cuDF 25.02: each matched the cpu's sections and its answer met DuckDB, so registry row 67 tags
nothing. That is the corpus half of the proof; the walk test below is still owed.

**Fix proposed:** no code change — a proof, then archive. Add a walk test beside
`each_lane_merges_its_own_state_before_the_cross_lane_merge_folds_them` in
`wire/gpu_tests/mod.rs`: `SUM_OF_QUOTIENTS`, a grouped `sum(l_extendedprice / l_linenumber)`
under an outer `sum`, through `assert_walk_matches_datafusion` at `TWO_LANES`. The oracle
compare on the digits is the proof: a merge that re-evaluated the quotient over state would
throw or answer different digits. Pin the `PARTIAL`, `MERGE` and `FINALIZE` counts from the
trail, as the neighbouring tests do, so the shape cannot quietly lose its merges. Green on
shad-gpu closes #55: drop `55` from registry row 67 and archive the ticket as stale. Red means
the defect is live, and the throwing call names its phase.

**Stale 2026-10-19.** `a_summed_quotient_divides_once_in_the_partial_and_merges_by_reference`
(`wire/gpu_tests/mod.rs`) was green on the red build and the green one; q66 was already on at all
five device modes.

<a id="t256"></a>
### #256 — a scan whose row groups all prune is refused as an invalid plan
`scan_mapping::partition` returns `PlanError::Invalid` when the survivor list is empty
(`partition.rs:27`): "no surviving row groups: what an empty scan means is the caller's decision,
not an empty map". Nothing ever made that decision, so the caller gets a refusal where SQL has an
answer — zero rows.

Two ways in, and the second is the common one. A genuinely empty table: pbench's `empty.parquet`
holds `tiny`'s schema and no rows, so DuckDB writes a file with zero row groups and
`SELECT e.t_id, t.t_id FROM empty e, tiny t` is refused at plan time. And a filter that prunes
every row group: `WHERE f_id > 1000000` over any parquet table reaches the same line, which is a
selective query over real data rather than a corner.

DataFusion plans both: `CrossJoinExec` over a `ParquetExec` of the empty file, answering zero rows.
What the mapping cannot express is "no partitions", because the wire reads an empty map as one
unmapped partition — so the fix is a representation for an empty scan (a lane with an empty batch
list, or a `GpuEmpty` the way [#155](../archive/archived-tickets.md#t155)'s `EmptyExec` arm will need one), not a laxer check.

Not [#208](../archive/archived-tickets.md#t208), which is this shape at run time: the cpu's cross join emitting nothing where the
device emits a zero-row batch. #208 cannot be reached from the corpus until this closes, because
the plan is refused before either backend sees it.

**Corpus queries:** pbench's `cross-empty-build`, its plan cells disabled on this ticket. The row
carries `208` as well, the ticket it is written for and will show once this lifts.

**Stale 2026-10-15.** A duplicate of [#282](#t282), filed on chain J's
pbench branch after #282 already existed: the same refusal in `partition.rs`. Its two ways in, the
#208 cross-reference and the `GpuEmpty` fix option moved there, and its registry rows carry `282`.

<a id="t188"></a>
### #188 — the device refuses a read with row groups and a limit together

`tpch/scan-limit` at three modes: `CUDF failure … row_groups can't be set along with skip_rows and
num_rows`. The plan puts the interval in the scan, so the recipe carries both a row-group list and
a row range, and the reader takes one or the other.

The same plan shape as [#186](#t186) from the other side: where the interval sits in
the scan, the CPU ignores it and answers six million rows and the device refuses the read outright.
Neither engine runs it and they fail differently, so a fix for either has to decide what that shape
means — push the limit into the reader, or keep the interval on the unload at every mode as the
three tp4 ones already do. Even one row group and a limit is refused, since every batch is a
row-group read: pinned by the two `bug_…_refused_on_the_device` cases in `gpu_tests/source_cases.rs`.

**Stale 2026-09-28.** Merged into [#186](#t186): the same plan shape,
a limit pushed into the scan, seen from the device. One fix covers both engines.

<a id="t180"></a>
### #180 — a shuffled count(\*) merges to nullable against a non-nullable declaration

`tpcds/q96` at `tp4-single`, `tp4-rowgroup` and `tp4-sized`: "Column 'count(\*)' is
declared as non-nullable but contains null values". Both tp1 modes are clean and stay enabled.

A shuffle is what puts a state merge under the aggregate, so the three tp4 modes reach a path the
tp1 ones do not — which is why this is scoped to modes rather than to the query. The declaration
comes from DataFusion's schema for the final aggregate; what the merge produces is the engine's
own answer, and the two disagree only on nullability, so the same width and the same bytes make it
invisible to every golden that is not a run.

Neighbour to [#163](../archive/archived-tickets.md#t163) rather than the same thing: that one
was a declared type never derived from the expression producing it, this one is a declared
*nullability* the merge contradicts at run time. Found by T18's stage-4 enablement, disabled at three of five modes.

**Stale 2026-09-28.** A duplicate of [#199](#t199): the cpu's keyless
merge over an empty lane answers sum's NULL for a count, and the declaration refuses it. No shuffle
is involved; tp4-single cuts a one-row-group table into empty lanes, and an Inner join with no build
in a lane drains it. Its cells and registry rows moved to #199.

<a id="t185"></a>
### #185 — `GpuAggregateBatches` reports its own output as `in_rows`

The two engines' sections differ in `in_rows` and in nothing else, at that node and no other. Every
`batch_rows` entry and every byte agrees, both runs complete, and no result comparison at any
tolerance could see it — which is the failure the per-node golden exists for.

The rule is the node reporting what it emitted where it should report what it consumed. It read as
"one row instead of the group count" for three batches, because every early case was an aggregate
with no group keys, whose output is one row: `tpcds/q96` expected 34 and reported `[[1]]`,
`tpch/q14` expected 10 and `[[3,3,3,3]]` at `tp4-sized` against `[[1,1,1,1]]`. T19's third batch
is what showed the general shape — `tpcds/q93` expects `[[7486]]` and reports `[[7169]]`, which is
neither one nor a group count but is exactly that node's own output.

So a fix keyed on the no-group-key case would have passed q93 and been wrong; the number to correct
is what the consuming side records, not what the aggregate emits.

Confirmed out of sample: `tpcds/q38`, found seven batches after this was rewritten, reports
`[[11788]]` against the CPU's `[[12446]]` — again the node's own output, and again neither one nor a
group count. Eight device cells: `tpcds` q96 q48 q93 q38, `tpch` q3 q14.
`utf8-everywhere`'s rollout, 2026-09-16, at `tp1-single`: thirteen more — `tpcds` q21 q31 q34 q50
q62 q66 q73 q83 q99, `tpch` q5 q12 q16 rollup-over-join. `decimal-precision-at-export`'s,
2026-09-17: 24 more — `tpcds` q3 q8 q15 q33 q40 q42 q43 q46 q52 q55 q56 q58 q59 q60 q61 q68 q76
q77 q79 q80 q90, `tpch` hash-join q10 q18. `aggregate-state-types`'s, 2026-09-17: nine more —
`tpcds` q1 q7 q13 q14 q22 q26 q32 q65 q92 — so 55 registry rows carry it.
`q48` and `q93` are also the first cells in this rollout where a device COMPLETED a plan and the
golden caught the disagreement — every other device failure so far has been a refusal.

**Stale 2026-09-28.** A duplicate of [#220](#t220). `in_rows` is the driver's
sum over the batches a node takes, the same on both engines. The cpu's join split its output into
more batches, so the aggregate over it made more partials; the merge's `in_rows` was the first line
the golden comparison printed. Its evidence and registry rows moved to #220.

<a id="t184"></a>
### #184 — a hash repartition of one lane into four fails in cuDF

`GpuEmitPartitions: execute_node(#11 CudfRepartition{Hash, 1 -> 4}): CUDF failure at
cpp/src/spark_hash_partition.cu:179`. Four of T18's device cases, `tpch/q15` at every mode, and
no other query reaches it.

One lane in and four out is the shape — a shuffle above a single-lane source. Whether the kernel
refuses the 1-to-N case or the input carries something it will not take is the first thing to
establish.

2026-09-12: the input carries something it will not take. Line 179 is the kernel's key-type
switch, and q15's `#11 CudfRepartition{Hash, 1→4}` hashes `total_revenue@4`, a decimal
(`recipe-payloads.txt`). `gpu_tests/emit_cases.rs` runs 1→4 and 1→64 green on int, string, date
and composite keys and reaches this line only on a decimal, float or boolean: this is [#95](#t95).

**Stale 2026-09-28.** A duplicate of [#95](#t95): the 1→4 shape was the
symptom and the decimal key the cause, as the 2026-09-12 note found. q15's registry row carried
#95 until `repartition-keys` fixed the decimal arm and dropped the tag.

<a id="t118"></a>
### #118 — SortPreservingMerge concat fallback ignores fetch (LIMIT dropped)
`cpp/src/node_session.cpp` (~L208): the k-way-merge branch applies `spm->fetch()` after
merging, but the fallback branch — taken when the SPM has no sort keys **or only one
input partition** — is a plain `cudf::concatenate` with no fetch applied. A
single-partition SortPreservingMerge carrying a fetch therefore returns **all** rows
instead of the top-N, i.e. a silently dropped LIMIT. Apply the same slice in both
branches. Found during the comment audit; not yet reproduced against a corpus query
(most SPMs arrive multi-partition), so severity depends on whether any enabled plan hits
the single-partition path.

**Stale 2026-09-28.** A duplicate of [#204](../tickets/system-hardening.md#t204), which has the
same cause, the tests that pin it and the fix.

<a id="t125"></a>
### #125 — `elsewhere` parameter in assert_registry_matches_csv is dead
Resolution: obsolete
After the split by execution mode every registry CSV column is owned wholly by one test binary,
so both callers passed `&[]` and the exception list could never fire. The parameter and its
staleness check are deleted from `test_support/registry.rs`. A column split across binaries
again would need its exceptions re-added in that same commit.

<a id="t134"></a>
### #134 — begin_plan's out_node_count is unused on the prod path
Resolution: won't fix
The C++ reports how many fb nodes it indexed; `RecipePlan::wire_nodes()` is what the writer
created. Comparing them is the one free check that both sides number one tree, which every
handle's seq rests on — and no library code reads it: `src/` never calls `begin_plan`, so
outside the tests the number is returned and dropped. Three of the four test openers compare
(`corpus_gpu.rs`, `wire::gpu_tests`, `gpu_backend::gpu_tests`); `gpu_backend::gpu_tests::abi` does not. Fix:
a helper beside `RecipePlan` that opens a plan and errors naming both numbers, used by all.


<a id="t121"></a>
### #121 — Multi-GPU q3 frees GPU-p memory on the calling thread
Resolution: won't fix
`cpp/tests/gpu/test_multi_gpu_tpch.cpp` (~L634): `shuffled` (from `hash_shuffle`) is a
local of the `execute` lambda, so it is destroyed on the **calling** thread. Each
`shuffled[p]` for p≠0 is a `cudf::table` from GPU p's RMM pool, so this frees device-p
memory while device 0 is current — the exact worker-per-GPU destruction rule this file
follows everywhere else (every other buffer is explicitly released on its worker). Pool
deallocation is stream-ordered per device, so this is the class of mistake that shows up
later as a corrupted pool or a teardown crash, not immediately. Release each
`shuffled[p]` on `pool[p]` like the neighbouring `local_top` block.

<a id="t122"></a>
### #122 — Multi-GPU q6 host merge doesn't check partial scales agree
Resolution: won't fix
`cpp/tests/gpu/test_multi_gpu_tpch.cpp` (~L198): the host `__int128` sum overwrites
`scale` with each partial's scale without verifying they match. All partials share a
scale today, so the result is correct — but a future divergence would silently produce a
wrong sum instead of failing. Assert equality.

<a id="t41"></a>
### #41 — Standing test for GpuUnion branch-type normalization cast
Nothing is unimplemented — the title says *test*. `execute_union` retypes every branch column to
the declared output type before `cudf::concatenate` (`union.cpp` ~L49), or it throws.

What is open is that nothing covers it. The implementation comment names the case it was
written for — tpcds q5, pairing a decimal measure against a `cast(0 AS decimal(7,2))` literal
that materializes as FLOAT64, plus cuDF's SUM drifting fixed_point scale per branch. That case
used to go red by luck, through a device tier that ran q5 and no longer exists; today no test
reaches the cast at all. Fix: a focused gtest building a two-branch union with FLOAT64 against
DECIMAL128, asserting the concatenate succeeds with the declared type. Cheap, and independent
of any corpus query.

**Obsolete 2026-09-08.** The kernel it asks to pin is unreachable. No recipe addresses a
union — `FbKind` has no variant for one, and the only `CudfUnion` the writer emits is
structural, holding branches together with no seq published for it — so `execute_union` and
the `cudf::cast` inside it are never called by this pipeline. What normalizes branch types now
is a per-branch `GpuProject` the planner inserts, and twelve corpus queries carry a union at
`bp-tp1-single` with tpcds q5 among them, answered against DataFusion on the cpu backend. A
gtest here would pin a path nothing takes; the device side of those twelve is the rollout's
gap, not this ticket's.

<a id="t32"></a>
### #32 — GPU window functions / PARTITION BY
The kernel gaps, which #143 sits on top of: this mode refuses a window query at plan time, so
nothing reaches them today. Whole-partition aggregate windows worked
(`cpp/src/operators/window.cpp`; q12/q51/q53/q63/q89 were green on a device before the modes
that ran them went). Remaining: `rank()`/`dense_rank()` (`StandardWindowExpr`) for
q36/q44/q47/q57/q67; q49 secondary blocker; q20 LIMIT-boundary NULL-ordering tiebreak; q98 OOM
on a shared GPU.

**Obsolete 2026-09-08.** Window functions are not a capability this engine is carrying: the
planner refuses a window query before any of these kernels is reached ([#143](#t143), obsolete
beside this), and the mode that once ran them on a device is deleted. The gaps are recorded
here for whoever revives the feature rather than tracked as work.

<a id="t143"></a>
### #143 — window functions in batch-partitioned mode
The planner refuses window queries at plan time, so a window query does not run at all —
the one capability that went with the retired modes rather than moving to this one, and
12 registry rows. Direction: a window is a per-partition op once the input is
hash-partitioned on the PARTITION BY keys;
whole-partition aggregate windows need a single batch (coalesce-all first), while
`BoundedWindowAggExec`-class frames could stream as a `BatchAccumulator`. The
rank/dense_rank gaps of #32 carry over unchanged.

**Obsolete 2026-09-08.** Window support is not planned. A window query is refused at plan
time, so thirteen TPC-DS queries do not run and their registry cells stay `na` — a decision
with a consequence, not an oversight, and the kernel-side gaps are in [#32](#t32) beside this.

<a id="t114"></a>
### #114 — plan_status is shape-validated but never truth-verified
`plan_status` (ok/fail) is shape-checked only; no test attempts to plan the `fail` rows.
When #23 lands and q27/q70/q72/q86 start planning, the widget keeps rendering `plan ✗`
with nothing going red. Fix: a permanent plan-attempt probe in `test_batch_partitioned_plans`
asserting each `fail` row still fails to physically plan (and `ok` rows plan) — that tier
already provisions parquet and already reads the registry. Accepted risk until then: stale ✗
cells after an upgrade.

**Obsolete 2026-09-08.** The probe it asked for exists, as a golden line rather than a test
of its own: each `<mode>.plans.txt` holds `refused by datafusion: …` per query,
`the_registry_matches_the_goldens_in_both_directions` maps that line to `na` in both
directions, and `load_csv` refuses an enabled cell on a `plan_status=fail` row. So when #23
lands and q27/q70/q72/q86 start planning, the golden moves first and the cells and the status
cannot stay as they are.

<a id="t132"></a>
### #132 — Two batch-size fields cross the IR and nobody writes or reads them
`CudfScan.batch_size` and `CudfCoalesceBatches.target_batch_size` are in the fbs, and
`grep -rn 'batch_size' cpp/src cpp/include` returns nothing. Neither is read: the scan reads
by row group (`set_row_groups`), so there is no batch to size, and `CudfCoalesceBatches` is
`execute_passthrough` in `dispatch.cpp`. Since the legacy planner went, neither is written
either — the recipe writer emits no coalesce-batches node at all and leaves `batch_size` at
its default — so they are two fields of wire-format surface with nobody on either end. The
wire format is deliberately frozen, so the decision is whether a batch bound should ever
cross it (a device would then have a memory lever it does not have) or the fields should go
in a commit that regenerates the payload digest deliberately. Until then, do not read them as
evidence that device execution is batch-bounded.

**Obsolete 2026-09-08.** With the legacy planner gone nothing writes these two either — the
recipe writer emits no coalesce-batches node at all and leaves `CudfScan.batch_size` at its
default — so they are inert fields of a frozen schema rather than a knob that misleads.
Dropping them would move every payload byte and the digest that pins them, for no reader's
benefit; a real batch bound, if a device ever takes one, is a new field designed for the mode
that wants it.

<a id="t96"></a>
### #96 — GPU real-8-way per-partition JOIN execution
Largely landed: the CPU oracle and the GPU map arm both run partitioned joins
per-partition (child0[p] ⋈ child1[p]); q17 green at tp8-standard plus
q3/q5/q7/q8/q9/q12/q13/q19. Before closing, confirm nothing remains beyond the
broadcast/CollectLeft and non-inner surfaces now tracked in #97.

**Stale 2026-09-08.** The real-8-way mode whose join arm this tracked is deleted, and #97,
which held what remained of it, is stale beside this. What a device does with a join now is the
batch-partitioned capability matrix, whose gaps carry their own tickets.

<a id="t131"></a>
### #131 — resident model never accounts for cross / nested-loop join build sides
`resident.rs::peak()` stacks a build side by matching `stat.node_name` against `"HashJoinExec" |
"CrossJoinExec" | "NestedLoopJoinExec"`, and two of the three never match.

`GpuCrossJoinExec` and `GpuNestedLoopJoinExec` are two of the five operators that do not strip,
so the name reaching the classifier keeps its `Gpu` prefix, matches nothing and falls into the
streaming arm: the build side contributes zero and never stacks with the probe. `HashJoinExec`
works only because its wrapper strips. So the resident-OOM enforcer under-estimates every plan
containing a cross or nested-loop join, in the direction that lets a query through that should
have tripped. Latent — the tight-budget set (`test_cpu_oom`: tpcds q78, tpch q7/q18) has no such
join — and unreachable by the existing unit tests, which construct names by hand
(`node("HashJoinExec", …)`) and so cannot see the mismatch: a guard that cannot go red. Fix:
classify on a type rather than a rendered name (`as_operator` plus the wrapped node's identity),
or normalize the prefix where the name is recorded, then add a case built from a real wrapped
plan.

**Stale 2026-09-08.** `resident.rs` and the streaming driver it hung off are deleted with
the legacy modes. The batch-partitioned mode accounts memory from its own model
(`batch_partitioned/estimator.rs` and the driver's accountant), which knows a join's build
side by node kind rather than by a rendered name.

<a id="t130"></a>
### #130 — `partition_topology()` is implemented 16 times and read by nobody
`Operator::partition_topology()` (`peacockdb-core/src/operators/operator.rs`) returns each
operator's partition behaviour — ScanEmit / Map / Collapse / KWayMerge / RepartitionHash /
Join — and has *no* callers: not in `src`, not in `tests`. The CPU backend and the C++ side
each re-derive the same
classification independently: the CPU partitioned backend by ad-hoc predicates
(`collapses_partitions`, `hash_repartition_of`, `partitioned_join_arity` in
`backend/cpu_node_executor.rs`) and the C++ side by `node_type()` switches in
`node_session.cpp`. That is the duplicated-rule antipattern coding-style.md names: three
copies of one fact, and the trait copy — the one a reader would trust, since it is the
declared interface — is the copy nothing can prove right, because no test can make it go
red. Either drive both off it (the CPU predicates become one match on the topology)
or delete it and stop implying an abstraction the code does not use. Found auditing the
operator tables for architecture.md.

**Stale 2026-09-08.** `Operator` and its `partition_topology` are deleted with the legacy
modes. The batch-partitioned nodes declare their lane behaviour in the layout the planner
fills and the validator checks, so the declaration has readers.

<a id="t133"></a>
### #133 — No tp1 plan golden: tp1 cost annotation is unpinned
Every `.plan.txt` in the tree is tp8 — 130 at `tp8-mini` plus `shuffle_additive` at
`tp8-standard` — so the plan tier never renders a tp1 plan. The tp1 node TREE is still pinned,
by the 110 `tp1-standard` `.cpu.txt` goldens, which carry each node's exprs, predicates and
projections. What is pinned nowhere is the plan-only annotation at tp1: `row_width`,
`subtree_max_row_bytes`, `estimate_input_bytes`, `estimate_output_bytes`, `estimate_cost`
appear only in `.plan.txt`. A change to the memory/cost model that moved those numbers at tp1
while leaving tp8 unchanged would go green — and tp1 is the shape the GPU full-table tier
runs, so it is not a corner. Fix: canonize a handful of tp1 `.plan.txt` goldens (the same
queries the tp1-standard cpu tier already uses), or teach the cpu golden to carry the
annotation. Same class as #114 — a cell nothing verifies. Found auditing tp1/tp8 planning
impact.

**Stale 2026-09-08.** There is no `.plan.txt` tier: the plan goldens are the five
batch-partitioned modes, and each renders the tree, the recipes and the memory model for
every query at that mode. The annotation this ticket wanted pinned at tp1 is pinned at each
of the five.

<a id="t126"></a>
### #126 — maybe_write_result_golden discards its removal result
`peacockdb-core/tests/common/mod.rs` (~L566): when a result exceeds
`RESULT_GOLDEN_MAX_BYTES` the golden is deleted so the GPU test falls back to the live
oracle, but `let _ = std::fs::remove_file(...)` discards the outcome and the message
prints unconditionally. A failed removal is therefore reported as "no golden" while the
stale golden is still on disk, and the message cannot distinguish "deleted a stale one"
from "there was nothing here". Narrow, but it is a regen path: the operator's next move
is to trust the log and commit. Same shape as #119. Check the result, and say which of
the two things happened.

**Stale 2026-09-08.** `maybe_write_result_golden` went with the legacy harness. The corpus
result golden is one file of sections written by the tier that authors it, with no size cap
and no removal path.

<a id="t97"></a>
### #97 — Semi/anti/outer joins at real-8-way
The widest tp8 blocker (~25 registry rows). Per-partition semi/anti/outer landed
(semi_join / anti_join / left_join green at tp8-standard). Remaining: (a) broadcast /
CollectLeft semi-anti-outer need a cross-probe-partition build-match bitmap reduction;
(b) the NOT-IN global "any build partition holds a NULL key" check (#80). Carriers:
tpch q4/q16/q18/q20/q21/q22 plus the tpcds outer/semi set.

**Stale 2026-09-08.** The real-8-way mode this described is deleted. The
batch-partitioned join capability matrix is what says which join shapes run on a device now,
and what it refuses it refuses by name with its own ticket.

<a id="t91"></a>
### #91 — Memory-aware GPU hash-repartition + resident-OOM in the partitioned executor
Real 8-way is only validated at generous budgets. (1) Repartition is concat-first
(`GpuCoalescePartitions` full concatenate, then scatter), spiking peak memory and
defeating the point of partitioning. (2) The resident-OOM enforcer
(`executors/stream.rs`) hangs off the streaming driver only, not ported to the CPU backend.
Payoff: a genuine tp8-mini (2 GiB real-8-way) device, inexpressible today.

**Stale 2026-09-08.** Both halves were about the legacy partitioned executor: the
concat-first repartition it emitted, and porting the streaming driver's enforcer to it. The
batch-partitioned mode scatters a batch at a time and carries its own accounting, and the
legacy executor is deleted.

<a id="t116"></a>
### #116 — Registry rows with no GPU coverage and no blocker
`hash_join` and `mixed_join` (full_table_gpu=na, no `gpu_full_table_test!` entry, no known blocker —
plain inner joins plus an aggregate; mixed_join adds a residual range filter) and
`join_int` (tp8-only oracle test, no tp1 row). Either add the missing GPU test rows or
mark the cells intentionally-na with a reason.

`nested_loop_left_join` is the fourth row and the one with a reason already: it was added for
T17's end-to-end tests, which run no device, and its GPU columns belong to T19's enablement
sweep.

**Stale 2026-09-08.** The columns it names — `full_table_gpu` and its neighbours — are
gone from the registry with the modes they described. What a query runs on a device now is a
`corpus_query!` line, and an unbacked cell fails the registry check in both directions.

<a id="t157"></a>
### #157 — legacy: the budget rule drops a CoalesceBatchesExec's fetch, and the wire cannot carry one
**Priority: low** — legacy planning only; the batch-partitioned model plans from scratch and
has no such node.

`gpu_rule.rs` ~L611 rebuilds the node as `CoalesceBatchesExec::new(input, batch_size)`, which
sets `fetch: None`, so a limit DataFusion pushed onto it is gone.

DataFusion's limit pushdown does park one there and removes the limit node once it has:
`SELECT count(*) FROM (SELECT * FROM nation WHERE n_regionkey > 1 LIMIT 3)` plans as an
aggregate over `CoalesceBatchesExec{target, fetch: 3}`. The GPU half could not carry it
regardless — `CudfCoalesceBatches` has only `target_batch_size` and the node is
`execute_passthrough`. No golden can show it either: the node's display prints estimates and
never a `fetch`, so corpus reachability is unknown rather than ruled out, and the corpus
limits that were checked survive as their own nodes. Fix is three parts — `with_fetch`
through the rebuild, an fbs field the C++ reads, and the fetch in the node display.

**Stale 2026-08-20.** Legacy planning only, and the legacy modes are not being fixed. The
three-part fix — `with_fetch` through the rebuild, an fbs field the C++ reads, and the fetch
in the node display — would extend the wire format for a planner the batch-partitioned mode
replaces, which plans from scratch and emits no such node. Whether the corpus reaches it was
never established either way.

<a id="t171"></a>
### #171 — shad-gpu's benchmark tree is in an instrumentation this repo does not use

Every record on the host carries per-node `setup_us`, `submit_us` and `device_us`; the committed
form is a single `time_us`. Someone's instrumentation change ran there and its output stayed.
Since `--pull-benchmarks` deletes nothing but overwrites everything it finds, any pull — including
one after a single filtered case — rewrites all 127 committed files into that other format, which
is what happened on 2026-08-21 and was reverted by hand.

Two ways out and they are not equivalent. Either the split instrumentation is wanted, in which
case it belongs in the repo with the goldens regenerated on purpose and the reader taught the new
lines; or it is not, in which case the host's tree should be cleared so the next pull cannot
resurrect it. Nobody has decided, and the cost of not deciding is paid by whoever pulls next
without reading `build-test.md`.

**Stale 2026-08-25.** Decided the other way round from the ticket's two options: shad-gpu is
scratch space for benchmark experiments, and the committed records in git are the canonical ones.
So neither the host's tree has to be cleared nor its instrumentation adopted — a pull brings back
whatever the host holds, and what to keep is the puller's to read before committing, which
`build-test.md` says at `--pull-benchmarks`.

<a id="t53"></a>
### #53 — Deterministic multi-partition CPU node-by-node execution
Largely superseded: `partitioned_cpu` produces deterministic tp8-standard `.cpu.txt`
goldens and `full_table_cpu` runs tp8-hinted plans single-partition. Residual: whether
recursive ftc_tp8 byte-accounting determinism still matters for any golden. Re-evaluate,
likely close.

**Stale 2026-08-05.** Largely superseded: `partitioned_cpu` produces deterministic
tp8-standard `.cpu.txt` goldens and `full_table_cpu` runs tp8-hinted plans single-partition.
Filed stale rather than done because the residual question — whether recursive ftc_tp8
byte-accounting determinism still matters for any golden — was never answered; it has simply
never failed.

<a id="t34"></a>
### #34 — Multi-partition table results in the GPU executor
The C++ executor models every node as one materialized `cudf::table`, so
GpuUnion/GpuInterleave must concatenate (peak = Σ inputs) and
Coalesce/Repartition/SortPreservingMerge are single-input pass-throughs. Introduce a real
multi-partition result type and move the concat up to GpuCoalescePartitions / final
collect. Partly overtaken by the multi-handle partitioned path — rescope to the
full-table executor before building.

**Stale 2026-08-05.** Overtaken in the part that mattered: the partitioned GPU path
keeps one `cudf::table` per output partition handle in the NodeSession registry, so a node
there is N tables, not one. The single-table constraint survives only in the full-table and
all-at-once paths — where it is why `GpuUnion`/`GpuInterleave` must concatenate — and #110
retires the all-at-once one. Rescope to the full-table executor if that path is still around
when peak memory there matters.

<a id="t29"></a>
### #29 — Track skipped TPC-DS GPU execution tests
Superseded: enablement now lives in `test_gpu_full_table.rs` / `test_gpu_partitioned.rs`
plus `testdata/cost-registry.csv`, and
each surviving bucket has its own ticket (#32, #62, #57, #55, #56, #63, #45, #46, #47,
#60, #115). Close.

**Stale 2026-08-05.** Superseded by structure rather than by work: enablement lives in
`test_gpu_full_table.rs` / `test_gpu_partitioned.rs` and `testdata/cost-registry.csv`, whose
inventory tests check both directions, so a skipped query cannot go untracked. Every
surviving bucket has its own ticket (#32, #45, #46, #47, #55, #56, #57, #60, #62, #63,
#115).

<a id="t123"></a>
### #123 — Unused static helper in test_plan_executor.cpp
`cpp/tests/gpu/test_plan_executor.cpp:53`: `make_float64_literal(...)` is defined and
never called — a `-Wunused-function` warning waiting on the next warning-level bump.
Remove it or use it.

**Stale 2026-09-22.** `make_float64_literal` is called now (`test_plan_executor.cpp:804`), so
the warning cannot fire. An unused test helper is cosmetic, too, and would not be filed today.

<a id="t117"></a>
### #117 — register_tables_for silently mis-handles non-parquet files
`peacockdb-core/src/lib.rs` (~L87): the extension check `if path.extension() != Some("parquet") { () }`
is a no-op, so non-parquet dir entries are not skipped; and `read_table` never returns
`Err` (failures panic), making the `else { continue }` dead. A stray non-parquet file in
a data dir panics instead of being skipped. Found during the comment audit.

**Stale 2026-09-22.** A duplicate of [#196](../tickets/system-hardening.md#t196), which has the
same cause, who reaches it and the fix. The guard at `lib.rs:61-63` is still a no-op.

<a id="t46"></a>
### #46 — q61 GPU: 'promotions' sum subtree returns the wrong value
Cross join is correct; `promotions` sum returns 2855378.83 vs CPU 2894907.87 — an
upstream filtered-sum / projection / aggregate bug. Bisect that subtree node-by-node,
CPU vs GPU. q61 stays off on a device.

**Stale 2026-09-22.** Observed on `full_table_gpu`, one of the six legacy modes deleted
2026-09-08 (`3c0750ee`); the original read "q61 full_table_gpu stays off". Today's device cell is off with no recorded cause.

<a id="t47"></a>
### #47 — q77 GPU returns 40 rows vs CPU 45
Cross join correct; an upstream outer-join/aggregate branch drops 5 rows. Bisect
per-node row counts. q77 stays off on a device.

**Stale 2026-09-22.** Observed on `full_table_gpu`, one of the six legacy modes deleted
2026-09-08 (`3c0750ee`); the original read "q77 full_table_gpu stays off". Today's device cell is off on #212, the outer join's missing build batch.
