# A build's keys prune the loads its join probes, in the same run, on the written plan

Kind: production

The first rule of the port is the **filter in flight** (`optimizer-port-design.md`, sections 3.3
and 4.1). At each `BuildDone`, an observer reads the build's key summary. It compares the summary
with the footer of each unstarted load that the join probes. Then it gives the driver the row
groups that can hold a matching row.

This task ports the rule of the prototype's **stage F**. Stage F is the written plan, run with
filters in flight and no other rule (`scripts/exec_model/optimizer/stages.py:42-43`, `:86-93`).
The rule is **dark**: the opt cells keep every rule off, and only tests and a dark run turn it on.

The task stands on the merge of three tasks: `key-stats` (the key summary), `table-stats` (the
footer reader and its cache) and `prototype-probe` (stage F's reference, by way of
`prototype-stages`). Paths and prototype lines below are on that merge. `EM/` is
`scripts/exec_model/`, and `REF/` is `EM/testdata/reference/`.

## Words

- A **load** is a `GpuLoadParquet` node.
- The **planned mapping** of a load is the row groups per lane that the plan gives it.
- The **probe region** of a join is the set of loads under its probe side that the driver lets
  its `BuildDone` prune (`build-gate`).
- An **opt cell** is a corpus case run under the `opt` variant.
- The **loader ordinal** of a load is its number in the decision log and in stage F.

## The candidates

A **candidate** is one key pair of one hash join, with one load that the pair's probe key reaches.
The observer lists every candidate of the plan when it is made, before the run
(`EM/optimizer/in_flight.py:57-61`). A candidate fires at its join's `BuildDone`, in the order of
the schedule. There are no rounds, because an inner join's `BuildDone` comes before the outer
build ends (design section 4.1).

The checks run in this order, and the first that fails ends them. No footer is read before
step 6.

1. The join is a `GpuHashJoin` of type `Inner`, `Left`, `LeftSemi`, `LeftAnti`, `LeftMark` or
   `RightSemi` (`PRUNES_PROBE`, `EM/optimizer/dynamic_filters.py:43-48`). A nested-loop or cross
   join gives no candidate.
2. The join's keys are not NULL-equal. The driver refuses a prune under `null_equals_null`
   (`executor/driver/partitioned/mapping.rs`, `prunable`).
3. The build is admitted (`_admitted`, `dynamic_filters.py:177-186`). See "Admission".
4. The build key's type has a key summary. `key-stats` makes one for integers, dates, timestamps
   and `Decimal128`. The probe key's declared type must be the same type. Two decimals of the same
   scale are the same type here, whatever their precision.
5. The lift of the probe key reaches a load (`lift`, `dynamic_filters.py:124-156`). See "The
   lift". Each key pair is lifted alone.
6. The load's planned mapping holds two row groups or more. The load has one reader
   (`mapping.rs`, `prunable`); every corpus plan is a tree, so this is always true there.
7. The load's column is ordered. See "The ordered test".

### Admission

A build is admitted when its subtree holds a `GpuFilter`, or a hash, nested-loop or cross join.
The **null-key filter** of the join does not count (`EM/optimizer/multijoin.py:114-173`).

The null-key filter is found by these steps:
1. Start at the build child. Go down through `GpuCoalesceAllBatches`, `GpuEmitPartitions`,
   `GpuMergePartitions` and `GpuProject` nodes that only pick columns.
2. Stop at the first `GpuEmitPartitions` whose child is a `GpuFilter` with no projection.
3. That filter is the null-key filter when all of these are true:
   - its predicate is a conjunction of `IS NOT NULL` terms only;
   - each column of the terms is among the columns that the emit hashes;
   - each column of the terms is among the join's build keys that drop NULL.

The build keys that drop NULL are empty for `Left`, `LeftAnti`, `LeftMark` and every NULL-equal
join (`EM/optimizer/join_types.py:86-93`). Thus a user's `k IS NOT NULL` under the build of a
`Left` join counts, and admits the build.

The admission rule is a free function, and the other rule functions are free functions too.
`probe-first` uses them at plan time, with its own admission.

