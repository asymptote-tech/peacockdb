# A script that plans one fused batch for a whole benchmark

Kind: production

## Why

A **fused batch** is a list of queries that run as one plan
([`query-fuser.md`](../designs/query-fuser.md)). A **scan** is one `GpuLoadParquet` node of one
query. A **pass** is one read of a table from its first row to its last. Every scan that a pass
feeds gets the same rows. A pass reads the table in **chunks**, one read call each.

On the H100 at sf40, loads take most of the time of the separate runs: 76 % on TPC-H and 62 % on
TPC-DS (measured). TPC-H scans lineitem 22 times. The fused run of all 22 queries still makes 8
passes over it. One pass is shared. Seven scans wait for a build side, and their rows do not fit in
memory beside the rest. So the fuser reads the table again for each of them.

The ideal is one pass per table. This task writes a script that plans a whole benchmark towards
that ideal. The script runs on a CPU, counts bytes, and measures no time. The plan that it finds
is the target for the exec model's prototype, and then for the engine.

## The inputs

The script is a calculator over committed files in `testdata/benchmark-results/h100-80gb-hbm3/`:

- The trees of the separate runs at sf40, `<ds>.sf40/tp1_single.benchmark.txt`. Each node gives its
  measured output rows and bytes. Each scan also gives its columns and row groups.
- Today's fused run of all queries, `fused/<ds>.sf40/tp1_single.fused.txt`, section `all`. Its
  `reads=` line gives the passes per table.

The script plans the 22 queries of TPC-H and the 79 TPC-DS queries with a recorded run. The plan of
each query keeps the engine's shape: the same nodes, join order and build sides.

A tree gives bytes per scan and not per column. The script fits a width per column over every
measured section of the file, the extra TPC-H cases included. It prints the largest error of the
fit. Where the scans leave a width open, totals are a range, and the planner uses the low end. A
pass that feeds one scan takes the recorded bytes of that scan.

No input gives the nulls of a column. The script has a list of the columns that the TPC-H and
TPC-DS specifications declare not null.

## The fused plan

A **cluster** is a set of queries that share passes. Two clusters share nothing. The **budget** is
62.1 GiB of device memory, the fuser's own. The plan has these parts.

- **Shared load.** One node per pass. It reads the union of the columns and row groups that its
  scans need. A column of a row group that no scan needs is not read. A chunk never spans row
  groups with different column sets.
