# The optimizer in the engine — design

Draft, uncommitted until the chain's specs are final; it freezes with the first spec, and a later
change is a commit that names the specs it touches. Shared by the chain's specs, which point here
rather than repeat it. After the chain its lasting parts move into `architecture.md` and
`build-test.md`, and this file goes to the archive. Tickets, with their end, are in section 13.

The prototype (`scripts/exec_model/optimizer/`) reads the engine's plan goldens, reorders joins,
prunes scans by the keys a build made and replans on a miss, on pandas, judged by bytes. This
chain brings its findings into the engine, CPU and GPU. It is not a translation: where the engine
allows a better shape, the shape changes and the spec says why.

## 1. The bar

- **At the least:** at every task, answers are unchanged and nothing gets worse. A rule is dark
  until its enabling task turns it on, and off again by one switch.
- **At the most:** at each stage the engine shows the ratio of optimized to written plan of that
  stage's reference (section 5.3), within the tolerance `prototype-widths` measures; a query
  outside it is either cured or listed, with its cause, among that stage's named differences.
- **Written plan:** what `planner::plan` makes with every optimizer switch off. Every comparison is
  against it.
- **Answers are the same** when optimized and written agree as a multiset, with the ORDER BY columns
  by position, floats by the line's `golden(…)` class, and an unordered LIMIT by its count, or as a
  multiset where the written answer is shorter than the cut and nothing is skipped. The order of
  tied rows is not SQL's to fix (#306); the comparator takes the ORDER BY columns from the topmost
  sort of DataFusion's plan at one partition, found as `order_hazard.rs` finds its sorts and mapped
  through the projections above it (`output_ordering()` drops a key the output lacks), which the
  order never touches. A sort key that is not an output column leaves the line compared as an
  ordered sequence. The ordering hazard (`test_support/order_hazard.rs`) is the query's, read off
  DataFusion's plan as today; reordering joins cannot create or remove one, so it is not checked
  again on the optimized tree.
- **Worse** is a ratio of optimized over written above 1.10, per query and mode, in either of:
  - **bytes**, the `.cost.txt` total at sf1, every pre-run included; checked at every task;
  - **time**, on the H100 at sf40 `tp1_single`, in `time-session` at the end of the chain, with
    the statistic of section 5.4.
  Peak memory above 1.10 is named, and an out-of-memory blocks. Below 1.10, a rise is named with its
  query and cause. The prototype has 8 of 650 runs dearer (tpcds q16 by 0.02 %, q24 by 0.9 %), so a
  zero bar fails on the prototype too.
- **A query over the bar** is either fixed, or the rule stays off for it by a stated plan-time
  condition. It is never met by raising the bar, and never accepted as it is: the bytes check has no
  exception list.