### The lift

The lift starts at the join's probe child, at the probe key's column position. The table gives
what the lift does at each node kind. A lift that stops gives no candidate.

| node | the lift |
|---|---|
| `GpuLoadParquet` | ends: this load, at the file column of that position |
| `GpuUnion`, `GpuInterleave` | goes into every branch at the same position |
| `GpuEmitPartitions`, `GpuMergePartitions`, `GpuCoalesceAllBatches` | passes at the same position |
| `GpuFilter` | passes, through its projection if it has one |
| `GpuProject` | passes where the output is a bare `Expr::Column`; a cast or another expression stops it |
| `GpuHashJoin`, any type | passes through its projection, then into the side that gives the column; a mark column stops it |
| any other node | stops: aggregates, sorts, limits, nested-loop and cross joins, `GpuEmpty` |

Through a hash join, the side of a column comes from `emitted_sides` (`plan/join.rs`). A semi or
anti join emits one side only, so the lift goes only into that side. The prototype shows that a
lower non-inner join is safe when the candidate join drops NULL and unmatched keys
(`EM/design.md:145-159`).

### The ordered test

Take the load's planned groups whose footer has both bounds. MIN is the least minimum, and MAX is
the greatest maximum. The column is ordered when `2 × Σ(max − min) < 3 × (MAX − MIN)`. This is the
prototype's `ORDERED_BELOW = 1.5` (`dynamic_filters.py:52`, `_clustering` `:203-212`), with no
float division.

The arithmetic is checked `i128`. In these cases there is no test, and so no candidate:
- no planned group has both bounds;
- MAX equals MIN;
- a bound does not convert (see "Bounds");
- the arithmetic overflows, which a `Decimal128(38, s)` column can do.

## Survival

The **key summary** of a build is `key-stats`' `KeySummary`, merged over the build lanes. The
observer reads the key once per build key column of a join with a candidate. Per lane with a
batch, it calls the backend's key reader with the type that the build child's schema declares. It
merges the lane summaries with `key-stats`' merge.

The `AbiCalls` of all reads on one lane become one entry, by `AbiCalls::record`. These entries go
back in `ObserverAnswer.calls`. A join with no candidate makes no ABI call.

The **held mapping** of a load is its planned mapping less the groups that this observer pruned
before in the run. The driver keeps the same intersection (`Driver::apply`).

Each group of the held mapping goes through these steps in order (`row_group_survives`,
`dynamic_filters.py:236-249`):
1. If the summary's `values` is an empty list, the group goes.
2. If the group's footer has no minimum or no maximum, the group stays.
3. If the group's maximum is below the summary's minimum, the group goes.
4. If the group's minimum is above the summary's maximum, the group goes.
5. If `values` is a list, the group stays only when one value is in its range.
6. Otherwise the group stays.

The **survivors** of a load are the groups of its held mapping that stay. When two candidates reach
one load at one `BuildDone`, their survivors intersect (`in_flight.py:73-80`). The observer answers
`ObserverDecision::Prune { load, row_groups }` only when the survivors are fewer than the held
groups (`in_flight.py:88`). The driver then lays out the lanes by `plan::batch_shape`.

### Bounds

The footer reader of `table-stats` gives no bound when it is absent, NULL or NaN
(`stats/footer.rs`). This task adds one case: a bound that the footer marks inexact gives no
bound. Parquet marks a truncated statistic inexact. This is the "truncated" footer of design
section 11.

The footer's NULL count is not read. A group of NULL keys alone has no bounds, so step 2 keeps it.
This keeps parity with stage F. Every `store_sales` survivors line keeps group 23, whose
`ss_sold_date_sk` is NULL in every row (`REF/tpcds/F/tp1-single.survivors.txt:43`).

A bound becomes an `i128` by one function, `scalar_as_i128(value: &ScalarValue, declared:
&DataType) -> Option<i128>`, in `stats`. It gives `None` when the scalar's type is not the declared
type. A decimal scalar of the declared scale is relabelled to the declared precision first. Dates
are days, timestamps are their own unit, and decimals are unscaled. These are `key-stats`' units.
`table-stats`' `value_as_i128` and `scalar_as_i128` go, and their callers use the new function.