- **Mask filter.** A filter that writes one bit per row and copies no row.
  [Masks](#masks) says when it is legal.
- **Held rows.** Some scans cannot finish in a pass, because a build side on their path is not
  complete. The path runs up to the join that needs that build side, and the rows before that join
  stay in memory. Scans with no filter can hold one shared copy of their columns instead. The
  planner takes the smaller total.
- **Builds and states.** A build side or an aggregate state stays in memory from the pass that
  makes it to its last reader. Each is counted on its own, also when two queries build the same
  columns.

A scan is **ready** when the build sides on its path are complete, or when it has none. Otherwise it
is **waiting**. Each pass feeds every ready scan of its table in the cluster, and every waiting scan
whose rows the planner holds. A pass feeds no scan a second time.

### The peak

The **peak** of a cluster is the largest sum of these parts at one time:

- each build: its recorded bytes, plus the engine's `session_bytes` (`src/plan/join.rs`);
- each aggregate state: the recorded output bytes of its `GpuAggregate`;
- the held rows;
- one chunk of the running pass, at most 4 GiB by default;
- the outputs that the chunk makes, for the one query where they are largest. A node's output for
  a chunk is its recorded bytes times the chunk's share of the rows of the scan.

The count leaves out the reader's scratch memory, the fragmentation of the pool, and groups that
repeat between chunks. It is not comparable with the `peak_bytes` of the trees, and the report
says so.

### The planner

The planner minimises the loaded bytes first, then the number of clusters, then the processing.
**Loaded bytes** are the decoded bytes that the passes bring to the device.

1. All queries start in one cluster.
2. The planner searches the orders of the passes of the cluster, and for each waiting scan the
   choice to hold or to read again. It takes the plan with the fewest loaded bytes whose peak is
   within the budget.
3. When no such plan exists, the query whose removal lowers the peak most leaves the cluster. Step
   2 then runs again. On a tie, the query with the higher number leaves.
4. The queries that left start the next cluster at step 1.
5. At the end, each query that left goes back to an earlier cluster if it fits there and the loaded
   bytes fall.

A query that does not fit alone is a cluster that does not run. The plan names it. The report gives
the distance of each plan from the lower bound, in loaded bytes.

## Masks

cuDF skips a row with a null key when nulls compare unequal. A mask can thus go into a join as the
null mask of its key column. A group-by can exclude null keys in the same way, but it then also
loses a true null group. An aggregate without a group key takes the mask on each argument, and
`count(1)` counts the set bits. No device run has tried masks, so the report marks them as a model.

A filter becomes a mask filter when its reader uses the rows within the chunk and drops the rows
that the mask hides:

| reader of the filter | mask |
|---|---|
| probe side of an Inner, LeftSemi, LeftAnti, Left, LeftMark or RightSemi hash join | yes |
| probe side of a Right, RightAnti or Full hash join | no: the join emits the hidden rows |
| either side of a join with `null_equals_null=true` | no |
| aggregate without a group key | yes |
| aggregate with group keys | yes, if every key is a column of the not-null list |
| projection | yes, if its own reader is a yes |
| build side, held rows, or any other reader | no |

A projection over a mask computes every row of the chunk. The planner therefore keeps the form that
costs fewer processed bytes. A mask saves the copy of the rows, but the next join or aggregate then
gets the hidden rows too. `peacockdb_cost` does not show that, so the report gives it beside the
saving.

## What it reports

**Processing** is `peacockdb_cost` without the loads: the sum of each node's output bytes times
its weight in `testdata/cost_model.conf`. Each node counts its recorded bytes once, whatever the
chunk size. **Separate runs** are the same queries with no sharing and no masks. A **large table**
has at least 10 million rows at sf40.

For each benchmark, the script gives these figures beside those of the separate runs:

- M / N per table: M passes of the fused plan for N scans, and the passes of today's fused run.
- Loaded bytes, the lower bound (each needed column of a row group once), and the read calls.
- Processing, and the part of it that masks remove.
- Rows handed to joins and aggregates, hidden rows included, with masks and without.
- The clusters, with the peak of each and the queries that decide it.
- The side on which each scan of a large table arrives: probe, aggregate or build.
- Row groups that no scan needs. Also the tables where every scan has a filter, because only there
  can a chunk hold rows that no query needs.

The outputs are:

- the text plan, one file per benchmark: the passes in order, then the nodes under each with their
  query, rows, bytes and side;
- one HTML page per benchmark, with no outside resource: the clusters, the passes in order, the
  queries that each pass feeds, sizes and sides. It also shows what memory holds between passes;
- the report, at most two pages, under
  ["Writing reports"](../coding-style.md#writing-reports).

## Later tasks

- A polars executor runs the plan on real data. It checks the answers against DuckDB, and its sizes
  against the H100's. Only the source of the sizes changes.
- The plans for sf200 and sf1000 take their sizes from that executor.
- Common subplans of one query and of several queries are computed once.

## Scope

- New: `scripts/fused_plan/` with its `tests/`, and a step in `.github/workflows/pipeline.yml` that
  runs them.
- New: `llm-wiki/artifacts/fused-plan/`, with the text plans and the HTML pages of both benchmarks.
- New: `llm-wiki/reports/fused-plan.md`.
- `llm-wiki/build-test.md`: the row and the counts of the new Python suite.
- `llm-wiki/tasks/`: this spec, its `-impl` and `-detail` files, and chain R in `tasks.md`.
- Code: no file under `peacockdb-core/`, `peacockdb-ffi/`, `cpp/` or `scripts/exec_model/` changes.
  The script imports `load` of `scripts/exec_model/plans/cost_model.py`, for the weights alone.
- Component-level API: none.

## Constraints

- CPU only. No device run and no paid host.
- One command makes the text plans, the pages and every number of the report from committed files.
  It takes less than two minutes. A test fails when a committed output differs from a new one.
- With no sharing, no masks and one query per cluster, the script gives exactly the recorded bytes
  of every query.
- A checker, separate from the planner, reads the plan. Each scan is fed exactly once, each build
  is complete before its probe, and the peak of each cluster is within the budget.
- A mask never stands where the table in [Masks](#masks) says no. A test covers each row.

## Done when

- The plans, the pages and the report for both benchmarks are on `ENS-fused-plan`, and CI is green.
- The report gives M / N for every table. For each table with M above 1, it gives the reason.
- The report passes the checks of "Writing reports".

## Glossary

- **chunk**, **fused batch**, **pass**, **scan**: see [Why](#why).
- **budget**, **cluster**, **held rows**, **mask filter**, **ready**, **shared load**,
  **waiting**: see [The fused plan](#the-fused-plan).
- **peak**: see [The peak](#the-peak).
- **loaded bytes**: see [The planner](#the-planner).
- **large table**, **processing**, **separate runs**: see [What it reports](#what-it-reports).

## Signoff

The task is solved under its constraints. On both benchmarks one cluster has all queries, and each
table is read once. Additions and departures, each in `fused-plan-detail.md`:
- The plan can drop the rows of a chunk that no query needs. The spec asks only for the tables
  where this is possible. At sf40 the plan drops none.
- The report also gives plans with smaller budgets, and the peak of a plan with no held rows.
- The search keeps 24 partial plans, so it proves a plan best only at the lower bound. Both new
  plans are there.
- A query that does not fit alone can fit beside others, and the planner can then leave it out. At
  the budget of 62.1 GiB every query fits.
- The plan also has ClickBench at sf10. Its 34 queries read hits once, in one pass.
