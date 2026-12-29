# fused-exec: choices the spec leaves open

The terms are those of the spec, [`fused-exec.md`](fused-exec.md). Each entry gives the choice, then
the reason. The code is in `scripts/fused_exec/`.

## Types

- **A frame holds a decimal as its unscaled integer, in an Int128 column.** The type of the node
  gives the scale. Polars rounds the product of two decimals to the larger scale, and DataFusion
  keeps every digit.
- **A decimal follows arrow's kernels, as DataFusion runs them.** `+` and `-` take the larger scale.
  `*` adds the scales. `/` gives the scale of the dividend plus 4, and truncates. A cast to a smaller
  scale rounds half away from zero. An integer literal beside a decimal is an Int64.
- **The engine planner at sf40 gives no schema here.** The derived types equal the printed sf1
  schema on every node of every sf1 plan of a planned query (`tests/test_schemas.py`). So a tree
  takes its sf1 copy where it matches, checked against the derived types, and its derived types
  elsewhere.
- **A `Timestamp(Second)` is held in milliseconds.** Polars has no second unit, and no planned
  query reaches that type.
- **A float quotient is rounded once, as arrow divides.** Polars 2.2.0 divides a column by a
  scalar through the scalar's reciprocal. Of 100000 random integers divided by 100, 13561 were
  one ulp off (measured). `quotient` in `exprs.py` divides two columns of one length, element by
  element. It serves `/` of floats, the cast of a decimal to a float, and the `mean` and `m2`
  states of a decimal.
- **The executor refuses a `%` of floats.** Arrow gives NaN for a zero divisor, and a polars cast
  of the quotient to an integer raises there. No recorded tree has a `%`.

## Following the plan

- **A line's node lines must be the nodes of its stream**, from `flow.py` over the recorded tree.
  A plan and a tree that disagree are refused.
- **A Left or Full join gives its unmatched build rows when the last stream that probes it ends.**
  They pass the rest of that stream's nodes, before its sink is complete.
- **A held scan with `stops=columns` keeps its scan's own frame.** Polars shares the buffers of
  the columns that several scans select, so the shared `copy` takes no second copy.
- **A scan of a part of the chunk's row groups selects its columns first, then its rows.** A filter
  of the whole chunk would copy every column of it.
- **The shares of a node add up to 1 in the plan**, within the rounding of 4 digits per line. A node
  whose tree records no row has shares of 0.
- **`--only` runs the lines of some queries with the chunks of the whole plan.** Its outputs go to
  `--out`. With `--merge`, their sections replace those of the committed files. The passes and
  the `run` line of the whole run stay, and the merged queries are `unverified` again.
- **Every check that needs no rows runs before the first read.** These are the lines against the
  streams, the masks, the reads and chunk counts, and the types of every query. The row groups of
  each file are checked against the widths from the metadata.
- **Each query's answer and sizes, and each pass's line, are files in `<ds>.partial/` once done.**
  A file is written to a temporary name and renamed, and a query's answer comes last. So a stop in
  a write leaves that query undone. `--resume` runs the queries that are not there.
- **`run.txt` in that folder has the sha256 of the plan text and of the executor's code.** A
  resume with another plan or executor is refused, since its queries would mix two runs.
- **A resumed run keeps the pass lines of the stopped run, and takes the later ones from its own
  run.** A query that ended has no line in a later pass. So a later pass of the resumed run holds
  what it held in the whole run. Its `run` line has `resumed=1`, and its seconds are the sum of
  its passes.
- **Most queries end in the last passes**, so a resume runs most of the work again. It serves a
  stop by the guard or an error. It does not get a run of more than 4 hours past the idle cap.
- **The process is named `fused_exec`**, by `prctl`. A CPU VM's idle watcher counts that name as
  a test.

## Measurement