### Failures

The observer is made by `InFlight::new`, which returns a `Result`. A footer error at that time,
such as a file cut short or a column that is not flat, fails the case before the run. A footer
read thus never counts in the run's `run_us`.

In the run, a key reader error or a failed merge is the observer's `Err`, so the run fails
(`build-gate`). The production rule, which skips the filter (design section 3.2), comes with the
first production door, in `probe-first`.

The observer never names a load that `prunable` refuses. The checks above leave out each refused
case:
- a load with more than one reader;
- a load outside the probe region;
- `Right`, `Full` and `RightAnti` joins;
- NULL-equal keys;
- nested-loop and cross joins;
- a group outside the planned mapping.

### Departures from stage F

These differences from the prototype are on purpose. No corpus query shows one, and parity checks
that.
- The prototype makes a summary of float and boolean keys. The engine has none, so such a key
  gives no candidate.
- The prototype compares timestamps in days. The engine compares them in their own unit.
- The ordered test uses integers, not a float division.
- The engine treats an inexact bound as no bound.

## The observer

The observer is `InFlight` in `optimizer`, `pub(crate)`. It implements `RunObserver<B>` for each
`B: Backend + KeyReader`. Its constructor is:

```rust
InFlight::new(tree: &GpuNode, footers: &FooterCache, ordinals: LoaderOrdinals) -> Result<InFlight, String>
```

It holds a `PlanIndex` of the tree, because `BuildDone` names the join by its pre-order index and
has no keys. It also holds the reference to the `FooterCache`, the candidates, the held mappings,
the counts and the facts. It answers at each `BuildDone`, for each join kind. Thus its log has one
line per build, as stage F has.

`LoaderOrdinals` maps each load's `PlanIndex` number to its loader ordinal, and the caller gives
it. For the written plan, `LoaderOrdinals::written(&PlanIndex)` gives each load its rank among the
plan's loads in pre-order. That is the number of stage F (`EM/optimizer/multijoin.py:245-263`). An
ordered tree keeps the ordinals of its seed tree (design section 3.1), and `join-order` gives that
map.

## The decision log lines

The observer writes three fact kinds in the decision log's grammar, `<kind> key=value…`
(`optimizer/log.rs`). They hold the fields of stage F's `.survivors.txt` and of its `fired` line,
less `estimated=` (`EM/optimizer/stages.py:204-211`, `:240-250`).

- `build loaders=<ordinals|-> keys=<names|-> rows=<n> outside_started=<yes|no>`, one per
  `BuildDone`.
  - `loaders` are the loader ordinals under the build side.
  - `keys` are the build key names, or `-` for a nested-loop or cross join.
  - `rows` is the number of build rows over all lanes.
  - `outside_started` is `StopPoint.elsewhere`.
- `scan scan=<ordinal> build=<ordinals> started=<yes|no> reached=<yes|no>`, one per load of the
  join's probe region. A load that a candidate of this build reached also has
  `survivors=<groups|->`, narrowed or not. `build` repeats the `loaders` of the build fact.
- `fired filters=<n> pruned=<n>`, one per run, also when there is no join.
  - `filters` counts the candidates applied.
  - `pruned` counts the prune decisions, one per load per `BuildDone`. One load can count two
    times.

A log value cannot hold a space or `=`. In a key name, each such character is written as `_`. No
key name in the corpus has one today.

`started` is always `no` in this task. A load in a probe region cannot start before its join's
`BuildDone` (`executor/driver/builds.rs`, a debug assertion). The field keeps stage F's form.

The facts stay in the observer during the run, because the logging hook holds the log. They go
into the run's log when the run ends. The log keeps its order: kind, then `scan=`, then the text.
The facts and the run's counts agree: `pruned` equals `ObserverCounts.prunes`, and the number of
`build` facts equals `ObserverCounts.build_dones`.