Out of scope: CTE reuse (#101), predicate pushdown into the reader (#71), broadcast joins (#140),
budget enforcement at run time (#182), aggregates re-planned around a new join order, the engine's
memory pool (#148), and the parts of the prototype's report that no rule reads.

## 2. What was measured before the specs

The prototype, sf1, in its own (pandas) bytes; the reference (section 5.3) measures again in the
engine's widths (#301), and every figure here that a spec relies on is read again from it before
that spec is frozen. Cost is the priced run over the written plan's, totals over the corpus (probe
plans and stopped runs included). Answers equal the written plan's in every variant; the whole
pipeline reproduces its committed costs on 130 of 130. `F` is the filters, `O` the order, FULL the
whole prototype.

**`tp1-single`, 48 tpch and 82 tpcds queries:**

| variant | tpcds | to FULL | tpch | to FULL |
|---|---|---|---|---|
| F on the written plan | 0.616 | 1.36 | 1.000 | 1.18 |
| O alone | 0.613 | 1.35 | 0.850 | 1.00 |
| O, then F in flight | 0.460 | 1.016 | 0.850 | 1.00 |
| **O, lost builds run first, then F in flight** (section 4.2) | **0.453** | **1.001** | **0.850** | **1.00** |
| FULL (two passes, replan, kept builds) | 0.452 | 1 | 0.850 | 1 |
| FULL, NDV from footer bounds | 0.459 | 1.014 | 0.866 | 1.019 |

**`tp4-single`, the same queries:** F 0.537, O 0.632, O then F 0.410 (1.045 of FULL), FULL 0.392;
tpch q20 1.17 over written under O. Lost builds run first was measured on 25 queries only (the ones
with the largest gaps, not a sample): in flight after O 1.285 of FULL, lost builds first 1.066,
totals.

- **Totals hide single queries.** In flight after an order that saw no build, against FULL at
  tp1: tpcds q17 2.23, q13 1.74, q85 1.29, q15 1.17, q64 1.16, q29 1.10; tpch q20 1.22. The order
  moves the fact scan out of the filtered join's probe region, and the filter cannot reach it.
- **Lost builds run first** brings q13, q29 and q85 within 5 % of FULL and q17 to 1.05. It leaves
  q15 1.17 and q64 1.16, which have no lost build, and q45, q90 at 1.05. At tp4 it leaves q64 1.19
  and q25 1.07; six queries probe there (q3, q13, q17, q25, q29, q85), and q3's probe saves nothing
  (+1.4 %). At tp1 it probes 8 builds in 4 of 82 tpcds queries. A cost gate on the build does not
  replace it: g = 0.01, which fits tp1 (tpcds 1.008 of FULL), gives 1.203 at tp4.
- **The gain is the pre-run's pruning,** not its row counts. tpcds q13 at tp1: the pre-run cuts
  `store_sales` from 24 row groups to 6, 0.570 of written, against 0.984 without it, while the
  in-flight survivors are the same either way. q17 at tp4 goes from 0.854 to 0.167 with no in-flight
  pruning at all. q85: `web_sales` from 6 groups to 2.
- **tpch q20 stays 1.22 over written** under O and under lost builds first, since its build is not
  lost. Its `LIKE` is estimated at 40,000 rows and is 2,127; priced by the estimator, its new order
  looks 0.69 of written. Its `part` build run first as if lost gives 1.080 at tp1 and 1.048 at tp4.
  The same test catches tpch q2 (`LIKE '%BRASS'`, estimated 800) and q16 (`NOT LIKE`, 1 − 0.2): run
  first, q16 is 1.119 of written at tp1 and 1.081 at tp4, q2 0.557 against 0.460 at tp1.
- **Replan is 0.1 %** of the saving, measured with builds run first and kept.
- **Guessing NDV fails the bar.** Executed without NDV: q94 2.10 of written, q33 1.16.
- **HyperLogLog is enough** (max error 1.7 %; same totals). **Composite keys are not optional:**
  without a list the estimator keeps fewer orders or picks worse ones.

Priced only, never run: every statistics comparison of section 3.5. Not measured at all: lost builds
first over the whole corpus at tp4 and at the row-group and sized modes, sf40, anything on a device.
Section 10 lists what is measured before the specs are written; its results go into this section.

## 3. The shape

### 3.1 Where things live

    DataFusion plan
      │ translate                                   (unchanged)
      ▼
    GpuNode tree, seed sizes          size without refusing (3.2)
      │ remap the loaders ── optimizer::order (clusters, DPhyp, orient, disassemble)
      │                       reads the StatisticsCatalog
      │                       any error: the written tree, logged
      ▼
    estimate (budget) ── remap ── validate ──► planner::plan's result: no pre-run, ever

    optimizer::plan_and_run<S: Session>        (the only door that executes before the main run)
      plan ── lost test ── pre-runs ── prune, order again ── run, filters in flight
                                                               │ BuildDone ──► observer
                                                               │   ──► prune an unstarted scan

- **The component.** `peacockdb-core/src/optimizer/`, below `planner` in the dependency order for
  ordering: `planner::pipeline` calls `optimizer::order`, which reads `plan` and the wiring
  functions, moved into a module both may use. `optimizer::plan_and_run` sits above `planner` and
  takes a `Session`; `executor` calls neither. `COMPONENTS` and `SURFACE` in
  `test_source_formatting/visibility.rs` and the component list in `lib.rs` move with it.
- **Two doors.** `planner::plan` stays pure and returns the order made with nothing measured; every
  plan golden is its output. `optimizer::plan_and_run` is the only code that executes a pre-run.
  Until `probe-first`, the corpus opt cells and the benchmark's opt arm call the planning door with
  the optimizer's knobs (`planner::plan_optimized`; `planner::plan` keeps its signature with every
  knob off) and run with the observer. `gpu-session`, just before `probe-first`, makes the door with
  its CPU twin and moves the CLI's flagged runs to it; `probe-first` fills it and moves the opt
  cells and the opt arm. Fused plans, `test_node_timing` and the prefill (which plans every case
  before a session exists) use the written tree.
- **Where the order is made: the GpuNode tree**, between translation and validation. Two other
  places were tried or read: a DataFusion rule between `JoinSelection` and `EnforceDistribution`
  (a toy: 297 of 297 answers right in its last version, but the second gave six wrong ones, it
  needs a saved plan for anything that runs a plan twice, and its plans are not comparable with the
  prototype's as text), and a logical rule (no lanes, no footers, undone by `JoinSelection`).
- **DPhyp is not ported.** `join-order` calls `peacockdb_dphyp::solve`, the crate the prototype
  already calls through its C ABI, so both sides enumerate with the same code and the same tie rule
  (the first strictly cheaper split stays, `enumerate.rs`). Both number relations by the seed
  tree's loader ordinal (a loader's position among the loaders in the order `<mode>.plans.txt`
  prints them) and list edges in that order; a relation that holds several loaders (an
  aggregate, a union, a nested cluster) takes the lowest of their ordinals.
- **What is reused, measured:** `shuffled`, `merged`, `drop_null_keys_below_shuffle` and
  `co_partitioned` take GpuNodes; taken off and called again they give an identical tree for
  every hash join of the three benchmarks at five modes (a lasting test from `clusters` on).
  The second translation of `tp4-sized` as a remap of the loaders is equal in 206 of 206 queries.
- **What is ported, not reused:** the lanes of a new join (`planned_lanes`, by relation mask), the
  one-lane root, the hash restored where a node above reads it (`_reads_hash`,
  `_hash_joined_on`), where a residual goes, the output schema and names of the root. About 110
  Python lines. `keyed_join` is split: its tail works on nodes; the rest is DataFusion's. A new
  order assembled over GpuNodes in Rust has not been run by anyone; `join-order` runs it first.
- **Sizes.** Sizing precedes ordering, because orientation reads batch counts. The seed tree is
  sized, ordered and sized again. The prototype keeps the written plan's batches at every mode, so
  at `tp4-sized` a loader the engine sizes again differs from stage OF's; `order-on` names it.
- **Scan identity.** A scan is named by its loader's ordinal in the seed tree. The ordinal is
  carried through rebuild, orientation and disassembly, and every rule that compares a scan across
  two trees (the lost test, the override, the decision log) reads it. tpcds repeats `date_dim` in
  one query, so a table name is not an identity.

### 3.2 Failure

- **Before the main run,** any error from ordering, wiring, validation or the estimate discards the
  ordered tree; the written tree, which the order never consumes, runs, and the log names the
  error. The optimizer returns errors and never panics. That covers: no key between two sides, two
  many-row sides under one-row edges, disagreeing `null_equals_null`, a column type without a
  width, an empty schema, the recipe depth cap (#169), and a budget refusal of the new tree.
- **A failure only one backend can have** (a pre-run that fails or runs out of memory, a failed
  `KeySummary` call) is an error in a corpus or benchmark run, as a missing sidecar is, so the CPU
  and the device never decide differently there. In production it is logged and falls back: a
  failed pre-run runs the order made with nothing measured, filters in flight; a failed summary
  skips that filter. A planted failure is red in the corpus and a logged fallback in the CLI.
- **A refused written plan.** Sizing for the order does not refuse (`estimate` without the budget
  check); the budget is checked once, on the tree that will run. A written plan the budget refuses
  while its ordered form fits is a gain, listed apart: the written tree is priced too, to list it.
  The budget wins over the guard, a named difference from the prototype. No sf1 plan is refused for
  the budget, so a planted budget tests the gain. At sf40 `tp1_single` q17, q25 and q29 are refused
  written today (`cases.csv`); `time-session` reports them opt-only, so the time verdict on lost
  builds first rests on q13 and q85.
- **Statistics.** A missing or stale sidecar is an error in a corpus or benchmark run and a logged
  fallback in production. A corpus test fails if any corpus query takes the fallback.

### 3.3 Filters in flight

A join is a session per lane and its probe region is held from time zero until every lane leaves
build; a scan in that region has no executor yet; row groups reach the reader per call. So the
driver swaps the mapping of an unstarted scan at `BuildDone`, in the same run. Confirmed by reading
the driver for hash, nested-loop and cross joins; not run on a device.

**Proved first, on a device.** `build-gate`'s first step runs the swap on the L40S through a
test-only hook. It holds when a list of queries the spec fixes, at `tp1-single` and `tp4-single`,
gives the unpruned answer and the recorded loads show only the survivors read. If it does not hold,
the task stops as `blocked(building)`, and the in-flight design and tasks 4–7 and 16 are redrawn
before the chain goes on. On the device, `key-stats` makes `KeySummary` by one call,
`peacock_key_summary`, on the build batch where it is resident. The call reads the build key
column on the device and moves the range, the NULL count and at most 50 values to the host.

- **The build gate.** Today each lane sets its build as soon as its batch arrives. Over a
  `GpuInterleave`, or an empty lane, lane 0's batch is gone before lane 3 finishes, and whole-build
  statistics are impossible. The gate: a join's lanes set their build only once every lane has a
  batch or is done. It is unconditional, because a schedule that differs with a switch is two
  schedules. It changes step order only, and adds no deadlock: the probe region is already held
  until the last lane, and no build waits on its own join. A mock test covers lanes that finish at
  different steps.
- **The condition.** A batch or done on every lane, held as one entry per lane: empty lanes are
  dropped by the scatter (tpch q2 at `tp4-sized` has `[[],[],[],[1]]`), and a list of batches
  would shift the rest.
- **Key summary.** One type, `KeySummary`, and one reducer for every path: exact minimum, maximum,
  NULL presence, and up to 50 distinct values, of integer, date, timestamp and decimal keys (no
  floats, no strings), merged over lanes. It opens one timed region, its device time is reported
  apart, and it compiles on every cuDF the CI builds. The observer's total is no line of a run's
  output, so the device text and the CPU text stay equal. The benchmark reports it in its trailer
  (`multi-plan-runs`), and the CLI prints it (`gpu-session`).
- **The override.** Refused, loudly, on a shared source, a scan outside the join's probe region, a
  join that keeps unmatched probe rows or has NULL-equal keys, or a group outside the planned
  mapping; a scan of the region has never started at that moment, and fused plans take no observer.
  A scan may be reached by several builds; survivors intersect with the planned mapping. Batch shape
  after pruning as the prototype: re-partition for the single and row-group modes, keep the batches
  less the dropped groups for sized, by a batch-shape function in `plan/partition.rs` beside
  `plan::partition` (today's `partition`, moved unchanged), which the translator and the remap call;
  the mode and target travel on the node. No survivors keeps the lanes with empty mappings, since
  `partition` refuses an empty list.
- **The executed mapping** reaches every reader of the planned one: run text, recorded loads, the
  nsys check. It is printed on the load's figure line; the node line keeps the planned mapping, so
  the sf40 digest over node lines (5.1) is not moved by a run. The goldens would otherwise print
  groups that were not read.

### 3.4 The decision log

One text per optimized run, the same on CPU and device byte for byte: for every cluster its
relations, the order chosen or the wall and its first lacking statistic, the guard's verdict; for
every build with order on, its estimated and true rows; every filter's scan, its survivors and the
build that reached it; every pre-run, what it pruned and its outcome; every composite set the
estimator asked for and did not find. Numbers are printed as rounded integers. `opt-identity` owns
the type and its text; each later task adds the lines it holds against the reference (section
5.3). `estimator` adds none, since nothing estimates while planning there. The log carries every
fact parity compares but the per-node figures and default marks, which the parity renderer draws
from the estimator (`join-order`). A build's estimated rows print with the order on.

The filters write a `build` line per `BuildDone` with `filters` alone too, as stage F does. Order
adds `estimated=` to it (`join-order`). With `order` on and `filters` off, the observer writes the
`build` and `scan` facts.

**Determinism.** Every cost and estimate is rounded to whole bytes or rows before anything compares
it: inside DPhyp's cost callback, in the guard, in rule 3's 0.98 test, in orientation and in the
pre-run bound. Orientation's batch count reads a side's unrounded rows, and the product it
compares is rounded. The reference rounds at the same places. So `pow` and libm variants between
hosts cannot pick a different order.

### 3.5 Table statistics

`peacockdb analyze <dir>` counts, in Rust: NDV (exactly up to 65,536 values, HyperLogLog of 14 bits
above, held between the bounds the footer and the count give: at least the largest chunk
`distinct_count`, at most the non-NULL rows and, for an integer, date, timestamp or decimal column,
its span; a set at most its rows), mean string length and the composite keys named in a list file.
It writes one sidecar per dataset. The planner takes a `StatisticsCatalog` argument; DataFusion's
`Statistics` is never filled, because DataFusion's own plans would move and the written plan with
them. `table-stats` also owns the footer range reader and its cache (footers read once per session
per file), which the filters and the estimator both read.

- **Where.** Committed sidecars live in `testdata/stats/`, pbench included: without one no pbench
  cluster is ordered, and pbench is the dataset of NULL and join-type edges. In production the
  sidecar lies beside the data, or at `--stats <file>`. The composite list is
  `testdata/stats/<bench>.composites`, one `table(col, col, …)` per line, shared by the benchmark's
  scales; `analyze --asked <log>` inserts the sets a decision log names as asked and not found (rule
  8 below). A dataset without a list runs rule R as is.
- **The fingerprint** hashes the flat columns' footer statistics, as the prototype's does, so one
  sidecar fits a dataset whichever embeddings it holds. The committed format 2 files became format
  3 by a recount whose every count equals DuckDB's, and the exact counts of sf1 stay the test's
  oracle. `analyze --exact` makes the exact sidecars, `<bench>.sf<N>.json`, and their
  byte-for-byte recount in the pipeline, in place of `gen_stats.py`; the HyperLogLog sidecar of
  the same data, `<bench>.sf<N>.hll.json`, is checked against them within 2.1 %, the largest
  measured over every tpch and tpcds column and set at sf1 (tpch's `lineitem(l_partkey,
  l_suppkey)`, 1.0209). The prototype's `stats.py` reads format 3.
- **Exact and estimated.** sf1 goldens read exact counts. One CI pass at sf1 reads a HyperLogLog
  sidecar, opt over written only, since production reads HyperLogLog and its orders differ from the
  exact ones on 3 tpcds queries, q17, q25 and q29. sf40's sidecar is HyperLogLog, counted once from
  the `tpch-sf40` and `tpcds-sf40` buckets, committed.
- **Checks at load:** an entry that contradicts the footer (NDV over rows less NULLs, under the
  largest chunk count, over an integer range) is dropped, not repaired.

**When a cluster keeps its written order (rule R).** Owned by `clusters`, over the per-statistic
lookup `estimator` exposes. A join cluster is reordered only if every statistic the following needs
is present; otherwise the cluster keeps the plan's order and orientation, whole, and the decision
log names the first lacking table, column or set. Nothing else about the query changes: filters and
other clusters proceed.

1. **Key of a base table.** Needs the column's NDV from the sidecar. Rows, NULLs, minimum and
   maximum come from the footer of the row groups the scan reads.
2. **Key that is no base column** (an aggregate's group key or value, a computed column, a union's
   column, a NULL literal). Needs nothing. A group key's NDV is its base column's, capped by the
   groups; any other is its relation's rows; its domain is not used.
3. **Several keys of one table.** Needs the set's NDV, in this order: counted in the sidecar; rows
   less NULLs, if the set contains a column whose NDV is at least 0.98 of its rows less NULLs, or a
   counted set that is; the product of the single NDVs, if that is at most rows less NULLs. If none
   applies, the set is unknown and the cluster is kept. A product larger than the table is never
   taken as evidence that the set is a key. The 0.98 is HyperLogLog's slack. `analyze` clamps
   `o_orderkey` to its rows, so q7 is ordered at 0.98 and at 1.0; a planted set tests the slack.
4. **Keys of several tables, or with one that is no base column.** Needs nothing: the product,
   capped by the side's rows.
5. **Width.** Needs nothing. A string without a mean length counts its offset (4 bytes).
6. **Filter columns.** A base column needs its NDV. A predicate with no statistic to speak to it
   (LIKE, two columns, a computed operand, an aggregate's value) is 0.2. A lacking base column
   that it names still pins its cluster, as the prototype reads it.
7. **The guard.** After ordering, the estimator prices the whole plan both ways; if the ordered one
   is dearer, the written plan stays. The guard shares the estimator's errors: without condition 1
   it misses q20.
8. A set the estimator asked for and did not find is recorded in the decision log, so `analyze`
   can count it.

Measured, priced, at the committed sidecars: R walls 1 of 33 tpch clusters (q5, 0.28 % of the
saving) and none of 221 tpcds clusters; R leaves q54 over 2 % above written, and with the guard no
query is priced over written at any of five modes with exact counts, nor at `tp1-single` with
HyperLogLog counts (the only mode measured so). With no composite list at all: 3 and 33 clusters
walled, 9.3 % and 14.3 % of the saving. The literal rule ("any lack") walls 70.5 % and 16.5 %,
priced; the HyperLogLog figures here and above were measured with an estimate of every count, before
`table-stats` counted exactly below 65,536 values. A test runs R over HyperLogLog counts.

## 4. The rules

### 4.1 What fires where

| rule | on the written plan | on the ordered plan |
|---|---|---|
| filter, build with a filter and no join | in flight | in flight |
| filter, build with a filter, a join or both | in flight | in flight |
| order | — | DPhyp, TES, orientation, disassembly, rule R, guard |
| lost builds run first | the pre-runs' pruning | ordered again over the pruned scans, then the in-flight filters |

One pass, not the prototype's two: admissions merge, since nothing has to be ordered between them.
The prototype's "rounds" (inner builds before outer) are the schedule's own.

### 4.2 Lost builds run first

The sequence: order, rule R, guard; the lost test; if it fires, the pre-runs and their pruning, then
order, rule R, guard again over the pruned scans; then the main run with filters in flight, always.

1. **Candidates** are the written plan's builds with a filter and no join.
2. **Reached** is judged per (scan, key column) on the ordered plan, by every filter build, with or
   without a join. A candidate with one unreached (scan, column) is **lost**. A pair reached by
   another, weaker build counts as reached; the log names which build reaches it.
3. **If one candidate is lost,** every candidate of the query runs first, each as its own plan: a
   copy of the build subtree from below its wiring, projected to every column the estimator reads
   from that side, unloaded, validated (`check_output_schema` is skipped, since it wants
   DataFusion's schema). All or none: measured and estimated builds mixed give worse orders (tpcds
   q25: 0.28 to 0.70 of written).
4. **The pre-run prunes.** Each pre-run's `KeySummary` prunes, at plan time, every scan its
   candidate reaches on the written plan, under the filter's own rules (join types that drop
   unmatched probe rows, NULL-equal keys, no shared source). It is safe wherever the new order puts
   the scan, because the written join drops those rows anyway and an all-inner cluster keeps that
   join's predicate. The main tree carries the result as planned mappings, under the batch rule of
   3.3, and is not re-sized; the OPF reference does the same. In-flight survivors intersect them;
   the log names both. A test puts a non-inner join in the cluster, and tpcds q13 at
   `tp1-single` lands within tolerance of its reference.
5. **What a pre-run feeds.** Its rows, NULL shares, and the NDV of every projected column and of
   every key set the cluster's edges read (clamped per lane at tp4) overwrite the estimates at every
   node from the build's coalesce down to the cluster's relation, through wiring, picks and the
   NULL-key filter, and the second order is estimated over the pruned scans. Orientation and the
   guard read the overwritten figures on both plans they compare. The log's estimated-against-true
   line for such a build is the pre-run's, so a miss it corrected is still shown. A test runs a tp4
   build behind a NULL-key filter.
6. **The bound.** A pre-run whose estimated cost (over every node, the conf weight times estimated
   rows times width) passes a fraction of the written plan's, by the same measure, is not run,
   and the query keeps the order made with nothing measured. `prototype-probe` sets the fraction
   from the whole corpus at five modes, as the one that makes OPF's summed cost least (section 10).
   If q20's condition is the second one of 4.3, the bound must also let q20 in and keep q16 out at
   every mode. The `part` build's estimated cost over the written run is, at tp1 and tp4, in pandas
   bytes: q20 7.87 % and 4.85 %, q16 18.23 % and 11.36 %, q2 8.51 % and 5.14 %. So the bound lies
   about in [7.87 %, 11.36 %), a window over the written run's measured cost, derived again in the
   estimated measure and engine widths by `prototype-probe`. q2 probes at tp4,
   and at tp1 if the bound is above 8.51 % (0.557 of written against 0.460 at tp1, 0.560 against
   0.501 at tp4); a probe that does not pay is listed by name, not met by the bound.
7. **No device state is kept.** The builds run again inside the main plan. Paid twice, the builds
   are 1.1 % of tpcds cost if every query probed, and 0.06 % under this rule at tp1 (0.36 % on the
   tp4 queries). Every pre-run's batches are dropped before the next `begin_plan`, with a test
   (`multi-plan-runs`).

A run of several plans is one golden section: `--- pre-run k ---` trees, then the main tree.
`cost_text_from_cpu` sums every node line, so the bytes bar pays the pre-runs. Records gain a plan
ordinal; `device_us`, `load_us` and bytes sum over plans; peak memory is the largest of them; the
schema-validation hook runs in every plan, and the NVTX case range names the plan it is around
(`<case> plan <k>`, one level, no name meaning plan 0). Plan goldens hold no pre-run.

### 4.3 tpch q20

q20 stays within the bar by a plan-time condition; accepting 1.22 is not an option. The condition is
the narrowest of these that brings q20 within the bar: conditions 1 and 3 are tried by
`prototype-stages`, 2 by `prototype-probe`, each with its cost on every other query; the narrowest
gives up the least of the other queries' summed saving over five modes:
1. an estimate for `LIKE` better than the default 0.2, from a sample of each string column (the
   order fires, with a better estimate);
2. a build whose estimate rests on a default selectivity counts as lost (the order fires after that
   build is run first; measured on q20: 1.080 at tp1, 1.048 at tp4; also q2 and q16, section 2);
3. the written order kept where a cluster's order rests on a default selectivity of a build: the
   order differs when that default is a tenth of it or ten times it. Walling every cluster with a
   default selectivity costs 61 % of tpch's saving; the condition must be narrower.

Condition 1 is chosen and lives in `estimator` and in every stage's estimates. Condition 3 is not
built. Stages O and OF apply condition 1; if 2 is chosen, stage OPF applies it, and
`probe-first-on` lists q2 and q16 against the bound.

### 4.4 Kept from the prototype

Clusters and their walls, one-row cross joins (#320), TES by conflict detection, C_out in bytes, the
pair budget of 10,000, orientation's term (its open question is #294), the candidate, lift,
clustering and survival rules, the NULL rules. Retained by decision, not only because they were
measured: the decisions the prototype kept on a pandas-byte comparison are not re-run.
`prototype-stages` and `prototype-probe` price each stage in both widths and name each query whose
ratios in engine bytes (#301) and in pandas bytes lie on two sides of 1.0, as the list a second
look at a decision starts from.

## 5. Control

### 5.1 Checks

| what | how it can go red | from |
|---|---|---|
| **Invariance** | switches off: every plan golden unchanged; for the run-time rules, the CPU corpus with the observer asserted absent and counters zero | every task |
| **Bytes, opt over written** | a cost-report check per (query, mode): `opt ≤ 1.10 × written`, reading the `.opt.cost.txt` and the `.cost.txt` beside it; no exception list, and a test keeps it so | `opt-identity` |
| **Coverage** | one opt section per enabled (query, mode) of the registry; a missing or skipped one is red, and the number of pairs has a floor; a planted bad rule and a missing section each have a red test | `opt-identity` |
| **At the most** | per query and mode: opt over written in the engine against the reference of the stage that is on (5.3), within its tolerance or among its named differences; and a floor on fired filters, reordered clusters and pre-runs, counting only the rules that are on, so a rule that never fires is red | `filters-on` |
| **Parity with the prototype** | the decision log and the ordered plan text, compared with the stage's committed reference: per-node estimates, clusters, orders, survivors, outside its named differences | `estimator`, `clusters`, `join-order`, each enabling task |
| **Dark rule** | a dark task runs the CPU corpus with its rule on, in tests only: answers against written, bytes under the bar; nothing from that run is committed | `filters`, `join-order`, `probe-first` |
| **Answers** | section 1's rule, the CPU corpus and the device cells at all five modes, pbench included; the conflict tests of `test_conflicts` ported (`join-order`); one case per shape of section 8, its cluster and its lift (`clusters`) and its answers under a new order (`join-order`); the end-to-end, join-fixture and whole-plan suites also with every rule on | every task that changes execution |
| **Device equals CPU** | the rendered run and the decision log, text equal | every task that changes execution |
| **sf40 orders** | `order-on` and each enabling task after it commit, per dataset and mode, the written and opt sf40 plans and decision logs of `planner::plan_optimized` and the lost test, made without running from the buckets' data on a host its run picks (`goldens/<ds>.sf40/`), with the digest of the sf1 `.opt.cpu.txt` sections' node lines, run figures stripped, they were made beside; CI is red when that digest differs, on a new refusal, or on a plan the guard did not price; opt over written at sf40 by the estimator, and each order that differs from sf1's, are reported in `llm-wiki/artifacts/<task>/`, not judged | `order-on`, each enabling task after it |
| **Time and peak device memory** | section 5.4 | `time-session` |

**Named differences.** Each stage of the reference has a committed list (query, mode, cause), such
as a loader sized again at `tp4-sized` or a scan started in the engine's schedule and not in the
prototype's. The lists start empty in the reference; the enabling task that first shows a stage in
the engine fills its list and owns the test that each listed one still differs. Only the bytes
check has no list.

The existing base-SHA cost gate leaves `.opt.cost.txt` out (`collect_cost_goldens` takes any
`*.cost.txt` today); opt goldens are judged against written ones only. Otherwise an enabling task,
which moves every opt section, is red against its own base. In CI, peak memory is the accountant's
figure, a lower bound; the device's high-water mark is measured in `time-session`.

**Device equals CPU is not in a PR's CI:** `gpu-tests` runs on a push to master or a dispatch. A
task that changes execution is done only with a green dispatch of the pipeline on its final commit.
Where no device is available, `join-order`'s device run moves to `order-on`.

### 5.2 Identity and "on"

**An optimized run has its own identity** in everything that records one: `opt` in the case name (a
written case keeps today's name), the golden and tree files, the record heading and
`gpu-result.opt.txt`, whose sf40 answers meet DuckDB's as written ones do (`time-session`). The
registry gains no column: an opt cell exists exactly where its written cell is enabled. No task of
this chain rewrites a committed written file; `df-guards` is expected to move none (section 8), and
any it moves are named in its signoff with their cause.

**"On" means the opt cells' knobs.** `OptimizerKnobs::default()` and the CLI's default stay off
until the end; the end default is the project owner's decision, recorded in `port-close`. The opt
cells start with every rule off, so at `opt-identity` each opt golden equals its written one, and
coverage is checked from there. `order-on` adds one opt cell with `order` alone, at `tp1-single`.

**The CI tiers.** New goldens (`.opt.cpu.txt`, `.opt.cost.txt`, the decision log) are regenerated
by the same command as the rest; `opt-identity` measures the added CPU and device minutes and names
the tier each cell runs in. The GPU job never runs on a PR; opt cells on the device run in the
dispatch. `order-on` adds the HyperLogLog pass of section 3.5.

### 5.3 The reference

Three tasks (`Kind: production`, after `df-guards`, whose plans they read) add the engine's variants
to the prototype's `run.py`, behind one switch, each stage at five modes for tpch and tpcds:

| stage | variant | made by | held to it |
|---|---|---|---|
| written | the written plan, in the engine's widths and lanes | `prototype-widths` | every stage's denominator |
| F | filters in flight on the written plan | `prototype-stages` | `filters`, `filters-on` |
| O | order, rule R, guard, q20's condition 1, at `tp1-single` | `prototype-stages` | the `order`-alone cell |
| OF | O, then filters in flight | `prototype-stages` | `order-on` |
| OPF | O, lost builds run first with their pruning and bound, O again, then filters in flight; q20's condition 2 if chosen | `prototype-probe` | `probe-first`, `probe-first-on` |
| stop | OPF stopped at a build more than twice off its estimate, ordered again with the stopped builds measured, the builds kept | `prototype-probe` | the trigger (section 9) |

- **In the engine's widths and lanes.** The variants price bytes by #301's table and place rows in
  lanes as the engine does. Both sides write `batch_rows`, so each side's per-batch overhead is
  taken out and the written plan's cost is equal per node, with a test; lanes are equal wherever
  a scatter's input is. x is the largest relative gap of the raw totals, and "At the most",
  comparing two ratios, takes 2x. The rounding of section
  3.4 is applied at the same places.
- **In flight in the prototype's driver.** The build gate, the observer and the swap of an
  unstarted scan, as 3.3 gives the engine; the prototype's schedule is stated against the
  engine's, and the survivors file prints which scans had started at each `BuildDone`.
- **Files.** `scripts/exec_model/testdata/reference/<bench>/<stage>/`: per-node estimates, clusters,
  orders and plan text where it differs from written (`<mode>.ordered.txt`), survivors, costs, and
  the digests of the inputs each section was made from (`prototype-widths`). Only `run.py
  --reference` writes them, never a default run, and it resumes where it stopped. A change that
  moves an input makes the moved sections of every stage again. A rebase that carries a change to
  them re-verifies every parity task.
- **Not frozen.** The prototype may change; the reference moves only when those files are
  regenerated, in a commit of its own.
- **Its figures** (whether they reproduce sections 2 and 10, and each difference) go to
  `llm-wiki/artifacts/<task>/` of the three, which their signoffs point to. The second batch of
  specs (section 9) is written from them.
- **A query over 1.10** of written in F, O, OF or OPF blocks the task that made it, with its figure
  and a proposed condition, since the engine would be held to it.
- **Answers** are held to the committed `duckdb-result.txt`, rows or fingerprint, as the written
  stage proves it can be.
- **pbench** has no reference: it is held to the bytes bar and to answers only.

### 5.4 Time

`time-session`, after `probe-first-on` (and after `replan-on`, if that opens), on the H100 at sf40
`tp1_single` over the device list (47 tpch, 77 tpcds), measures only; its spec states the rounds,
the list and the hours (more than 4 by the committed figures: one written arm took 65 minutes for
130 cases), and it waits as `blocked(approved to build)` until the session is approved.

- **Three arms:** the written plan of the chain's base, the written plan, the optimized plan. The
  first catches what no switch undoes (the sort barrier, the build gate). The base is the commit
  before `df-guards`, a second binary; the spec names the driver that alternates the two processes
  and how each is prefilled. A written query over 1.10 against the base is cured only after it is
  bisected to a chain Q commit, since other chains merge in between.
- **The statistic.** Each round of every arm plans, pre-runs and runs; `plans=[…]` stands beside
  `runs=[…]`. A warm-up round of every arm is dropped (the first run is the slowest in 117 of 126
  committed cells), the leading arm alternates, and n = 10 rounds follow. A query is worse when the
  median over rounds of the per-round ratio, opt over written, of `plan_us + run_us` is over 1.10
  and at least 9 of the 10 ratios are over 1. `device_us` is shown beside it; the written arm's
  spread is reported too, since 12 of 126 committed cells spread over 1.10.
- **The CLI's mode** (budgeted) is timed on the same list in the same session.
- **A query over the bar** is found by turning the rules off one at a time for it in the same
  session, since each rule has its own switch. Its cure is a plan-time condition checked by bytes
  and by sf40 orders in `port-close`; one more session confirms it if any is needed.

Before that session, intermediate evidence is sf1 bytes and sf40 orders (section 5.1) only. The
risk is named: tpcds dimension tables grow slower than its fact tables, so sf40 can pick orders sf1
never priced; the sf40 orders check shows where, at each enabling from `order-on` on.

## 6. Planning time

The trailer gains `plan_us` with the optimizer's share and the pre-runs' time. The optimizer's own
planning has a budget in counts, not time, so the order never depends on how fast a host is: DPhyp
pairs per cluster, footer reads per query and estimator calls per query. The footer and estimator
bounds are ten times the sf1 maximum, set by `join-order` from its sf1 plans, and the pairs keep
10,000.
`order-on` holds its sf40 plans to them. Time is reported in `plan_us` and judged in `time-session`.

## 7. Switches and production

`OptimizerKnobs` beside `PlanKnobs`, default off: `filters`, `order`, `probe_first`, `replan`
(conditional); the CLI takes a variant by name (`--optimize opt`, `--optimize written`), from the
one table the corpus and the benchmark arms read, and its default is `OptimizerKnobs::default()`.
`probe_first` needs both `order` and `filters` and is refused without them; `order` without
`filters` is allowed and has its own opt cell. Production is the GPU engine: `gpu-session` makes a
session outside `test_support`, and the CLI runs on the device with `--gpu` (the CPU stays its
default until `port-close`). Its mode is the budgeted one at 4 lanes, `tp4-sized`'s; it installs no
rmm pool unless `--gpu-pool-bytes` asks (#148 untouched); its pinned cache's default is measured.

What no switch undoes, each with its own invariance test: the build gate; the remap that replaces
the second translation; the split of `keyed_join`; the footer cache; the new device call; the
non-refusing sizing pass; the sort barrier.

## 8. Neighbours

- **Fused plans, the fuser and its baseline** stay on written plans, with no observer.
- **Chain J (`verify-26.02`)** adds each new symbol and cell to its list if it opens; #244 waits.
- **A DataFusion upgrade** (#241) brings `RightMark`: an unknown join type is a wall, with a test.
- **A sort below a join (#322).** DataFusion 45's `EnforceSorting` pushes a sort below a hash or
  nested-loop join that keeps probe order, with its `fetch`: `ORDER BY … LIMIT 10` gives 0 rows at
  one lane and is refused at four, and without a `fetch` the device answers out of order.
  `df-guards` keeps every sort above such a join in our session, with pbench lines that check the
  rows against DuckDB, since at tp1 DataFusion's own oracle is wrong alike. Chain Q reorders after
  DataFusion's rules and does not meet it itself; plain queries do. No committed plan golden has a
  sort below a join, so the guard is expected to move none.
- **A missing NULL count (#323).** parquet 54.2.1 reads an absent `null_count` as `Some(0)`, which
  `planner/parquet_nulls.rs` and the row-group pruning trust. `df-guards` reads it from the footer's
  thrift, as unknown, with a crafted file; `table-stats`' footer reader takes the same function.
- **Shapes a new order meets** (NOT IN's rewrite, promoted `IS NOT DISTINCT FROM`, `__rowmarker__`,
  a limited scan, mark joins, interleaves, grouping sets and DISTINCT, empty sides): one case each,
  in `clusters`, states what it does to the cluster and to the lift.

## 9. The chain

Chain Q, one task per branch and PR, merged one by one as each is done. A rule is two tasks: the
rule, merged dark, and its enabling task, which turns it on in the opt cells, regenerates the opt
goldens, passes the bytes, coverage and parity checks (from `order-on` on, the sf40 orders check
too), and may fix its rule's code. A task after an enabling task branches from it once it is done.
Figures a task produces for later readers go to `llm-wiki/artifacts/<task>/`; its signoff points
there.

| # | task | leaves the engine with | needs |
|---|---|---|---|
| 0 | `port-specs` | no code: this design, the first batch of specs, tickets #322 and #323, chain Q on the board with every task `blocked`; approved conditionally, and changed by later tasks as the chain learns | — |
| 1 | `df-guards` | the sort barrier (#322) and the NULL-count reading (#323), with their corpus lines and upstream checks | 0 |
| 2a | `prototype-widths` | the prototype's written plan in the engine's widths, lanes, rounding and scan names; the reference's mechanics; the written stage (5.3) | 1 |
| 2b | `prototype-stages` | in flight in the prototype's driver, rule R, the guard, the default mark, q20's condition 1; stages F, O, OF | 2a |
| 2c | `prototype-probe` | lost builds first, the bound, q20's condition 2 if chosen; stages OPF and stop | 2b |
| 3 | `opt-identity` | `OptimizerKnobs`, the empty component, variant identity, the decision log's type, the answer rule, the bytes and coverage checks, the base-SHA gate without `.opt` | 1 |
| 4 | `build-gate` | first, the swap of an unstarted scan on a device; the build gate, `BuildDone`, the observer, the override, the executed mapping, mock-tested; nothing on | 3 |
| 5 | `key-stats` | `KeySummary` on both backends, by a device call on the device | 4 |
| 6 | `filters` | the candidate, lift and NULL rules in flight on the written plan; dark | 2b, 5, 8 |
| 7 | `filters-on` | `filters` on in the opt cells, held to stage F | 6 |
| 8 | `table-stats` | `analyze` and `analyze --exact`, the catalog, the sidecars (sf1 exact and HyperLogLog, sf40, pbench), the composite lists, the footer range reader and cache, `stats.py` on format 3 | 3 |
| 9 | `estimator` | cardinality and C_out in Rust, equal to stage F's node lines and mark counts and to OF's guard; the per-statistic lookup and the ask recorder; q20's sample counted by `analyze`; nothing reads them. Left to later tasks: the sizing without the budget, the `asked` lines and set walls, the log's estimate lines (12); the statistics reaching `optimize` (11); the sf40 samples, counted with the first sf40 plans the order is on for (13); the conf weight and the overlay of measured builds (16) | 2b, 2c, 8 |
| 10 | `wiring-split` | the wiring module, the split of `keyed_join`, `joined_schema`, `JoinWiring::swapped`, `wired_cross`, `plan::partition`, the remap of the loaders and of the optimizer's tree; no plan changes | 3 |
| 11 | `clusters` | clusters, walls, conflicts and rule R, `unwire` and the re-wire check of every hash join, with the cluster text equal to the reference's; the shapes of section 8 | 9, 10 |
| 12 | `join-order` | `peacockdb_dphyp` over GpuNodes, orientation, disassembly, sizes, the fallback, the guard, the planning budget, `test_conflicts` ported; dark. From 11: the `asked` lines and rule R's step 3, tpch q5's set wall among them; rule R over HyperLogLog counts with step 3; the verdicts, the fallback, the guard and stage O's text; the order in the `cluster` fact and whether it carries the condition; the hash a node above a cluster reads; a delegate per wiring function it calls; DPhyp's numbering, `-` last; the shapes' answers under a new order, and `test_conflicts.py:218-236` ported; the written order kept at the one-row walls, `test_multijoin.py:479` and `:493` | 7, 11 |
| 13 | `order-on` | `order` on with filters in flight, held to stages O and OF; the HyperLogLog pass. From 11: the statistics in the device opt cells, and the HyperLogLog pass in CI; one null-key test from the three of `filters`, the finder and `can_be_null`; one loader-ordinal function from the three of `filters`, the finder and the carried ordinals | 7, 12 |
| 14 | `multi-plan-runs` | sections of several plans, the plan ordinal in records, sums over plans, the benchmark's opt arm with `plans=[…]` and the paired statistic | 3 |
| 15 | `gpu-session` | the production device session and its CPU twin, `plan_and_run` (no pre-run yet; observer and statistics, catalog and samples, passed through), the variant table in `optimizer`, the CLI on it with `--optimize <variant>` and `--gpu`, the device CLI staged and built in CI | 4, 8, 14 |
| 16 | `probe-first` | the lost test, the pre-runs with their pruning, bound and failure rule, inside `plan_and_run`; the opt cells and the opt arm moved to it; the CLI's statistics and failure rule; dark | 2c, 13, 15 |
| 17 | `probe-first-on` | `probe_first` on in the opt cells, held to stage OPF; q20's condition 2 if chosen | 16 |
| 18 | `kept-builds` | device state that survives a plan change, `GpuMemorySource` | 17, **conditional** |
| 19 | `stop-resume` | a driver that stops, keeps finished builds and hands them on | 18, **conditional** |
| 20 | `replan-on` | the adaptive loop, `replan` on | 19, **conditional** |
| 21 | `time-session` | the H100 session of 5.4, measurement only | 17 (20) |
| 22 | `port-close` | cures of what the session found, the end default, pages, the reference's fate, the tickets' ends | 21 |

Lines 4–5, 8–11 and 14 are independent of each other until 6, 12, 13, 15 and 16; 12 needs 7; 15
needs 4, 8 and 14, and 14 and 15 are built just before 16, so that the door has a caller from the
task that makes it.
Each spec names the sentences of `architecture.md` and `build-test.md` its task rewrites; pages are
not left to the last task.

**Two batches of specs.** The first, frozen now, needs no figure of the reference: 1, 2a–2c, 3–5,
8, 10, 14 and 15. The second is written in two parts: 6, 7, 9 and 11–13 from `prototype-stages`'
figures once it is done, and 16, 17 and 21 from `prototype-probe`'s; those tasks stay `blocked`
until their specs are frozen. Until then each has an outline under its own name: what it leaves,
what is settled and what waits for the figures; its spec replaces it. `port-close` is specified from
`time-session`'s figures.

**Tasks 18–20 are `blocked`, with a one-page outline each; their specs are written when the
trigger opens,** since their scope depends on tasks 3–17. The trigger is read off the reference, in
one unit: it opens only if both hold:
- the stop variant saves at least 2 % of OPF's summed cost over the five modes, in either bench
  (a query OPF leaves over the bar blocks `prototype-probe` instead);
- kept device state is the cheapest cure, with the reason in `llm-wiki/artifacts/probe-first-on/`.
Otherwise they leave the board, and their figures go into that file.

## 10. Before the specs

Before the first batch: the two DataFusion findings filed as tickets (#322, #323) and the source of
the ORDER BY columns for the answer comparator (#306, section 1); both settled.

Before the second batch, by `prototype-stages` and `prototype-probe` in engine widths, their
results in their artifacts and in section 2: lost builds first, with the pre-runs' pruning, over
the whole corpus at five modes, and the bound of 4.2 set from it; q20's three conditions (4.3), with
their effect on every other query, q2 and q16 by name, and the one chosen.

The device question (the swap) is the first step of `build-gate` (3.3); the sf40 plans are made in
`order-on` and each enabling task after it (5.1).

## 11. What can go silently wrong

| risk | guard |
|---|---|
| a filter drops rows another reader needs (shared source, scan outside the region, `Right`, `Full`, `RightAnti`, NULL-equal key) | pruned equals unpruned over every join type, side and NULL; the driver refuses the override |
| a pre-run prunes a scan the new order moved away from its join | the written join's predicate stays in the all-inner cluster; a test with a non-inner join in the cluster |
| a lane shifts where a build lane is empty | four-lane builds with empty lanes, both backends, against the unpruned answer |
| footers: absent, truncated, NaN, decimal scale, an absent NULL count | a crafted file per case: survivors hold every group with a matching row |
| an unordered limit answers other rows | lifts stop at limits; a test on `scan-limit` under a join |
| CPU and GPU decide differently | the decision log, byte for byte; rounding at every comparison; a one-backend failure is an error in the corpus |
| an order invalid for a non-inner join | every order the TES admits, on every shape, against the written answer |
| statistics wrong but matching | load-time checks; no guarantee against a lie that passes them, stated |
| the ordered tree refuses or runs out of memory | section 3.2; peak memory compared; the sf40 refusals listed before and after |
| a pre-run costs more than it saves | the bound of 4.2; pre-runs paid in the bytes bar |
| a pre-run's batch read by the main plan | batches dropped before the next `begin_plan`; handles restart per plan |
| an order picked at sf1 differs at sf40 | the sf40 orders check at each enabling from `order-on` on |
| the reference drifts under the chain | written only by `run.py --reference`; a rebase carrying a change re-verifies parity |
| stale sidecar | an error in the corpus, a fallback in production, both logged |
| kept handles alias another plan's table (conditional) | ids monotone per executor; a kept batch read after a new plan errors |

## 12. Interfaces

| item | where | owner | read by |
|---|---|---|---|
| the written stage, x, the reference's switch and `--reference` | `scripts/exec_model/` | 2a | 2b, 2c, 7, 13, 17 |
| stages F, O, OF, their named differences; the default mark | `scripts/exec_model/testdata/reference/` | 2b | 2c, 6, 7, 9, 11–13 |
| stages OPF and stop, the bound | `scripts/exec_model/testdata/reference/` | 2c | 16, 17, 21 |
| `OptimizerKnobs`, the `written`/`opt` variant | `planner`, `test_support` registry and corpus macros | 3 | all |
| decision log type and text | `optimizer::log` | 3 | 4–17, `analyze --asked` |
| `BuildDone`, `RunObserver`, `Decision`, the executed mapping in `RunReport` | `executor` | 4 | 6, 16 |
| `KeySummary` and its device symbol | `executor`, `cpp/` | 5 | 6, 16 |
| `InFlight`, `LoaderOrdinals`, the `build`, `scan` and `fired` facts; `estimated=`, `InFlight::builds_only` | `optimizer`, `optimizer::log` | 6, 12 | 7, 13, 14, 15, 16 |
| `StatisticsCatalog`, sidecar format 3, the composite list, the footer range reader and cache | `stats`, `testdata/stats/`, `planner` | 8 | 6, 9–17; `stats.py` |
| `Estimator` (the estimate, C_out, the per-statistic lookup, the ask recorder), `stats::Samples` and `PlanStatistics`' samples; the conf weight and overlays for measured builds, added by 16 | `optimizer` (types), `optimizer::estimate`, `stats` | 9 | 11–16 |
| the wiring module, `unwire`, `wired_join_as`, `mirrored` | `plan::wiring` | 10, 11, 12 | 11–16 |
| cluster, edge and tree types; a cluster's `hash_read_above`, asked sets and chosen tree | `optimizer/mod.rs` | 11, 12 | 12–16 |
| the finder, rule R and its step 3, the cluster text | `optimizer::cluster` | 11, 12 | 12–16 |
| the DPhyp call, orientation, disassembly, the guard, the carried ordinals | `optimizer::order` | 12 | 13–16 |
| `peacockdb_dphyp::solve` | `peacockdb-dphyp` (unchanged) | — | 12, `peacockdb-core`; the prototype |
| several-plan sections, plan ordinal, `plans=[…]` | `test_support/golden_text.rs`, `record.rs`, `corpus_benchmark.rs` | 14 | 16, 21 |
| `Session` outside `test_support`, `plan_and_run`, `OptimizedRun`, the variant table | `optimizer`, `main.rs` | 15 | 16, 17, 21 |
| `SURFACE` rows for the CLI flags | `test_source_formatting/visibility.rs` | 15 | — |

## 13. Tickets

| ticket | at the end |
|---|---|
| #20 join enumeration | closed by `order-on`; not a logical rule (section 3.1) |
| #16 runtime filters | closed by `filters-on`; a join-to-scan special case by decision: its tee is the diamond #101 needs, and nothing here builds it |
| #19 cardinality estimates | narrowed: the estimator exists; the memory model's use of it is its own later work |
| #73 umbrella | narrowed to the rest |
| #301 pandas widths | closed by `port-close` (the reference in engine widths; the queries named for a second look listed in it) |
| #306 order of tied rows | closed by `opt-identity`: the positional comparators compare tied rows as a multiset |
| #294, #295, #297, #304, #321 | open; the engine's estimator starts with them as the prototype left them |
| #300, #291, #140, #141, #146, #147, #148, #101, #298, #299, #75 | untouched |
| #322 sort below a join; #323 missing NULL count | new in `port-specs`, closed by `df-guards` (guarded, as #80) |

## 14. Calls made here

1. Filters in flight on both plans; lost builds run first, prune at plan time, paid twice, with no
   kept state.
2. Planning may execute part of a query, only through `plan_and_run`; plan goldens never do.
3. The sidecar in `testdata/stats/` for the corpus and beside the data in production.
4. Composite keys from a list given to `analyze`, which inserts the sets asked.
5. The flat-column fingerprint.
6. sf1 plans read exact counts, with one HyperLogLog pass; sf40 plans read HyperLogLog counts.
7. The optimizer's goldens are new files; written goldens never move.
8. Time is judged once, at the end, as planning plus execution, against three arms; sf1 bytes and
   sf40 orders before.
9. A query over the bar in time alone blocks the end default for its rule's switch until a
   plan-time condition cures it.
10. Off until proven in the opt cells; the end default is the project owner's.
11. Replan stays conditional, inside this chain.
12. On data with no composite list, rule R's loss (9–14 % of the saving, priced) is accepted;
    `analyze` recovers it by counting the sets asked.
13. The reference is the prototype's, per stage, in engine widths; pbench is held to bytes and
    answers only.
14. q20 may be cured by a condition under which its order still fires; until then its cluster keeps
    the written order.
15. Tasks merge one by one as each is done.
16. Specs come in two batches: those that need no figure of the reference now, the rest from
    the figures of `prototype-stages` and `prototype-probe`.
17. The reference is made by three tasks, widths, stages and lost builds first, so that the specs
    of filters and order wait only on the second. Each runs on the CPU; the host is its run's.
