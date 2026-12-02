# A run of several plans is one section, and the benchmark times planning

Kind: production

Lost builds run first (`optimizer-port-design.md`, section 4.2) make one query several plans: its
pre-runs, then its main plan. Everything that reads a run today reads one tree: the golden
section, its cost, the records, the NVTX capture, the benchmark tree and its statistic. This task
makes each of them read several, before any pre-run exists, and gives the benchmark an opt arm
timed against the written one by the paired statistic of design section 5.4. With one plan per
query, as every run has until `probe-first`, every committed golden, record and benchmark tree
stays byte for byte; the page changes by one sentence (below).

## A section of several plans

- **The text.** A run of one plan renders as today: `early_exit=` and its tree
  (`plan_text/run_text.rs:22-28`). A run of several renders each pre-run under
  `--- pre-run <k> ---`, each with its own `early_exit=` and tree, then `--- main ---` and the main
  plan's. Pre-runs are numbered from 1 in ascending order of their candidate's lowest loader
  ordinal, the order `prototype-probe` numbers them by (`prototype-probe.md:22-23`), so the two
  engines' pre-run `k` is the same build. Design section 4.2's plan goldens hold no pre-run. The
  renderer takes the plans' trees and reports in order.
- **The parser.** `parse_run_section` (`test_support/golden_text.rs:191-243`) returns the plans in
  order, each with its ordinal (0 for the main plan, `k` for pre-run `k`), its marker and its nodes;
  a section of one plan is one plan with ordinal 0. A header out of order, a repeated ordinal, a
  plan with no tree, or a `--- main ---` with no pre-run before it is a parse error, not a panic in
  a later check.
- **The corpus checks** (`tests/test_corpus_goldens.rs`) read per plan:
  - the loaders against their row groups, by that plan's marker (`:299-330`);
  - one root per plan, the tree the indentation draws (`:475-502`);
  - the line count (`:440-472`): two per node, one `early_exit=` per plan, and one header per plan
    when there are two or more;
  - the root against `.result.txt`, by the main plan only (`:368-401`).
  The per-node checks (`:218-292`) already hold over any number of trees. Each check's body becomes
  a function over one parsed section, and a test runs them on made-up sections of two plans, each
  red case red: a pre-run whose marker misreads its loaders; two roots in one plan; a header out of
  order; a main root that differs from the result, while a pre-run's root that differs is green.
- **The cost.** `cost_text_from_cpu` (`test_support/cost_model.rs:65-99`) sums every node line, and
  a header is no node line, so a section's cost is every plan's and the bytes bar pays the
  pre-runs; a test holds it on a section of two plans.
- **On the device** the case renders its plans the same way, and `assert_section`
  (`corpus_gpu.rs:71-75`) compares the whole text. Each plan's run gets its own `PlanIndex` and
  schema-validation hook (`corpus_gpu.rs:45-53`), since the hook borrows one index.
- **The prototype's readers** of the engine's `.cpu.txt`: `scripts/exec_model/tests/corpus.py`'s
  `cpu_rows` (`:121-129`) reads the main plan's nodes only, and `plans/cost_model.py` (`:105-116`)
  sums every plan's, as the engine does.

## Running several plans in a case

Nothing runs several plans one after another today: `run_roots` runs one fused plan
(`executor/mod.rs:1213-1252`), and on the device `begin_plan` replaces the loaded plan and
`end_plan` drops every handle (`peacock_gpu.h:278-285`, `:399-400`).
- **`test_support::run_plans`** runs a list of trees in order on one backend, each a plan of its
  own, on the device in its own session (`gpu_session.rs:22-91`; `gpu-session` turns it into a loop
  over one `Session`, and a plan's span then leaves out the executor's creation), each with a
  schema-validation hook of its own. It returns, per plan, its ordinal, its tree, its `RunReport`,
  the join regions its run returned and its wall span, from its executor's creation to its
  destruction as `run_us` is timed today (`corpus_benchmark.rs:286-293`). Between two plans it holds
  the plan before to `in_flight_bytes` 0, `holds` equal to `releases` (`executor/mod.rs:656-663`)
  and its regions drained: the test of design section 4.2, step 7, that no pre-run's batch outlives
  its plan. That check is a function over one `RunReport` and its regions, and a test feeds it one
  with `in_flight_bytes` over 0 and one with `holds` unequal to `releases`, each red.