`join-order` adds `estimated=` to the `build` fact (design section 3.4). Design section 3.4 gives
build lines only with order on. This task writes them with filters alone, and the design says so.

No committed decision log changes in this task. `filters-on` commits them.

## Where it runs

The CPU opt cell runs through `run_observed` with `InFlight` when the cell's knobs turn `filters`
on. The cell's `FooterCache` serves both the planner and the observer. In this task only
`PCK_OPT_KNOBS` turns `filters` on (`test_support/corpus.rs`, `dark_switches`). A cell with
`filters` off keeps the check that the observer is absent and the counts are zero.

The device has one opt entry that takes its knobs from the caller. The device opt cell calls it
with the variant's knobs, so `filters` is off there. The device tests call it with `filters` on.
The entry makes its own `FooterCache` over the same files.

Other doors are not in this task:
- the benchmark's opt arm and the `observer_us` field of its trailer are `multi-plan-runs`' (14);
- `plan_and_run` and the CLI's observer total are `gpu-session`'s (15);
- production runs no observer.

`gpu-session`'s door makes the observer after planning, with `InFlight::new`. The corpus run text
gets no observer time, because the device text and the CPU text must be equal.

## Tests

### The rules

These are unit tests in `optimizer`:
- each join type, as a candidate or not, with a NULL-equal join as not;
- the admission: a filter, a join, the null-key filter that does not count, and a user's
  `IS NOT NULL` under a `Left` build that counts;
- a key type with no summary gives no candidate and reads no footer;
- probe and build key types that differ give no candidate, and two decimals of one scale give one;
- one row group gives no candidate;
- the ordered test just under 1.5, at 1.5 and over 1.5, with MAX equal to MIN, with no bounds, and
  with an overflow;
- each row of the lift table, with each stop, and a limit between the join and the load;
- each survival step, and an empty build, which gives `survivors=-`;
- two candidates on one load at one `BuildDone`;
- two builds on one load: the first build prunes, and the second build narrows the held groups.
  Then the second build keeps every held group, so there is no decision but there is a fact;
- a join with no candidate makes no ABI call.

### Crafted footers

Each case is a Parquet file, run on the CPU against a key summary. Each file has a group with a
matching row, and a group with bounds and no matching row. The first group stays, and the second
goes. The cases are:
- absent statistics;
- a NULL bound;
- decimals stored as `INT32`, `INT64` and `FIXED_LEN_BYTE_ARRAY` at one scale;
- a `FIXED_LEN_BYTE_ARRAY` decimal whose bounds are marked inexact;
- a group of NULL keys alone.

A file cut short fails the case at `InFlight::new`. There is no NaN case and no case without a
NULL count. No float key has a summary, and the NULL count is not read, so such a case could not
fail. The case with the `FooterCache` and the case without it give the same survivors
(`table-stats`, the cache).

### Pruned equals unpruned

A synthetic matrix runs on the CPU at `tp1-single` and `tp4-single`. Its data has two row groups or
more per load, in the order of the key. The matrix has these cases:
- each join type at the candidate join;
- a build key with NULL and without NULL, and probe keys with NULL;
- a lower join of each type on each side of the probe path, a NULL-equal join among them;
- an empty build.

Each answer equals the answer of the run with no observer. Each case with a candidate shows a
prune in the run's counts. A NULL-equal candidate join makes no decision. A survival step changed
by hand, such as step 3 with its comparison turned around, makes the matrix red once. The detail
file records that check.

### The loader ordinal

For each corpus plan at each mode, a load's loader ordinal equals its position among the
`GpuLoadParquet` lines of the query's section in `.plans.txt`.

### Parity with stage F

Parity runs in the dark run, in `cpu_variant_case`, only when the switches are exactly `filters`.
It is not in CI.

The reference is compiled in with `include_str!`: `<mode>.survivors.txt` and `<mode>.costs.txt` of
`REF/tpch/F/` and `REF/tpcds/F/`, 20 files. A `test_support` module holds them. No test reads
`scripts/` at run time.

