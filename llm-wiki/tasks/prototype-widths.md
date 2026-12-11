# The prototype prices the written plan as the engine does

Kind: production

Chain Q holds each enabling task to the prototype's ratio of optimized to written plan
(`optimizer-port-design.md`, section 5.3). The prototype prices in pandas bytes (#301), places rows
in lanes by a stand-in hash, and numbers relations in its own order. This task makes the prototype's
run of the written plan priced, laned, rounded and numbered as the engine's, behind one switch, and
commits that run as the written stage of the reference: the denominator of every later stage and
the base `prototype-stages` and `prototype-probe` build on.

## Engine widths

Behind the switch, `_render_node` (`plans/engine_run.py:74-86`) recomputes `output_bytes` and
`batch_bytes` per batch from the node's plan schema (`EngineNode.schema`), the batch's rows and the
content bytes of each string column, by `type_structural_size` (`common.rs:41-70`) for every type it
names: `(rows+7)/8` of bitmap per column, Boolean bit-packed as `(rows+7)/8`, Int8 and UInt8 1 per
row, Int16 and UInt16 2, Int32, UInt32, Float32 and Date32 4, Int64, UInt64, Float64, Date64 and
Timestamp 8, Decimal128 16, Utf8 `(rows+1)·4` of offsets plus content, LargeUtf8 `(rows+1)·8`. The
driver records each string column's content bytes per emitted batch beside `(rows, byte_size)`
(`engine/partitioned_driver.py:449`). Only what is priced changes: the budget accountant,
`BuildDone.size`, the replan trigger and the report's sizes stay in pandas bytes. `GpuMemorySource`
is never priced, as today.

## Lanes as the engine places them

The prototype's scatter hashes by crc32 (`operators/partition_ops.py:3-6`, `:61-67`), a stand-in
for the engine's hash, so at four lanes the two place rows apart: tpch q1 at `tp4-sized` emits
`[[3],[2],[],[5]]` from the engine's `GpuEmitPartitions` and `[[],[],[7],[3]]` from the
prototype's. Empty lanes, per-lane NDV and the tp4 figures of every later stage hang on it. Behind
the switch the prototype hashes as the engine does: comet's murmur3 at seed 42 with
`architecture.md`'s three departures ("The rule is comet's with three departures"), vectorised. Each
key is encoded by its declared type from the plan schema, since the frames have lost it (an
integer column with NULLs is float64, a date datetime64, a decimal float64 whose unscaled value is
rebuilt at the declared scale, `plans/tables.py:63-67`).

At the empty case the prototype does as the engine does (`architecture.md`, "The scheduling
rule"): a scatter emits no batch of 0 rows; an accumulator over no arrival emits nothing but a
keyless init's identity row; and where the sink received nothing, the driver answers one batch of
0 rows under its input columns, recorded as no node's emission, so an empty answer keeps its
columns (tpcds q17) and its root prints no batch.

## Rounding and identity

- **Rounding,** behind the switch, as design section 3.4: rows to whole rows, then a cost to whole
  bytes as `round(round(rows) × width)`, half away from zero, as `plans/cost_model.py:44-48` and
  Rust's `f64::round` round. In `SetEstimates.cost` (`join_order.py:49-59`) and in orientation's
  comparison (`:204`). `math.inf` passes unrounded: `round(math.inf)` raises, and the DPhyp
  callback (`dphyp.py:47-57`) would answer 0.0 after it. The engine's `estimator` rounds the same
  way.
- **Scan identity.** A loader's ordinal is its position among the loaders of the seed tree in the
  order `<mode>.plans.txt` prints them; a relation of several loaders takes the lowest. Behind the
  switch the survivors, the lost test and the reference's texts name scans by it, and DPhyp
  receives a cluster's relations numbered in ascending ordinal with its edges sorted by their
  relations' ordinals, as design section 3.1 gives the engine; today `multijoin` numbers them build
  first, in discovery order (`multijoin.py:316-322`, `:357`). DPhyp's tie rule reads the numbering.

## The cost test

Both sides write `batch_rows` per node: the engine's `testdata/goldens/<ds>.sf1/<mode>-mini.cpu.txt`
and the written stage's `.cpu.txt`. So each side's per-batch overhead (bitmap rounding, the `+1`
offset, Boolean's packing) is computed from its own batches, and the written plan's cost less that
overhead is equal on both sides, per node, query and mode. A test in the cost-report tier, which has
both files and needs no dataset, holds it, and checks the lanes the same way: the rows per lane of
every `GpuEmitPartitions` whose input node is equal and not listed are equal at `tp4-single`,
`tp4-rowgroup` and `tp4-sized`, with no exception. A node that differs is fixed or listed in
`written/differences.txt` (query, mode, node, cause), such as partial aggregates that emit per
batch at the row-group and sized modes; a scatter over a listed node is covered by it.

The test is red when either side moves. A change that moves an engine `-mini.cpu.txt` makes the
written stage's moved queries again with `run.py --reference --stage written --query`, as a change
to `cost_model.conf`'s categories makes the prototype's goldens again.

x is the largest relative gap of the raw totals, `|prototype − engine| / engine`, over the written
plans outside the named differences, overhead included. "At the most" compares two ratios, each of
two totals within x, so its tolerance is 2x. Only the written stage writes `batch_rows`; the
overhead-corrected difference is its own, and every later stage's comparison takes 2x.

## Answers

Every stage's answer is held to DuckDB's committed one,
`testdata/goldens/<ds>.sf1/duckdb-result.txt`, which nothing in the prototype reads today:
- **A section of rows** is parsed column by column at the plan schema's declared type and compared
  by `matches_oracle` (`plans/answers.py`); an unordered `LIMIT` by its count.
- **A fingerprint section** (an answer over 256 KiB) is compared as the engine compares it
  (`test_support/fingerprint.rs`, `compare_over_cap`, at `DUCKDB_FLOAT_TOLERANCE`), with each
  column's class read off the section, a column with `sum`, `min` and `max` being approximate:
  the two sides' types differ (DuckDB's `avg` is DOUBLE, the plan's `Decimal128(19,6)`), and
  `testdata/duckdb_result.py`'s `is_approximate` raises on an Arrow name. Each exact cell is
  written as `fingerprint.rs` writes it from the declared type, a decimal rebuilt at its scale.

The written stage proves the comparison first: a section it cannot match is listed in
`written/differences.txt` with its cause, and for that query a stage also runs the written plan and
compares with it, as `run.py` does today.

## The reference's mechanics

- `run.py --reference --stage <stage>` writes
  `scripts/exec_model/testdata/reference/<bench>/<stage>/` and nothing else: it routes around
  `goldens/<bench>/`, `LAYOUTS` and `cost_report.html`. A default run writes exactly what it writes
  today, and the switch is on only under `--reference`.
- This task's stage is `written`: per mode, `.cpu.txt` (the run in the engine's format and widths)
  and `.costs.txt`. Every stage's `.costs.txt` has the four lines the prototype's goldens write:
  `planned` the written plan's; `optimized` everything the stage ran, its final run with its
  pre-runs and stopped runs, which `probes` and `stopped` also give apart, zero where it has none.
  The stage's ratio is `optimized` over `planned`, as `cost_report.py` reads it. A second
  `pandas` line prices the same runs in pandas bytes, from the sizes the driver keeps.
- **Inputs.** `<stage>/inputs.txt` records per section the digests of its inputs: the plan golden's
  section, the statistics' content (the counts, and `prototype-stages`' samples once they exist, not
  the files' bytes, so a format change moves nothing), `cost_model.conf`, and the stage sections it
  is made over (written for F, O and OF; OF for OPF; OPF for stop). `--reference` resumes: a section
  whose recorded inputs equal the present ones is kept; `--query` makes its sections again
  whatever they record. A test in the cost-report tier recomputes them and is red on a stale
  section.
- **Code** is recorded beside them as the digest of the `*.py` files under `scripts/exec_model/`
  outside `tests/` and `testdata/`, and is not an input: resume and the stale test do not read it,
  and a byte-for-byte test makes its sample into an empty directory and compares every file but
  `inputs.txt` with the committed one. A code change does not oblige the stages; the sample tests
  and O's and OF's drift test (`prototype-stages`) show where it moves them, and that change
  makes the moved sections again with `--query`.
- **A moved input.** A change that moves an input (a plan golden, the statistics, the conf, an
  upstream stage) makes the moved sections of every stage again in the same commit, with
  `run.py --reference`, which resumes over the rest: a run of the moved queries at each stage's
  modes. `build-test.md` states the rule beside the `cost_model.conf` one.
- `differences.txt` per stage is kept by hand beside its files.

## Scope

- `scripts/exec_model/run.py` (`--reference`, `--stage`, resume, inputs); `plans/engine_run.py`,
  `plans/answers.py`, `engine/partitioned_driver.py`, `operators/partition_ops.py`,
  `operators/accumulators.py`, `optimizer/join_order.py`, `optimizer/multijoin.py`, all behind the
  switch.
- Tests in `scripts/exec_model/tests/`: the cost and lanes test; the hash against the engine's
  bits for every key type, NULLs and decimals of each scale; rounding at a half and with
  `math.inf`; relation numbering over the corpus's clusters; the inputs test; a default run's files
  unchanged; `--reference` byte-identical on a re-run of one query per bench and mode, and resumed
  after a stop.
- CI: a new test that needs a dataset joins the dataset-matrix list (`pipeline.yml:207-210`) and
  the cost-report job's `elsewhere` (`:630-639`, and the count in its comment).
- `llm-wiki/build-test.md`: the prototype's tier rows and counts; the goldens table and the
  dependency tree gain the reference; the `cost_model.conf` rule and the regeneration recipe (line
  1604) gain `--reference`, with the moved-input rule; the sentence on where the prototype's
  goldens live.
- `llm-wiki/architecture.md`, "The scheduling rule": both halves of the empty case, under the
  switch.
- `scripts/exec_model/README.md`, `scripts/exec_model/optimizer.md`, `scripts/exec_model/design.md`
  (the hash) and `partition_ops.py`'s docstring. #301 in `llm-wiki/tickets/optimizer.md` gains the
  engine-width pricing and stays open.

## Constraints

- FULL, its goldens and `cost_report.html`, and every generated file outside
  `scripts/exec_model/testdata/reference/`, stay byte for byte.
- The run is the written plan at five modes for tpch and tpcds, about one of today's whole runs
  and the hash's cost on top; a worker takes up to 8 GB. CPU only.

## Verification bar

- The written stage committed for tpch and tpcds at five modes, and byte for byte on the sample.
- The cost and lanes test green: every node equal less its overhead or named, every lane equal.
- Every written answer equal to `duckdb-result.txt`, or named.
- The prototype's tests and the pipeline's dataset-matrix and cost-report jobs green.
- `llm-wiki/artifacts/prototype-widths/`: x, the named differences and their causes.

## Signoff

Solved under its constraints: x = 0 over 650 sections, every answer equal, FULL byte for byte.
Departures, none of them a shortcut or bandaid:
- A decimal key hashes as the shortest decimal within 1e-12 of its float, in 128 bits; a key of 13
  or more significant digits would be told from noise wrongly, and no corpus key has one.
- `.costs.txt` sections hold five lines, `fired` included, as `cost_report` reads them.
- Partial aggregates equal the engine's at every mode already; rounding and numbering sit behind
  the switch with their tests, unreached until a stage reorders.
- 17 tpcds queries the planner refuses are absent on both sides; the sections carry code digest
  `bf8cabee1ed1c09c`, the code since differing only in the writer.