- **Its callers** until `probe-first` are tests only, with a written tree as a stand-in pre-run:
  tpch q1 then tpch q6, on the CPU and the device at `tp1-single` and `tp4-sized`, each plan's text
  equal to its own single-plan section, the section's cost the sum of theirs. `probe-first` ports
  the function into `optimizer::plan_and_run` rather than calling it, since `optimizer` cannot reach
  `test_support`, and returns the same per-plan spans.

## Records and captures

- **The plan ordinal** is a column after `run_index`, as in the section: 0 for the main plan, `k`
  for pre-run `k`. `COLUMNS` (`test_support/mod.rs:1797-1815`), its doc, `row` (`record.rs:72-101`)
  and `HEADER_NOTES` (`:256-305`) gain it. `rows_match_the_recipes` (`:133-209`) checks each plan's
  rows against that plan's recipes, since seqs restart per plan. The calls a `RunObserver` makes
  (`build-gate`) are rows of the plan they ran in, on their handle's producer: the seq
  `batch.producer()` gives and the index the driver numbered them with (`key-stats.md:97-104`), so
  a record of a run with an observer has no gap at the producer's seq. Each such row names the
  producer's `node_seq` and `node_type`, and `record_rows` (`record.rs:34-62`), which walks
  `report.abi_calls` per node today, reads the observer's slot too. A test on made-up rows is red
  without the observer's rows and green with them.
- **Sums over plans:** a case's `device_us`, `load_us` and bytes are every plan's; its peak is the
  largest of its plans' `RunReport.peak_bytes`.
- **NVTX.** The harness's range is one level: a second push replaces the first
  (`peacock_gpu.h:241`). A run of one plan pushes its case range once around its rounds, named as
  today (`corpus_benchmark.rs:282`). A run of several pushes the case range around each plan's run,
  named `<dataset>.sf<sf> <query> <mode> plan <k>`. `nvtx_names.case_of` (`:105`) returns the case
  and the ordinal, a name with no ` plan <k>` reading as plan 0, and its module doc's three levels
  say so; `nsys_hbm.py` (`:149`, and its `--case` at `:406`) and `nsys_calls.py` (`:210`) group
  ranges by case and key a call by its ordinal. Their tests gain synthetic captures with and without
  plan names.
- **The calibration scripts** key a call by its plan as well: `plot.py`'s `CALL` and `executions`
  (`:95-96`, `:148-163`), `nsys_hbm.py`'s `key_calls` and `row_key` (`:173-201`), `record.py`'s
  `HBM_CALL` (`:28-29`). A record or an `hbm.tsv` written before the column reads as plan 0, so the
  committed records and figures still read; `join_records.py` refuses to join records whose column
  lines differ (`:93-95`), as today.
- The fused benchmark's rows (`prototypes/fuser/benchmark/device.rs:231`) are plan 0; its test's
  column count (`prototypes/fuser/benchmark/tests.rs:76`) reads `COLUMNS.len()` and moves with it.

## The benchmark: planning timed