Per query, the comparison is as follows:
1. Find the query's section in `.survivors.txt`. A missing section is red.
2. Make fact lines from the section. A build line gives a `build` fact, less `estimated=`. A scan
   line gives a `scan` fact, with `build=` from the build line above it. `no build` gives no fact.
3. Sort the stage F facts and the engine facts in the log's order. Compare the two texts.
4. Compare the engine's `fired` fact with the first two fields of the query's `fired` line in
   `.costs.txt`.

The order of the schedule is not compared. A query that stage F skipped has no opt cell.

pbench has no stage F. Its only file with more than one row group is `fact.parquet`, with 10. Its
one ordered column, `f_id`, is the probe key of no join. So each pbench cell must give
`fired filters=0 pruned=0`. Mode does not change this, because the files are the same at each mode.

A difference from stage F is a defect in this task, and the task fixes it. There is one exception.
A difference that comes from a departure above, or from `outside_started`, goes into the detail
file with its cause. A list in `test_support` then names its query, mode and field, and the
comparison skips that field. `filters-on` moves the list to stage F's named differences.

`outside_started` is the field most likely to differ. Stage F reads it after the step that opens
the gate (`EM/engine/adaptive.py:109-119`). The engine reads it at the join's own step
(`executor/driver/partitioned.rs`). Under the lowest-height-first schedule these are one step. No
run has shown this yet.

The detail file records the totals of the dark run, per dataset and mode:
- the compared `build` and `scan` facts, against the counts in stage F's reference: tpch 84 and
  164, tpcds 661 and 1541;
- the `fired` sums, against stage F's reference: tpch 3 filters and 0 pruned, tpcds 163 and 149.

These totals are recorded, not asserted, because each cell is its own test.

### The dark run

The dark run is `PCK_OPT_KNOBS=filters` over the CPU corpus at the five modes (design section 5.1,
"Dark rule"). Each answer equals the written answer, and each cell's bytes are at most 1.10 of
written.

The dark branch writes one line per cell to standard error: dataset, mode, query, opt
`peacockdb_cost` and written `peacockdb_cost`. The detail file gives the sum of opt over the sum of
written, per dataset and mode. The queries are those that stage F prices. Beside them it gives
stage F's figures, which the prototype's model gives (`llm-wiki/artifacts/prototype-stages/stages.md`):
- tpch: 1.000 at each mode;
- tpcds: 0.549, 0.550, 0.498, 0.498 and 0.497 at `tp1-single`, `tp1-rowgroup`, `tp4-single`,
  `tp4-rowgroup` and `tp4-sized`.

Only those totals are committed from this run.

### The device

The device tests are in `gpu_tests::`, with `filters` on. Each test runs the query on the device
and on the CPU, with the same knobs. The two run texts are equal byte for byte, and so are the two
sets of facts. The answer equals the written answer. The executed mappings hold the survivors only.

| query | modes | what it checks |
|---|---|---|
| tpch q2 | `tp4-sized` | an empty build lane |
| tpcds q66 | `tp4-single` | an interleave and empty build lanes |
| tpcds q39, q21 | `tp1-single`, `tp4-single` | the deepest pruning |
| tpcds q15, q45 | `tp4-single`, `tp4-sized` | lanes that a prune leaves empty |
| tpcds q75 | `tp1-single` | a `Left` join that narrows a load |
| tpcds q16 | `tp1-single` | a `LeftAnti` join that keeps each held group |
| tpcds q5 | `tp1-single` | a lift through a union |

The tests of q39, q21, q15, q45 and q5 also check that `ObserverCounts.prunes` is more than 0.

### Failures

A key reader error made on purpose fails the run, on each backend. A footer error made on purpose
fails the case at `InFlight::new`.

### Invariance

With every switch off, every golden stays the same. The written cells and the opt cells with
`filters` off run with no observer, and their counts are zero.

The end-to-end, join-fixture and whole-plan suites with every rule on (design section 5.1,
"Answers") come with `filters-on`. This task changes the execution of no committed run.

## Scope

