# An optimized run has its own identity, and nothing fires in it

Kind: production

Chain Q's rules run in opt cells beside the written ones and are held there by three checks
(`optimizer-port-design.md`, sections 1, 5.1 and 5.2): answers equal to the written plan's, bytes
no more than 1.10 of its, and an opt section for every enabled cell. This task makes the opt cells,
their goldens and those checks, over an optimizer that changes nothing: every rule is off, so each
opt golden equals its written one, and every later task starts from a green board. It settles the
order of tied rows (#306) for every comparison that has one. No rule is written here.

## The switches and the empty component

- **`OptimizerKnobs`** beside `PlanKnobs` (`planner/mod.rs:44-55`), `pub(crate)` until
  `gpu-session` gives the CLI its flags: `filters`, `order`, `probe_first`, `replan`, each a bool,
  `Default` all off. `probe_first` without both `order` and `filters` is refused by
  `plan_optimized` before the pipeline runs, as a `PlanError` naming the missing ones that reaches
  its caller and never the fallback below; `order` without `filters` is allowed.
- **`optimizer`,** a new component (`peacockdb-core/src/optimizer/mod.rs`), with one call: the
  written tree by reference, the knobs and the log in; out a `Result` of a new tree, or none to keep
  the written one, or a `PlanError` (design section 3.2: the optimizer returns errors and never
  panics). With every knob off it returns none and writes only the log's header.
- **The fallback of design section 3.2.** `pipeline::plan` (`planner/pipeline.rs`) calls it at the
  entry of `checked` (`:68-77`), on the tree that runs, in both arms; the budgeted arm's first tree,
  which only sizes (`:37-40`), never reaches it. A new tree goes through `checked`. An error from
  the optimizer or from `checked` on its tree is written to the log as `fallback error=<variant>`,
  the `PlanError`'s variant, and the written tree, which the optimizer never consumed, goes through
  `checked` instead. The pipeline takes the optimizer as a function, a seam a test passes another
  through: one that errs, one whose tree `validate` refuses, and one whose tree is dearer (the
  planted bad rule of design section 5.1, red under a dark run's bytes rule).
- **`planner::plan_optimized`,** `pub(crate)`, takes the knobs and returns the decision log beside
  the tree and its memory model. It is the planning door design section 3.1 gives the opt cells;
  `planner::plan` keeps its signature and calls it with the knobs off, so its 35
  call sites, the CLI and every plan golden are untouched.
- **The component's place:** `lib.rs` declares it with the others and its doc counts it;
  `COMPONENTS` (`cost-report/tests/test_source_formatting/visibility.rs:20`) and
  `coding-style.md`'s lists (`:150-153`, `:179`) gain it. `test_support` reaches the log only
  through `optimizer/mod.rs`, and names none of its types in a `pub` signature.

## The decision log

`optimizer::log` owns the type, its text and its reader (design section 3.4).
- **One text per optimized run,** a `== <query>` section in the corpus, the same on CPU and device
  byte for byte. Its first line is `rules=` and the switches on (`rules=none` here); every other
  line is one fact, `<kind> key=value …`, every number a rounded integer, a scan named by its
  loader ordinal. Lines are ordered by kind, then by ordinal, then by their text, never by the time
  they were made, so a run-time line lands in the same place on both backends.
- **It passes from planning into the run:** `plan_optimized` returns it, the run appends its
  run-time lines, and the case writes it.
- **The reader** parses a section back into its facts; a round-trip test holds writer and reader to
  each other, so parity (a field compared with `prototype-stages`' `.ordered.txt` and
  `.survivors.txt`) and `analyze --asked` read the same lines the log writes. Each later task adds
  its kinds.
- The corpus commits it per mode as `<mode>-mini.opt.decisions.txt`.

## Opt cells

- **A variant names a knob set.** This task makes `written` (every knob off, today's cells) and
  `opt` (the opt cells' knobs, all off here; an enabling task turns its rule on there). A later
  variant, such as `order-on`'s cell with `order` alone, is another name with its own knobs and
  files. The knob sets live in `test_support` (`gpu-session` moves the table into `optimizer` for
  the CLI's `--optimize <variant>`); a `pub` harness function with a std-only signature tells
  whether a variant's knobs are all off.
- **Which cells.** Every `cpu_<mode>` and `gpu_<mode>` cell of `testdata/cost-registry.csv` has an
  `opt` twin at the same mode, enabled exactly where the written one is; the registry gains no
  column. pbench's cells are included.
- **Names.** A written case keeps today's name; a variant's case is
  `<kind>_<variant>_<ds>_<q>_<mode>`, as `cpu_opt_tpch_q1_tp1_single`, so `PCK_TEST_FILTER=cpu_opt_`
  selects them. The corpus macros (`tests/test_cpu_corpus.rs:62-93`,
  `tests/test_gpu_corpus.rs:16-46`) expand both from the same `corpus_query!` line. `RegistryEntry`
  (`test_support/mod.rs:413-424`) gains the variant; `assert_registry_matches_csv`
  (`registry.rs:468-549`) compares the written entries with the columns as today, and in each corpus
  binary the `opt` entries with the written ones one for one, state included, so a skipped or
  disabled opt case is red there.
- **Goldens.** A CPU case of a variant `v` other than written writes `<mode>-mini.<v>.cpu.txt`, its
  derived `<mode>-mini.<v>.cost.txt` and `<mode>-mini.<v>.decisions.txt`, through path functions
  beside `cpu_golden` and `cost_golden` (`corpus_golden.rs:22-29`), under the same
  `UPDATE_CANONICAL=1` and `PCK_UPDATE_SECTIONS` as the rest. The sections of all three are the
  written `.cpu.txt`'s: content where the written cell is enabled and the `skipped: not enabled at
  this mode` marker where it is not, as `declared_sections` writes them
  (`corpus_golden.rs:482-516`). `test_cost_model` derives the opt costs from the opt runs unchanged
  (`tests/test_cost_model.rs:83`, `:128`). A variant case writes no `mini.result.txt` section.
- **No opt plan golden.** The run's render carries the tree, and
  `every_mode_has_a_golden_and_every_golden_has_a_mode` (`plan_goldens.rs:905`) stays as it is; the
  sf40 orders check of design section 5.1 takes its digest over the node lines of the sf1
  `.opt.cpu.txt` sections with `output_rows=` and `output_bytes=` stripped (the figure lines under
  each node are not node lines, and the text prints no times), so a change of bytes alone does not
  move it.
- **A device opt cell** lives in `corpus_gpu.rs`'s `gpu_case`: its answer meets the written
  `mini.result.txt` through `device_answer_matches`, or, for a `live_cpu` line, a live CPU run of
  the same variant. Its render is held to `<mode>-mini.<v>.cpu.txt` by the `assert_section` call
  that holds a written cell's (`corpus_gpu.rs:71-75`), and its decision log to the committed section
  by a call under its own name after `record_gpu_result`, not a second `assert_section`, since
  `write_order.rs` (`cost-report/tests/test_source_formatting/write_order.rs:40-60`) is red on a
  watched name called twice; it watches the new name too. It records no
  answer: under `PCK_WRITE_GPU_RESULT` a variant writes no `gpu-result*.txt`, with a test beside
  `a_device_run_under_a_regeneration_writes_no_golden` (`test_gpu_corpus.rs:96`).
- **Identity while nothing is on.** A test in `tests/test_corpus_goldens.rs` holds every `opt`
  file equal to its written one, section for section, the log aside, while the `opt` knobs are all
  off; the first enabling task turns it off by turning a knob on.
- **A dark run.** `PCK_OPT_KNOBS=<switch>,…` runs the CPU `opt` cases with those knobs, reads and
  writes no opt golden, and holds each answer by the rule and each cost, derived from the run, by
  the bytes rule against the committed written `.cost.txt`. Each case asserts that its log's
  `rules=` line names the switches it was given, so knobs that never arrived are red. An unknown or
  empty switch is refused, and so is the variable beside `UPDATE_CANONICAL` or
  `PCK_UPDATE_SECTIONS`. `scripts/build-test.sh` forwards it (`FORWARDED`, `:47-49`, with its header
  comment, and the `regen` dict of `test_runs_in_the_image_as_the_caller` in
  `scripts/env/tests/test_build_test.py`, `:217-218`, which holds what is forwarded). A dark task
  (`filters`, `join-order`, `probe-first`) runs it in its tests (design section 5.1).

## Variant identity elsewhere

- **Records.** `RunMeta` (`test_support/mod.rs:1824-1834`) gains the variant, with its literals in
  `prototypes/fuser/benchmark.rs:71`, `tests/peacock_gpu_benchmarks.rs:187`, `:332`,
  `corpus_benchmark.rs:140`, `record/tests.rs:132`, `:185`,
  `tests/test_corpus_goldens/benchmark_record.rs:33`, `:71` and `benchmark_run.rs:349`. The
  calibration record's heading (`record.rs:233-245`) writes `variant=` only for a variant other than
  written, so a written record's heading is as today and `scripts/calibration/join_records.py`
  (`:47-48`, `:93-107`) and `plot.py`, which refuse records whose `# run:` lines differ, still join
  them.
- **Benchmark trees:** a variant's tree is `<mode>.<v>.benchmark.txt` beside the written
  `<mode>.benchmark.txt` (`corpus_benchmark.rs:69-77`). The benchmark runs no variant until
  `multi-plan-runs`, which also teaches `benchmark_report::files_of` (`benchmark_report.rs:278-280`)
  a variant tree, skipped today as an unknown mode.
- **Device answers:** the opt file is `gpu-result.opt.txt`, named by the path function
  (`corpus_golden.rs:55-60`) and written by no cell here; `gpu-result-<v>.txt` is the versioned
  file, ignored by git, and an opt file must not take that shape. `time-session` writes it at sf40.
- Cost-report's registry reading stays as it is, since the registry does. `ticket_widget.py`'s
  `no_sort` legend (`:83`, "row for row, in the engine's order") says tied rows compare as a
  multiset, and `testdata/report.html` is made again.

## The answer rule (#306)

An opt answer is held to the committed written answer of its line (`mini.result.txt`, made at the
authoring mode), as design section 1 gives it. Under a regeneration the author cell rewrites that
file in the same run, so there the opt case also runs the written plan and is held to that run.
- **The ORDER BY columns** come from DataFusion's plan of the query at one partition (planned as
  `order_hazard.rs:49-58` plans), cached per query as `output_kinds` is: the topmost sort's
  expressions, found as `order_hazard` finds them (`ordering_of`, `:117-124`; `plan_ends_in_sort`,
  `:70-77`), each mapped through the projections above it to a column of the root. If a key maps
  to no output column, the line is compared as an ordered sequence, row by row.
  `output_ordering()` is not used: a projection drops an ordering it cannot express, so a key left
  out of the output would read as no ORDER BY at all. sf40 lines take their keys planned at sf1, as
  their column kinds are (`duckdb_oracle.rs:505-509`).
- **The class.** Keys and cells are compared under the line's `golden(…)` class (exact, or
  `approx_std` at 1e-11, `STDDEV_TOLERANCE`), the one `device_answer_matches` already uses to hold
  any mode's run to this text (`device_answer.rs:22`, `:197-236`). Every line that is not a
  fingerprint declares one.
- **The comparison:** equal row counts; the sequence of ORDER BY key tuples equal, row by row;
  within each run of equal keys, the rows equal as a multiset, NULL keys tying with each other.
  Where the sort carries a `fetch`, the run at the cut is held by its keys and count only, since the
  cut may take other tied rows. A line with no sort is a multiset. An unordered `LIMIT` (a `fetch`
  at the root, or under nodes that keep positions as `plan_ends_in_sort` walks them, with no sort
  below it, whatever the line's oracle says, as in `nested-limits`) is held by its count, except
  where the written answer has fewer rows than the `fetch` allows and nothing is skipped (e.g. tpcds
  q38's one row under `fetch=100`): there the cut took nothing and the answer is a multiset. A
  section over 256 KiB, a fingerprint, is compared by `fingerprint::compare_over_cap` at
  `DUCKDB_FLOAT_TOLERANCE`.
- **New checks of the written plan.** Opt cells compare row order at the four modes where no written
  answer was made, which no CPU cell does today (`build-test.md:1339-1341`). One red there with
  every knob off is a finding about the written plan: named with its cause, and the task is
  `blocked` until it is fixed or shown to be a tie the rule must admit.
- **#306.** The positional comparators, DuckDB's `same_sequence` (`duckdb_oracle.rs:310`, reached
  also by Sirius through `sf40_sirius_verdict`) and the device's (`device_answer.rs:261`), take the
  same key positions and compare as above; `same_multiset` (`:377-386`), which holds `sort` lines,
  stays as it is, so the `wrong #316` row (`tpch.sf40/sirius.tsv:43`) still differs. Every sf40 row
  recorded `wrong #306` that now meets DuckDB becomes `ok`, each named in the signoff: `cases.csv`
  (tpcds q18 and q73) and `tpcds.sf40/sirius.tsv:61` (q73); one that still differs stays `wrong`
  with its cause. #306 closes and moves to `archive/archived-tickets.md`; it leaves
  `tickets/testinfra.md`'s contents (`:10`) and testinfra's row in `tickets.md` (`:36`), its IDs and
  its count, 9 to 8. `llm-wiki/reports/query-batching.md`, made from `cases.csv` by
  `scripts/calibration/batching_report.py` and checked in CI with `--check`
  (`pipeline.yml:183-188`), is made again.

## The checks

- **Bytes, opt over written.** A test in the cost-report job reads every committed
  `<mode>-mini.<v>.cost.txt` of a variant other than written and the `<mode>-mini.cost.txt` beside
  it, and is red where a section's `peacockdb_cost` is above 1.10 of the written's, per query and
  mode; marker sections are skipped. It takes no list. A test plants a section at 1.11 in `opt`,
  and another in a second variant, and both are red.
- **Coverage,** in the same job: every `opt` file has exactly the written `.cpu.txt`'s sections, a
  marker exactly where the written one has a marker. A missing section is red, and so is a marker
  where the written cell is enabled; the opt cases' states are held in the corpus binaries (above).
  The number of opt content sections over the three datasets has a floor, a constant set to this
  task's count, which a task may raise and never lower. A test removes a section and is red.
- **The base-SHA gate** (`collect_cost_goldens`, `cost-report/src/main.rs:1447-1478`) leaves every
  variant's `.cost.txt` out (`:1454`), with a test: opt goldens are judged against written ones
  only, so an enabling task, which moves every opt section, is not red against its own base.
- **Invariance.** Every plan golden, every written golden and every committed answer file is
  unchanged, but the sf40 rows #306 moves.

## Time and tiers

The opt cells double the corpus's cells: CPU opt cells run in `test_cpu_corpus` in both
dataset-matrix legs, device opt cells in `test_gpu_corpus` in `gpu-tests`, which runs on a push to
master or a dispatch. Today `test_cpu_corpus` takes 177–230 s and `test_gpu_corpus` about 13.7
minutes of `gpu-tests`' 150-minute limit. The added minutes of each are measured on the final commit
and written into `build-test.md` with each tier's case counts.

## Scope

- `peacockdb-core/src/optimizer/` (the component, `log`), `planner/mod.rs` (`OptimizerKnobs`,
  `plan_optimized`), `planner/pipeline.rs` (the call and the fallback), `lib.rs`.
- `test_support`: the variant and its knob sets, `RegistryEntry`, `registry.rs` (`column_for`,
  `assert_registry_matches_csv`), `RunMeta`, `record.rs`, `corpus.rs` (the opt case, the answer
  rule, the dark run), `corpus_golden.rs` (the paths), `corpus_gpu.rs` (the device opt case),
  `duckdb_oracle.rs`, `device_answer.rs`, `corpus_benchmark.rs` (the path only); the `RunMeta`
  literals above; the corpus macros in `tests/test_cpu_corpus.rs` and `tests/test_gpu_corpus.rs`;
  `tests/test_corpus_goldens.rs` (identity); `write_order.rs`; `scripts/build-test.sh` and
  `scripts/env/tests/test_build_test.py` (forwarding).
- `cost-report`: the bytes and coverage checks, the gate's filter, `COMPONENTS`.
- Goldens: per dataset and mode the three opt files, made by the regeneration command. The sf40
  rows #306 moves in `testdata/benchmark-results/h100-80gb-hbm3/cases.csv` and
  `tpcds.sf40/sirius.tsv`, and `testdata/benchmark-report.html` and `testdata/benchmarks.csv` made
  again from them, as `the_benchmark_report_matches_the_trees` holds; `reports/query-batching.md`
  and `testdata/report.html` made again.
- Tests: the refusal of `probe_first`, an `Err` from `plan_optimized`; the empty component keeps its
  tree; the planted fallback; the log's round trip; the answer rule on tied rows in two orders, NULL
  keys, a sort key outside the output, a cut inside a run of ties, an unordered `LIMIT` declared
  sorted, and a float key on a stddev line at `tp1-single`, a one-row answer under a `fetch`; the
  positional comparators on tied rows; the dark run's refusals and its `rules=` assertion; the
  planted bad rule; the bytes check at 1.10 and 1.11; coverage with a missing section and a
  misplaced marker; a disabled opt case red in the registry check; the gate's filter; a device
  variant writing no answer file; a written record's heading unchanged.
- `llm-wiki/architecture.md`: `:29-30` (what `plan` does), `:75` (the knobs), `:1057-1061` (the
  answer rule), `:1646-1649` (the gate), the optimizer as a component.
- `llm-wiki/build-test.md`: the counts (`:7`, `:28`, `:46`, `:1064`, and every tier row a new test
  lands in: the DuckDB oracle, cost-report, `test_corpus_goldens`, the planner's, a row for the
  optimizer's own tests, `test_build_test.py`), the corpus (`:35-38`,
  `:103-104`), goldens (`:1312-1320`, `:1430-1436`, `:1447-1454` and the flow `:1480-1499`), the
  row order (`:747`, `:1335-1341`), the gate (`:1984-1989`), the #306 rows (`:3705-3712`,
  `:3950-3951`), the dark run, the tiers' minutes.
- `llm-wiki/coding-style.md`: the components. `test_support/mod.rs:584`, `duckdb_oracle.rs:308` and
  `device_answer.rs:259`: their comments on row order.

## Constraints

- No rule fires and no plan changes: every committed plan and written golden stays byte for byte,
  and the CLI is untouched.
- The bytes check has no exception list, now or later.
- CPU for the corpus and goldens; GPU for the device opt cells, once, on the final commit, by a
  dispatch of the pipeline.

## Verification bar

- The opt goldens of tpch, tpcds and pbench at five modes committed, each equal to its written one
  but the log; the identity test green.
- The bytes, coverage, registry and gate tests green, and their planted cases red.
- Every opt answer equal to its written one by the rule, at every mode; #306's comparators in
  place, the sf40 rows moved and named, the benchmark report made again.
- The pipeline green on the final commit, `gpu-tests` by a dispatch with the device opt cells in
  it; the added minutes in `build-test.md`.

## Signoff

Solved under its constraints: no rule fires, every opt golden is its written one, no plan, written
or answer golden moved; #306 moved tpcds q18 and q73 in `cases.csv` and Sirius's q73 in
`sirius.tsv` from `wrong` to `ok`. Departures, none of them a shortcut or bandaid:
- The answer rule lives in `test_support/answer_rule.rs` and cost-report's checks in `variants.rs`.
- Coverage also requires every opt file to exist; the stddev float key is a unit test, and tpcds
  q39 runs one in the corpus.
- A run-time fact comes from any node but the unload, whose batches reach no hook.
- The device opt cells, their answer rule and the inode test are type-checked only until the
  dispatch on the final commit, which also gives the tiers' added minutes.
