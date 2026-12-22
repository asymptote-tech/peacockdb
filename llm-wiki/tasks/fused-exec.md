# An executor that runs the fused plans on real data

Kind: production

## Why

[`fused-plan.md`](fused-plan.md) defines the terms that this spec uses: **fused batch**, **scan**,
**pass**, **chunk**, **held rows**, **mask filter**, **loaded bytes**, **peak**, **processing** and
**separate runs**. The **fused-plan script** is `scripts/fused_plan/`. It writes one plan per
benchmark to `llm-wiki/artifacts/fused-plan/`: TPC-H and TPC-DS at sf40, ClickBench at sf10. It
computes sizes from the separate runs that the H100 recorded. It runs no query.

This task writes an **executor**. It runs each plan on the data of its scale factor, on a CPU, with
polars. It gives two results.

- Each query gets its answer through the passes, the mask filters and the held rows of the plan.
  The executor compares each answer with DuckDB's. This shows that each plan computes each query's
  answer.
- The executor counts the rows and bytes that each node gives. They are compared with the H100's
  recordings. When they agree, a later task can use the executor to measure sizes at sf200 and
  sf1000, where no recording exists.

## The inputs

- The plans: `llm-wiki/artifacts/fused-plan/{tpch,tpcds,clickbench}.txt`. The executor reads them
  with `parse` of `scripts/fused_plan/text.py`. It does not plan again.
- The **recorded trees**: the trees of the separate runs, as `scripts/fused_plan/trees.py` reads
  them from `<ds>.sf<N>/tp1_single.benchmark.txt`. The tree of ClickBench's q24 comes from
  `tp4_sized`, and its four lanes count as one. A plan line names a node by its pre-order number in
  its recorded tree.
- The data: `tpch.sf40`, `tpcds.sf40` and `clickbench.sf10`, from `scripts/env/fetch-datasets.sh
  --data-dir testdata`. A run starts after `fetch-datasets.sh --verify`. Row group N of a scan is
  the N-th row group of `testdata/<ds>/<table>.parquet`. The lanes and batches of
  `partition_groups` do not matter.
- DuckDB's answers: `testdata/goldens/{tpch.sf40,tpcds.sf40,clickbench.sf10}/duckdb-result.txt`.
  They have every query of the three plans. Six of them are fingerprints, because the answer is
  large: tpch q11, q16 and q20, tpcds q34, q64 and q71.

### Schemas

A recorded tree has no schema. The executor needs a type for each column of each node. The
sources, in this order:

1. The sf1 plan of the same mode, `testdata/goldens/<ds>.sf1/tp1-single.plans.txt`, or
   `tp4-sized.plans.txt` for q24. A tree **matches** when it has the same nodes in pre-order with
   the same fields, other than `schema`, `partition_groups`, `lanes` and `batches`. Then its schema
   is copied node by node. This holds for the 22 TPC-H queries, 65 of the 79 TPC-DS queries and the
   34 ClickBench queries.
2. The engine's planner run today at sf40 over the same data, where its tree matches.
3. Otherwise, the executor derives the types by DataFusion's rules. At most 14 TPC-DS queries need
   this: q18, q30, q31, q32, q33, q56, q60, q61, q71, q81, q83, q85, q91 and q92.

A decimal keeps its precision and scale. A decimal that becomes a float renders other digits, and
fails an exact or a fingerprint check.

## The executor

The executor reads the engine's text with `scripts/exec_model/plans/`: `engine_plan.py` for the
node fields, `engine_expr.py` and `engine_ir.py` for the expressions. Before that, it removes the
measurement lines of a recorded tree and skips the sections with no `device_us=`, as `trees.py`
does. It does not use the pandas operators of `exec_model`. It has its own polars operators, and
uses the eager API, so that each node is one step and its rows can be counted.

### Following the plan

The executor follows the passes in order, and the lines of each pass in order. The header of each
plan file defines its line kinds. The rules for the executor:

- **Chunks.** The executor computes the chunk bounds with `scripts/fused_plan/passes.py` and the
  same widths. Each pass must have the `chunks=` of its line. A chunk is read with pyarrow's
  `read_row_groups`, with only the row groups and the columns of its `read` lines.