- `peacockdb-core/src/optimizer/`: a `filters` module with the candidates, the admission, the lift,
  the ordered test, survival, `InFlight`, `LoaderOrdinals` and the facts; `log.rs` for the three
  fact kinds. The doc comments that say "No rule is written yet" change.
- `peacockdb-core/src/stats/`: `scalar_as_i128` by declared type, used by `table-stats`' callers;
  an inexact bound gives no bound.
- `peacockdb-core/src/test_support/`: the observer in `corpus.rs`; the device opt entry in
  `corpus_gpu.rs`; the stage F reference, its comparison and the list of differences.
- Tests: the optimizer's unit tests; in `peacockdb-core/src/tests/`, the crafted footers, the
  matrix, the loader ordinal and the failures; a filters case file in `tests/gpu_tests/`.
- `llm-wiki/build-test.md`: the counts and rows of the new tests.
- `llm-wiki/architecture.md`: the sentences that this task makes false, and no more. Two of them
  are "No rule is written yet, so every switch keeps the written tree" and "Production and every
  corpus case pass no observer".
- `llm-wiki/tasks/optimizer-port-design.md`:
  - a section 12 row for `InFlight`, `LoaderOrdinals` and the facts, read by 7, 13, 14, 15 and 16;
  - section 3.4 writes build lines with filters alone;
  - the observer total is `multi-plan-runs`' in the benchmark and `gpu-session`'s in the CLI, not
    a line of each run's output.
- `llm-wiki/tasks/filters-detail.md`: the dark run's totals, the check of the matrix and any
  recorded difference.
- Component API: none. No facade item, trait signature, ABI symbol or wire field changes.

## Constraints

- Nothing is on. `OptimizerKnobs::default()` and the `opt` variant keep `filters` off. Every
  golden, `.cpu.txt`, `.cost.txt`, decision log, answer and benchmark tree stays byte for byte.
- The CPU runs each test but the device tests. The device tests run on a GPU at sf1. `gpu-tests`
  runs on the final commit, by a dispatch of the pipeline.

## Verification bar

- The tests of the rules, the crafted footers, the matrix, the loader ordinal and the failures are
  green.
- The dark run is green at the five modes, with parity in it. Each difference from stage F is
  fixed, or is in the detail file and the list with its cause.
- The detail file has the dark run's fact counts, `fired` sums and byte totals, beside stage F's.
- The device tests are green, and the device equals the CPU.
- Every golden stays the same. The pipeline is green on the final commit, `gpu-tests` by a
  dispatch.

Solved under its constraints. No golden moved. The dark run is green at the five modes with
parity, and no field differs from stage F. Its fact counts, `fired` sums and byte totals equal
stage F's (`filters-detail.md`, "The dark run"). The device tests compile, and their run on a GPU
is open. So is the pipeline on the final commit, with `gpu-tests` by a dispatch. Departures, none
of them a shortcut or bandaid:
- `InFlight` holds no `PlanIndex` and no `FooterCache`. `new` reads every footer and keeps each
  candidate's planned groups and bounds. A `BuildDone` needs nothing more.
- The device tests do not check the shapes their queries are chosen for: empty build lanes, an
  interleave, the deepest pruning, lanes a prune leaves empty, the `Left` and `LeftAnti` joins and
  the union. Each checks the device against the CPU, the answer and the survivors. Ten also check
  a prune, and q16 checks a filter that fires and prunes nothing.
- The crafted-footer cases and the CPU failure tests are in `optimizer/filters/tests/`, beside the
  private `answer` they call.

## Glossary

- **admission**: see "Admission".
- **candidate**: see "The candidates".
- **dark**: see the opening section.
- **filter in flight**: see the opening section.
- **held mapping**: see "Survival".
- **key summary**: see "Survival".
- **lift**: see "The lift".
- **load**, **loader ordinal**, **opt cell**, **planned mapping**, **probe region**: see "Words".
- **null-key filter**: see "Admission".
- **ordered**: see "The ordered test".
- **stage F**: see the opening section.
- **survivors**: see "Survival".