- **The bytes of a node follow `type_structural_size` in `peacockdb-core/src/common.rs`**, the rule
  of the recorded trees. Each column takes a bitmap of one bit per row, also when it cannot be
  null. A string takes 4 bytes of offset per row and one more, and its text. The layout is that
  of the node's total rows.
- **A mask filter and the projections above it count the rows that the mask passes.** The sizes
  file has these rows, as a separate run records them, and the hidden rows beside them.
- **A partial aggregate and a sort with a fetch count their rows per device batch.** The spec
  takes one batch per node. At sf40, a node above a union gets one batch per branch. A Left or Full
  join gives one more batch, of its unmatched build rows. So a stream of the plan is one batch, a
  drained result is one, and the unmatched rows of a join are one.
- **Within a batch, the executor merges the results of its chunks.** The node's rows are the sum
  over its batches. Each batch then keeps its merged state in place of its parts. Its output to
  the next node is still the merge of all batches.
- **An accumulating sort and a merge of sorted lanes apply their fetch.** No recorded node shows
  the one-batch case of #204: where the input has more rows than the fetch, the tree records the
  fetch.
- **An aggregate keeps the state of each chunk until its drain, and merges them there.** A group
  that repeats between chunks is held once per chunk, as the fused-plan report's bound on repeated
  groups counts it.
- **`state_rows` and `state_bytes` count the states that `keep` holds, in the layout of the node's
  state.** The report sets the bytes above the merged ones beside the fused-plan bound. It takes
  the aggregates that the scans of the pass with the modelled peak feed, as the bound does.
- **The peak of a pass is the highest resident memory of the process**, sampled every 50 ms. It
  holds the pools of pyarrow and polars. `execute.py` sets `MIMALLOC_PURGE_DELAY=0`, so that
  pyarrow's pool gives freed pages back at once.
- **The device prices each of its batches alone, and the executor prices a node's total rows.**
  Each device batch rounds the bitmap of each column up to a whole byte, and a string column has
  one more offset per batch. So a node of several device batches records a few bytes more. At sf40
  this is the only difference of 80 nodes: 2 of TPC-H, 76 of TPC-DS and 2 of ClickBench. The cause
  is `PRICED_PER_BATCH` in `causes.py`. Its check prices the measured rows per recorded batch, and
  must give the recorded bytes.
- **The figures of each pass and of the run are lines before the first section of the sizes
  file.** The report reads them from there. The `run` line has the host's cores and RAM, and the
  polars thread pool. It has the versions of polars and pyarrow, and the resident bytes before the
  first pass.
- **A node of the sizes file has the rows that each line of the plan brings it (`by`).** A sort
  with a fetch and a partial aggregate count each batch by the line that brings it. Another
  keeper gets the line that brings all its rows, and no `by` when several lines bring them.

## The comparison with the plan

- **A node under a mask reads the rows that the plan's line gives, and hides its `hides`.** A
  difference marks the node in `<ds>.txt`, as a difference from the recording does.
- **A union's share from a line must match the plan's share, within its 4 digits.** There the
  share is the rows of the branch over the rows of the union, in the plan as in the run.
- **Above a union, `<ds>.txt` shows the measured share beside the plan's, and marks no
  difference.** The plan carries the branch's share up unchanged (`flow.py`). A join above the
  union can keep another part of each branch's rows.
- **`plan_figures.py` refuses a plan with an applied drop.** Such a drop gives the masks other
  rows (`planner._finished`), and the replay leaves that out.

## The answer check

- **The statuses are in `testdata/goldens/<ds>.sf<N>/fused-exec-status.tsv`**, as Sirius's are in
  `sirius.tsv`. A row has the query, its status and a note. `execute.py` writes a new query's row
  `unverified`, and keeps a known query's row. The Rust check sets the statuses under
  `UPDATE_CANONICAL=1`, and holds them otherwise.