- **Scans.** A scan gets the rows of a chunk only from the row groups of its own
  `partition_groups`. Its rows pass the nodes under its line, up to the node `to=`. That node
  keeps them as a build side, an aggregate state, a finish or the answer (`as=`).
- **Held rows.** A `held` scan keeps the rows that reach the join `stops=`. With `stops=columns`,
  it keeps its own columns, in the one shared `copy` of the pass. A `replay` sends them on from
  that point.
- **After a pass.** A `drain` sends a stored result up the tree. A `finish` makes a LeftSemi,
  LeftAnti or LeftMark join give its build rows after its last probe row.
- **Shares.** A `share=` is the part of a union's rows that one stream brings. The executor checks
  that the parts add up to the union's rows.
- **Drops.** The plans have only `drop applied=no`, which changes nothing. The executor refuses a
  plan with `drop applied=yes`.

### Masks

A mask filter keeps a boolean column and copies no row. Its reader drops the rows that it hides.
The readers in the plans are hash joins (Inner, Left, LeftSemi) and partial aggregates. A
projection between the filter and its reader computes every row. The executor counts the rows
that the mask passes, and the rows that it hides.

### Nodes and joins

[`architecture.md`](../architecture.md), "The node set" and "Joins", gives each node's meaning. The
recorded trees have 16 node kinds: `GpuLoadParquet`, `GpuFilter`, `GpuProject`, `GpuHashJoin`,
`GpuNestedLoopJoin`, `GpuCrossJoin`, `GpuAggregate`, `GpuAggregateBatches`, `GpuSort`,
`GpuAccumulateBatchesAndSort`, `GpuLimit`, `GpuUnion`, `GpuMergePartitions`,
`GpuMergeSortedPartitions`, `GpuCoalesceAllBatches` and `GpuUnload`.

The first child of a join is its build side, and DataFusion calls it left. So a `Left` join keeps
the unmatched build rows. A Left or Full join gives them after its last probe row, also when the
plan has no `finish` line for it. A join with `null_equals_null=true` matches a null key to a null
key, and other joins do not.

These parts have no direct polars form, and need code of their own:

- semi, anti and left joins with a residual `filter=`, and the `mark` column of LeftMark;
- `grouping_sets=` with `__grouping_id` (tpcds q5, q14, q18, q22, q77, q80);
- the partial states of `stddev` (`mean`, `m2`, `merge_m2`, tpcds q39);
- decimal arithmetic and casts, under DataFusion's rules for precision and scale;
- integer `/`, which truncates toward zero;
- `round`, which rounds half away from zero;
- `LIKE` with several `%`, and `substr`, which counts from 1.

### Nodes that depend on the batches