- **Planning inside the round.** `measure` plans once outside every run today
  (`corpus_benchmark.rs:239-257`). The query's DataFusion physical plan is still made once, outside
  the rounds; each round then plans from it to the tree ready to run, pre-runs included once they
  exist, and runs. `plan_us` is that planning plus every pre-run's span from `run_plans`; `run_us`
  is the main plan's span, as today. Planning
  reads parquet footers (`planner/parquet_nulls.rs:25-28`,
  `planner/translator/scan_mapping/parquet_meta.rs:61`); after the warm-up round they come from the
  page cache. The comment at `corpus_benchmark.rs:239-241` and `build-test.md:3417` ("No measured
  round reads a file from disk") say that the run reads no file and planning reads footers through
  the page cache.
- **The trailer** (`benchmark_trailer.rs:16-34`) gains, before the provenance keys, `plan_us` (the
  chosen round's), `plans=[…]` (every round's, in order, as many as `runs=`), `observer_us` and
  `pair=` (below); `TRAILER_KEYS` gains all four. `observer_us` is the total `join_regions` keeps
  apart for the observer's slot (`key-stats.md:104-107`), 0 without an observer: in a two-arm run
  the opt arm writes no record, so the trailer is the only place its time appears (design section
  3.3). It stays outside `device_us`, which remains the sum of every plan's nodes' `total_us`
  (`plan_text/bench_text.rs:83-87`), so `execute_us` (`benchmark_trailer.rs:70`) and
  `EXECUTE_MEANS` keep their meaning. The host is `plan_us + run_us − device_us − observer_us`,
  planning included: `build-test.md:3520`, the trailer's doc (`benchmark_trailer.rs:38-40`) and
  `DEVICE_MEANS` (`benchmark_report.rs:47-48`, "No planning") say so, and
  `testdata/benchmark-report.html` is written again with that sentence its only change.
- **A tree of several plans** carries each pre-run's tree under its header before the main tree, as
  a section does, each rendered by `render_timings_of_roots` (`plan_text/bench_text.rs:39`).
  `parse_benchmark_section` (`benchmark_tree.rs:17-73`) reads them: `BenchSection.nodes` stays the
  main plan's, so the fuser's readers (`prototypes/fuser/baseline.rs:22-46`,
  `prototypes/fuser/report.rs:153`) read what they read today, and the pre-runs are a field beside
  it. `section_problem` (`tests/test_corpus_goldens/benchmark_checks.rs:60-120`) holds `device_us`
  and `load_us` to the sums over every plan's tree, the peak to the largest, `plans=` to as many
  entries as `runs=`, `plan_us` to the entry of `plans=` at a position where `runs=` holds `run_us`
  (any, on a tie), and `observer_us` present wherever `plan_us` is. A test holds it on a literal
  two-plan tree, green with `observer_us` over 0, and red on a doctored `device_us` and `plan_us`.
- **Trees outside the inventory.** `process_prefill` plans only the inventory's cases that the
  binary's arguments select (`corpus_benchmark.rs:394`), so a tree it never saw panics as not
  prefilled (`:258-262`). The round code gains a `test_support` entry that takes its trees and an
  output directory, prefills those trees' files itself as `process_prefill` does, and writes there;
  the two GPU tests below use it with a temporary directory, so neither writes into
  `testdata/benchmark-results`.
- **The round code on several plans.** A device test runs the round code through that entry on the
  q1-then-q6 stand-in at sf1, parses the tree it writes, holds it by `section_problem`, and its rows
  by `rows_match_the_recipes` per ordinal.
- **Committed trees** are not run again here. A trailer without the four keys reads as one whose
  planning was not timed: the report and the checks take it, and a resumed benchmark runs its
  section again (`benchmark_section.rs:170-191`), as after any trailer change. The fused benchmark
  plans in every round as the tree benchmark does (`prototypes/fuser/benchmark/device.rs:186-210`)
  and writes the four keys.

## The benchmark: two arms

- **Asking for it.** `PEACOCK_BENCH_ARMS=written,opt`, a `pub const ARMS_ENV` beside
  `RESUME_ENV` (`test_support/mod.rs:1568`), makes every case it runs run both arms; unset, a case
  runs the written arm, as today. `run-gpu.sh`'s `cmd_run` (`scripts/env/run-gpu.sh:255-269`) passes
  it on when set, as it does `PEACOCK_BENCH_RESUME`; its header (`:20-24`), the env test in
  `scripts/env/tests/test_run_gpu.py` (`:668-680`) and `build-test.md:2440-2442` name it. An unknown
  arm is refused, and so is the opt arm under a capture (`CAPTURE_ENV`, `test_support/mod.rs:1744`):
  a capture's case range and record are one run's, and `nsys_calls.py` holds a capture to the
  written plan golden (`build-test.md:1764-1765`). An arm's knobs come by its variant's name from
  the table the corpus's variants read (`opt-identity`), so `time-session` can run a variant with
  one rule off.
- **What the opt arm runs** is what the opt cell runs (design section 3.1, `:124-127`). The device
  opt cell plans and runs inline in `gpu_case` (`corpus_gpu.rs:40-75`, `opt-identity.md:88-96`);
  this task factors that into a `test_support` entry, as the cell stands when the task is built
  (with the observer `filters` installs and the `rules=` assertion of `opt-identity.md:100-103`),
  and both the cell and the opt arm call it. A GPU test runs the opt arm through the entry above at
  sf1 on a (query, mode) whose committed `.opt.cpu.txt` node lines differ from its `.cpu.txt` ones
  with `output_rows=` and `output_bytes=` stripped (`opt-identity.md:84-86`), asserts first that
  they differ, then holds the opt arm's node lines to the `.opt.cpu.txt` ones. No opt cell differs
  at this tree; the pair is the first such one in the committed files when the task is built.
- **The rounds.** One warm-up round of each arm, dropped, then ten rounds of each, the leading arm
  alternating, every round planning and running. The opt arm writes `<mode>.opt.benchmark.txt`
  beside the written tree (`corpus_benchmark.rs:69-77`); the prefill holds both arms' files. A case
  whose written plan is refused (design section 3.2) runs the opt arm alone.
- **The pair.** Both arms' trailers carry the same `pair=`, a key drawn once per process. A resumed
  benchmark keeps a two-arm case (`measure_into`, `benchmark_section.rs:31-60`;
  `scripts/env/bench-each.sh:129`) only when both trees hold it under one `pair=` and this run's
  provenance; otherwise both arms run again. A failure or a timeout is written into both trees.
- **What each arm writes.** The record's rows come from the written arm only, since a record's
  heading names one variant and a second heading panics (`record.rs:326-328`, `:379-402`); a case
  that runs the opt arm alone writes no rows. The opt arm's answer goes nowhere:
  `gpu-result.opt.txt` is `time-session`'s. That case's written tree holds its failure record with
  no `pair=`, so a resumed benchmark runs it again.
- **The sf1 case.** The case list is sf40, held to the registry
  (`tests/common/corpus_benchmark_cases.inc:6-9`). One sf1 case, `corpus_query_benchmark!(tpch, 1,
  q3, tp1_single)`, is written in `tests/peacock_gpu_benchmarks.rs` beside the include (`:61`),
  not in the `.inc`, so the registry's test leaves it alone, `process_prefill` plans it when
  selected, and the device test list skips it as it skips every `bench_` case
  (`docker/run-tests.sh:104`). Without two arms asked it writes nothing and says so, so a full
  `run bench` leaves no sf1 tree. It runs as `run-gpu.sh … run bench` with
  `PCK_TEST_FILTER=bench_tpch_sf1_q3_tp1_single` and `PEACOCK_BENCH_ARMS=written,opt`, writes
  through `results_file` (`corpus_benchmark.rs:74`), and `pull` brings both trees home
  (`run-gpu.sh:38`). They then move to `llm-wiki/artifacts/multi-plan-runs/`; `render` and
  `render_csv` (`benchmark_report.rs:141`, `:152`) over that directory give its page row and its
  `benchmarks.opt.csv` row. A tree left under `testdata/benchmark-results` turns
  `the_benchmark_report_matches_the_trees` (`tests/test_corpus_goldens/benchmark.rs:413`) red, so
  none is committed there.

## The report and the statistic

- **Variant trees.** `files_of` (`benchmark_report.rs:256-284`) takes `<mode>.<v>.benchmark.txt`.
  A device's trees are keyed by (device, variant); two sections of one (place, device, variant) are
  the panic `trees` raises today (`:175-185`); `devices` (`:232-238`) lists a device by its written
  files. Without a variant tree the page and `testdata/benchmarks.csv` are as today, the sentence
  above aside.
- **The statistic,** for any two arms, opt against written here and written against the base in
  `time-session`: per round the ratio of `plan_us + run_us`, the second arm over the first; the
  median over ten rounds, the mean of the fifth and sixth ratios; how many of the ten are over 1.
  A query is worse where the median is over 1.10 and at least 9 of 10 are over 1. The comparison
  with 1.10 is exact, in integers over the microsecond sums, and the median is printed in
  per-mille. An arm whose trailer lacks `plans=` is refused, naming it. Beside the statistic stand
  each arm's `device_us` and peak, and the first arm's spread (largest over smallest of
  `plans + runs`). Sections whose `pair=` differ are not paired, and the page says so.
- **Where it goes.** The page shows a paired row under the query's written row; the pairs go to
  `testdata/benchmarks.opt.csv`, its header the place, the device, both arms' `device_us` and peak,
  the median, the count over 1 and the verdict. `benchmarks.csv` keeps its columns and rows. An
  opt-only case shows its opt section with no statistic.
- **Tests** on made-up rounds: the median at exactly 1.10 is not worse; fifth and sixth ratios of
  1.09 and 1.12 are worse; 8 and 9 of 10 over 1; an arm without `plans=` refused; sections of
  different `pair=` not paired; a written and an opt tree of one device read without a panic.

## Scope

- `plan_text/run_text.rs`, `plan_text/bench_text.rs` (the sections and trees of several plans);
  `test_support`: `golden_text.rs`, `mod.rs` (`RunNode`'s container, `COLUMNS`, `BenchSection`),
  `corpus.rs`, `corpus_gpu.rs`, `cost_model.rs` (its test), `record.rs`, `corpus_benchmark.rs`,
  `benchmark_trailer.rs`, `benchmark_tree.rs`, `benchmark_section.rs`, `benchmark_report.rs` and
  its `decided.rs`, `csv.rs` and page; `run_plans`; `prototypes/fuser/benchmark/` (the trailer,
  planning per round, the plan column), `prototypes/fuser/baseline.rs` and `report.rs` (read the
  main plan); `tests/peacock_gpu_benchmarks.rs` (the sf1 case); `scripts/env/run-gpu.sh` and
  `scripts/env/tests/test_run_gpu.py` (the arms passed on), `scripts/env/bench-each.sh`.
- Tests: `tests/test_corpus_goldens.rs` and `benchmark_checks.rs`; parsing a section and a tree of
  several plans, and refusing a malformed one; the check bodies on made-up two-plan sections; the
  two-plan run on both backends; the drop check's red cases; the round code on the device; the
  records' check per plan and with observer rows; the opt arm against `.opt.cpu.txt`; the
  statistic's cases above; a trailer without the new keys read; the report over a variant tree.
- `scripts/calibration/`: `nvtx_names.py`, `nsys_calls.py`, `plot.py`, `nsys_hbm.py` (its `--case`
  too), `record.py`
  and their tests; `scripts/exec_model/tests/corpus.py`, `scripts/exec_model/plans/cost_model.py`.
- `llm-wiki/architecture.md`: `:688-693` (runs of several plans beside fused ones), `:1570-1580`
  (the section's text), `:1644-1649` (cost over every plan). `llm-wiki/build-test.md`: `:109-121`,
  `:1762-1767` (the plan in the case range), `:2440-2442` (the arms passed on), `:1449-1450`,
  `:1596-1599`, `:3417` (the prefill), the tree `:3501-3546` (the four keys, the host gap, the
  pre-run trees), `:3554-3570` (the paired row and `benchmarks.opt.csv`), `:3630-3635` (rounds,
  arms, `PEACOCK_BENCH_ARMS`, the sf1 case), `:3656-3669` (eighteen columns), `:3673-3677` (the opt
  arm refused under a capture); the counts.

## Constraints

- One plan per query everywhere until `probe-first`: every `.cpu.txt`, `.cost.txt`, answer, record,
  `benchmarks.csv` and committed benchmark tree stays byte for byte, and every plan golden;
  `benchmark-report.html` changes by the `DEVICE_MEANS` sentence only.
- CPU for the corpus and the tests; GPU for the device's two-plan run, the round code's test, the
  opt arm's test and the device corpus, on the final commit by a dispatch of the pipeline. The
  benchmark is not run in CI; the sf1 case is run by hand on the GPU with both arms.

## Verification bar

- The two-plan run's sections equal on both backends, each plan's text equal to its single-plan
  section, and the drop between plans asserted.
- Every corpus golden and committed tree unchanged and every check above green, each red case red.
- The statistic's tests green; the sf1 case's two trees, pulled home, and its page row and its
  `benchmarks.opt.csv` row rendered from them, in `llm-wiki/artifacts/multi-plan-runs/`.
- The pipeline green on the final commit, `gpu-tests` by a dispatch.