- **An answer's column names are those of the plan's output**, as in the device's answers.
- **A `wrong` answer whose rows only tie in another order has the note `#306`.** tpcds q18 and
  q73 at sf40 have DuckDB's rows, and rows that tie on every sort key in another order. The Rust
  check holds an answer with this note to DuckDB's with the rows of both in any order. A full run
  and the Rust check keep the note. A run with `--merge` sets its queries `unverified` with no note.
- **Each cause of the report holds a check** (`causes.py`). `exec_report.py` stops on a difference
  that its cause does not explain, and on a cause for a node or an answer that meets. `TIES` checks
  the note `#306`, and the Rust check holds the rows, because the oracle's cell rules are in Rust.

## The plan's figures over measured sizes

- **`memory.py` does not change.** `plan_figures.py` runs each pass of the committed plan again
  over the measured trees with `Cluster.run`, as the planner's `_peak_without` does. Over the
  recorded trees it gives the committed loaded bytes and peak.
- **`trees.py` reads a sizes file with `sized_queries(path)`.** A node's sizes line has no time.
- **`Benchmark.of(dataset, sizes_file=path)` plans from a sizes file.** It plans the numbered
  queries, and takes the widths from all sections. The tables measured in their file count only
  at the recorded scale factor. `load_share` is None for trees with no time.
- **`recorded.read_recorded(text, timed=False)` reads a sizes file as trees for the executor.**
  The executor's run of these trees gives the same sizes again (`tests/test_sizes_plan.py`).
- **Sizes at sf200 or sf1000 take four steps.** The engine's planner gives the trees at that scale,
  with no rows. The executor runs each tree alone, one pass per scan, and writes the sizes. The
  fused-plan script plans from these sizes. The executor runs that plan.

## The report

- **`exec_report.py` writes the report from `report.md.in`**, as `scripts/fused_plan/run.py` does.
  It checks each sentence that no number carries. A run with an `unverified` status stops it. So
  does a wrong answer or a differing node with no cause in `CAUSES` or `NODE_CAUSES`.
- **`run_all.py` fails a file by its exit code, by its own count of failed tests, or when it
  prints no count.**
- **The ratio of a pass is its peak less the base, over its modelled peak.** A pass under 1 GiB
  modelled has none: the fixed memory of the process would decide it. The host for a cluster at
  the budget is the largest ratio times the budget, plus the base.
- **The report gives the part of its rows read that each mask filter passes**, from the least to
  the most, and the median. The GPU test of masks needs these parts.

## Drift from the spec

- **The spec says that a column that can be null takes one more bit per row.** The code of the
  recorded trees, `type_structural_size`, gives each column the bit. The executor follows the code.
- **Two rules of the spec fail on the lanes of a union.** First, a `GpuAggregateBatches` with no
  `final=` merges the batches of its lane, so its rows depend on the split. The spec's list of
  per-batch nodes does not have it. Second, the spec sends the merge of all chunks of a per-batch
  node to the next node. On lanes, the device sends the result of each lane up to
  `GpuMergePartitions`, which joins the lanes with no merge.
- **The executor counts a partial aggregate per device batch, and merges all batches at its
  output.** A partial aggregate gives the result of each batch. So it meets the recording, as in
  tpcds q75 node 10. A `GpuAggregateBatches` with no `final=` above it merges the batches of its
  lane, as q75 node 9 records. The executor gives these nodes and `GpuMergePartitions` the merge
  of all lanes, which has the rows of the final aggregate. The cause is `LANES` in `causes.py`.
- **So the measured sizes of these nodes are low against the device's**, by up to the number of
  lanes. At sf40, 20 TPC-DS nodes count fewer rows. The largest gap is tpcds q75 node 60, 555984
  bytes. Sizes at sf200 and sf1000 have the same fault. A model of the lanes in the executor is
  for the human to decide.

## The build image

- **polars 2.2.0 needs `polars-runtime-32` 2.2.0, and that package needs nothing.** The other
  requirements of polars are extras.