A **per-batch node** gives rows that depend on how its input is split. These are a `GpuAggregate`
with no `final=` (a **partial aggregate**), a `GpuSort` with `fetch=`, and the one-batch case of
`GpuAccumulateBatchesAndSort` and `GpuMergeSortedPartitions` (#204). In `tp1_single`, each recorded
scan gave one batch. So each per-batch node saw its whole input.

The executor runs a per-batch node on each chunk, and merges the results of all chunks. It records
for the node the rows that one batch of the whole input gives. These rows are compared with the
recording. All other nodes give the same rows for any split.

## What it measures

For each node of each recorded tree, the executor counts its output rows. For a mask filter, the
rows that it passes are compared with the tree, and the passed and hidden rows with the plan line.

The bytes of a node are those of its output in cuDF's layout. A value takes the width of its type.
A string takes its bytes and an offset of 4 bytes. A column that can be null takes one more bit per
row. `scripts/fused_plan/measure_sizes.py` uses the same rule for hits.

The executor also measures its peak memory in each pass, and the time of each run. These figures
are for choosing a host at a larger scale factor. They are not compared with the device.

The executor writes its sizes to `<ds>.sizes.txt`, in the form of a recorded tree, with no times.
`trees.py` gets an argument for the path of such a file. `memory.py` then computes the peak of the
same plan from the measured sizes.

## The answer check

The executor renders each answer with `testdata/duckdb_result.py`, as DuckDB's answers are
rendered. An answer over the size limit becomes a fingerprint. The answers of a benchmark go to
`testdata/goldens/<ds>.sf<N>/fused-exec-result.txt`.

A Rust test holds each of these answers to DuckDB's, as for Sirius's answers. It uses
`bench_verdict` and the query's `duckdb_oracle` in the sf1 registry. One rule thus judges the
device, Sirius and the executor.

## The outputs

- `testdata/goldens/<ds>.sf<N>/fused-exec-result.txt`, one per benchmark.
- `llm-wiki/artifacts/fused-exec/<ds>.txt`, one per benchmark: per query, the result of the answer
  check, then per node the measured rows and bytes beside the recorded ones.
- `llm-wiki/artifacts/fused-exec/<ds>.sizes.txt`, one per benchmark.
- A report, at most two pages, `llm-wiki/reports/fused-exec.md`, under
  ["Writing reports"](../coding-style.md#writing-reports). It gives, per benchmark:
  - the queries whose answers meet DuckDB's, and each one that does not, with its cause;
  - the nodes whose rows or bytes differ from the recording, and why;
  - the loaded bytes, the processing and the peak of the plan, from the recorded sizes and from the
    measured sizes;
  - the executor's peak memory per pass, and its run time.

## Scope

- New: `scripts/fused_exec/` with its `tests/`, and a step in `.github/workflows/pipeline.yml` that
  runs the tests.
- New: the outputs above.
- `docker/venv.lock`, `docker/pins.env` and their tests: polars and every package that it needs,
  with hashes. CI then needs build images with these inputs, for both cuDF versions.
- `scripts/fused_plan/`: the path argument of `trees.py`, and what `memory.py` needs to take
  measured sizes.
- `peacockdb-core/src/test_support/` and `peacockdb-core/tests/`: the answer check of the executor.
  No other file under `peacockdb-core/` changes.
- `llm-wiki/build-test.md`: the rows and the counts of the new tests.
- `llm-wiki/tasks/`: this spec, its `-impl` and `-detail` files, and chain R in `tasks.md`.
- Code: no file under `peacockdb-ffi/`, `cpp/` or `scripts/exec_model/` changes.
- Component-level API: none.

## Constraints

- CPU only. The modelled device peak of the TPC-H plan is 37.0 GiB, and the CPU needs more. A paid
  host starts only with the human's word, and stops after the run.
- The executor reads only the row groups and the columns that the plan gives.
- The tests in CI use small tables that the tests write, and need no dataset. They cover each node
  kind, each join type and both null rules of a join. They also cover a residual filter, a mask,
  held rows, a per-batch node and a pass of several chunks.
- A test checks the committed outputs against the plans. Each query of each plan has an answer, and
  each node has its rows.

## Done when

- The outputs and the report for the three benchmarks are on `ENS-fused-exec`, and CI is green.
- Every query of the three plans meets DuckDB's answer. A defect of the executor or of the
  fused-plan script is fixed in this task. A query whose recorded tree itself gives a wrong answer
  has a ticket, and the report names it.
- Every node gives the recorded rows. A difference has its cause in the report.
- The report passes the checks of "Writing reports".

## Later tasks

- The executor measures sizes at sf200 and sf1000. That needs the data and the trees of those
  scale factors.
- A query or a cluster that does not fit the device at sf1000 runs on the CPU.
- Common subplans of one query and of several queries are computed once.

## Glossary

- **chunk**, **fused batch**, **held rows**, **loaded bytes**, **mask filter**, **pass**, **peak**,
  **processing**, **scan**, **separate runs**: see [`fused-plan.md`](fused-plan.md).
- **executor**, **fused-plan script**: see [Why](#why).
- **recorded trees**: see [The inputs](#the-inputs).
- **matches**: see [Schemas](#schemas).
- **partial aggregate**, **per-batch node**: see
  [Nodes that depend on the batches](#nodes-that-depend-on-the-batches).