## Checks on smaller runs

- **At sf1, the whole trees of TPC-H and TPC-DS meet DuckDB.** TPC-DS q58, q61 and q66 differ in
  the last digit of a decimal quotient. They equal the device's sf1 answers, and the Rust check
  judges them.
- **At sf1, the plans of the fused-plan script at a fortieth of the budget and chunk run to the
  end.** Every node of TPC-H and TPC-DS gives the rows of its sf1 tree. These trees count a
  per-batch node per input frame, one frame per device batch. Partial aggregates of several
  batches are in TPC-DS q2, q5, q14, q75, q77 and q97.
- **On these plans, 59 nodes under a mask and 58 union shares meet the plan.**
- **The largest sf1 pass holds about 1.2 to 1.3 times its modelled peak**, with 0.3 GiB of base.
  This is lineitem for TPC-H, and store_sales and catalog_sales for TPC-DS.
- **On ClickBench sf10, 30 of the 34 queries ran with `--only` under a 10 GiB limit.** Each meets
  DuckDB under the Rust check, and each node gives its recorded rows and bytes.
- **One ClickBench chunk holds about 7.8 GiB resident**, against 4 GiB modelled. q24, q33, q34 and
  q35 each pass 10 GiB alone, in the first chunks.
- **With 6 threads, the sf1 plans of TPC-H and TPC-DS run in 6 s and 21 s.** At 40 times the
  rows, that gives about 4 and 14 minutes.
- **Each committed plan meets every check that needs no rows**, with the types of the sf1 scans
  (`tests/test_committed_plans.py`). This covers the 14 TPC-DS trees that match no sf1 tree, and
  ClickBench q24, q33, q34 and q35.

## The host for the full runs

- **A CPU host of 128 GiB, 16 or more cores and 150 GB of free disk.** For TPC-H and TPC-DS, the
  ratio measured at sf1, 1.3 times the modelled peak, plus 4 GiB for the chunk, gives 52 and 67
  GiB. ClickBench takes its own basis: a chunk of 7.8 GiB at sf10 (measured), and at most 23.2
  GiB of repeated groups (modelled).
- **The data take about 45 GB**: TPC-H and TPC-DS at sf40, and hits at sf10. The build image and
  the Rust check take the rest of the disk.
- **The steps are in `build-test.md`, "Fused-plan executor runs".** The answer check and the report
  run on the dev host, which has the sf1 sets.

## Departures from the scope

The spec's scope leaves out these files. A run on a paid host needs each.

- **`scripts/nebius/idle_watch.py` and its test** count the process `fused_exec` as a test on a CPU
  VM. Without it, the watcher stops the VM two hours after the fetch.
- **`.gitignore` and `testdata/.gitignore`** leave out `<ds>.partial/` and the locks that
  `fetch-datasets.sh --verify` takes in `testdata/`.
- **`scripts/fused_plan/figures.py` and `report.py`** plan from a sizes file, and refuse the
  fused-plan report for such a plan. A plan at sf200 or sf1000 starts there.
- **`llm-wiki/build-test.md`, "Fused-plan executor runs"**, has the steps of a run, and the idle
  guards name the executor. These facts stay when the task's files go.
- **The shellcheck line of `pipeline.yml`** lints `scripts/fused_exec/run.sh`.

## Risks at larger scales

- **`polars-runtime-32` holds at most 2^32 rows in a frame.** At sf1000, `lineitem` has about 6.0
  billion rows. A chunked pass stays far below the limit. A frame of a whole table, or a large join
  output, can pass it. The 64-bit runtime, `polars[rt64]`, has no such limit.

## The pipeline

Run 52368610224 on `7791062e` is green with `gpu-tests`. On the L40S, `gpu_tests::` passes 748 in
16 s and `test_gpu_corpus` passes 1178 in 1095 s. The `gpu-tests` job takes 30 minutes.
