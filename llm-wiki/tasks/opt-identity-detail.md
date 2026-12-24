# opt-identity — detail

## Routing

- Branch `ENS-opt-identity` from `ENS-df-guards` (`0c43b5b1`).
- CPU: builds, the corpus and the goldens, through `scripts/build-test.sh`, its build cache carried
  over from df-guards; the sf1 datasets linked in.
- GPU: the device opt cells once, on the final commit, by a pipeline dispatch.

## Run log

- The carried-over build cache failed the first build: `flatc_fork`'s rlib has another
  worktree's `OUT_DIR` baked in (`strings` on the rlib names that worktree's `out/bin/flatc`), a
  path the container does not mount, so `build.rs` panicked "failed to run flatc".
  `scripts/build-test.sh -- cargo clean -p flatc-fork` rebuilt it; the rest of the cache was
  reused.
- The optimizer seam: `planner::plan_with` takes the optimizer as an `FnOnce`, so a test plants
  one that errs, one that returns a refused tree (a `GpuUnload` over a `GpuUnload`: `validate`
  says a sink is not a root), or a dearer one. Red first with the pipeline ignoring the
  optimizer (three fallback tests failed on the log line), green with the fallback:
  `cargo test --features rust-only -p peacockdb-core --lib -- optimizer:: planner::tests::optimized`,
  11 passed.
- The local disk held 3.4 GB free mid-task: the carried-over cache kept fourteen stale test binaries
  (about 1.2 GB each, from df-guards' runs) and 3.2 GB of `incremental/`. Deleting both freed 18 GB;
  cargo relinks what it needs.
- Mutations, each red then restored: the bytes rule at 3.00 instead of 1.10 turns
  `the_bytes_rule_takes_1_10_and_refuses_1_11` and `a_planted_dearer_tree_is_red_under_the_bytes_rule`
  red; the twin check reading the written entries on both sides turns
  `an_opt_case_is_held_to_its_written_twin_one_for_one` red
  (`cargo test --features rust-only -p peacockdb-core --lib -- test_support::corpus::tests test_support::registry`).
- Forwarding: `PCK_OPT_KNOBS` in `test_runs_in_the_image_as_the_caller`'s `regen` dict was red
  (`'PCK_OPT_KNOBS'` missing from the `-e` names), green once `FORWARDED` names it:
  `scripts/build-test.sh -- python3 scripts/env/tests/test_build_test.py`, 38 passed.
- The gate's filter: `the_regression_gate_reads_no_variants_cost` red with both `.cost.txt` files
  collected, green once `collect_cost_goldens` skips a variant's
  (`cargo test -p cost-report --bin cost-report -- variants::`).
- The identity test `every_opt_file_is_its_written_one_while_the_opt_knobs_are_off` was red before
  any opt golden existed (no `tp1-single-mini.opt.cpu.txt`).
- The opt goldens: `UPDATE_CANONICAL=1 scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --test test_cpu_corpus -- cpu_opt_`,
  1047 passed in 435 s, every case's answer held by the rule at its own mode (under the
  regeneration, to a run of the written plan at the author mode). It wrote 45 files, three per
  dataset and mode, and no other: each `.opt.cpu.txt` and `.opt.cost.txt` is byte for byte its
  written file (`cmp`), each `.opt.decisions.txt` section `rules=none`; 1055 sections over the
  three datasets, 8 of them markers, so 1047 content sections, the coverage floor.
- #306 from committed data, no device run: with the comparators taking the keys,
  `every_sf40_device_answer_meets_duckdb` went red naming tpcds q18 and q73 as `wrong (#306)`
  and meeting DuckDB, and `every_sf40_sirius_status_meets_its_answer` named Sirius's q73. Both
  `cases.csv` rows set `ok` by hand with the note cleared; `sirius.tsv` rewritten by
  `UPDATE_CANONICAL=1 … every_sf40_sirius_status_meets_its_answer`, its kept note `#306` then set
  to `-` as every other `ok` row's. tpch scan-limit stays `wrong #316`. Then
  `UPDATE_CANONICAL=1 … --test test_corpus_goldens -- the_benchmark_report_matches_the_trees`
  (the page and `benchmarks.csv`) and `batching_report.py` without `--check` (two `#306` lines
  gone from each of two lists); `--check` then passes.
- The whole cpu rung, rust-only, after `rustfmt` on the touched files (fed on stdin: run on a file
  it recurses into untouched modules, several of them not rustfmt-clean):
  `--lib` 1301 passed and 2 ignored (1303; 1271 before, 32 new); `test_cpu_corpus` 3574 passed in
  455 s on this 8-core host, the written cells and all 1047 opt cells, every opt answer held by
  the rule at every mode, so no finding about the written plan's row order; `test_corpus_goldens`
  67, `test_cost_model` 3, `test_golden_format` 41, `test_crate_privacy` 1; cost-report's
  `--bin cost-report` 57 (49 before) and `--test test_source_formatting` 61.
- `test_source_formatting` was red once: `nothing_is_pub_super` refused `pub(super)` on the
  optimizer's `knobs.rs` and `log.rs` functions; the layout names `pub(crate)` as the level, and
  with it 61 passed.
- `testdata/report.html` made again (`scripts/build-test.sh -- python3 scripts/ticket_widget.py`):
  the `no_sort` hover text on every such row, nothing else; `test_ticket_widget.py` 11 passed.
- The device code (`corpus_gpu.rs`, `corpus_benchmark.rs`, the fuser's `device.rs`,
  `test_gpu_corpus.rs`, `peacock_gpu_benchmarks.rs`) is cfg'd out of rust-only, and the C++
  configure needs `third_party/cudf`, which this tree does not check out. It was type-checked
  with `cargo check -p peacockdb-core --tests --features gpu` in a scratch target dir, with
  `CMAKE` (passed by `--pass-env`) a script that does nothing for peacockdb-ffi's cmake calls and
  runs the real cmake for flatc-fork's; nothing links in a check. No error, no warning. The scratch
  dir is deleted. The first try stood in for every cmake call, so flatc-fork cached a build with no
  flatc; `cargo clean -p flatc-fork` there fixed it.
- Time, this 8-core host: `test_cpu_corpus` 3574 cases in 455 s; its 1047 opt cells alone in
  170 s (`-- cpu_opt_`). The CI figures, and the device tier's, come from the final commit.
- The dark run end to end through `build-test.sh`: `PCK_OPT_KNOBS=filters,order … -- cpu_opt_tpch_q`
  110 passed (each log `rules=filters,order`, each cost within 1.10 of the written section);
  `PCK_OPT_KNOBS=bogus` refused naming the switches; beside `UPDATE_CANONICAL=1` refused. No
  golden moved.
- The log passes from planning into the run. `optimizer::run_facts(node, lane, rows)` is what
  the rules record from each batch a node emits; no rule records any yet. The opt cell's run, on
  CPU (`corpus::run_logged`) and on the device (`gpu_case`), takes the log `plan_optimized`
  returned and installs `corpus::logging_hook`, which runs the schema validator where there is
  one and then records `run_facts`' facts into the log in its line order. The case writes the log
  (CPU) or holds it to the committed one (device) after the run. No executor change: the hook is
  `run_with_hook`'s `OutputHook`. The hook sees every node but the unload, whose batches go to the
  answer.
- Fixes after the first pass:
  - `a_device_variant_under_a_recording_writes_no_answer_file` now also holds the inode of
    `gpu-result.txt`. Without the variant guard in `record_gpu_result`, the opt cell would write
    q6's tp1-single answer, the same bytes as the written one, so the byte check alone would
    pass. But `merge_mode_section` always publishes by `rename`, so the inode moves and the
    test goes red. This is by reasoning: the test needs a device. Its code is type-checked
    (`cargo check -p peacockdb-core --tests --features gpu`, with peacockdb-ffi's cmake stood
    in as before): no error, no warning.
  - Doc comments cut to ten lines (`write_order.rs`, `record_gpu_result`,
    `assert_registry_matches_csv`).
  - `mod answer_rule;` moved above the prefill's comment, and the macro docs now name the `opt`
    twin.
  - The AnswerOrder reader in `corpus.rs` is now `answer_rule_order`, apart from the benchmark's
    `answer_order`, and it plans through `physical_plan`. `results_file` calls `variant_infix`.
    The device case's messages name the variant, and the `lib.rs` doc is wrapped.
  - `build-test.md`: the #306 history dropped, and the DuckDB profile inputs counted 48 + 99.
  - The #306 DuckDB test gained a `fetch` cut: the last run's other tied row meets at
    `fetch=3`, and fails with no `fetch`.
  - Rerun:
    - `--lib`: 1301 passed, 2 ignored;
    - `test_cpu_corpus`: 3574 passed;
    - `test_corpus_goldens`: 67;
    - cost-report `--bin cost-report`: 57;
    - `test_source_formatting`: 61;
    - the device type check: clean.
- Fixes after the completeness reading:
  - The device opt cell's answer: for a variant other than `written`, every golden line is held
    by `corpus::answer_rule_order` and `corpus::variant_answer_matches`, as its cpu cell is, so an
    unordered `LIMIT` is held by its count on a line declared `golden(sort, exact)` too. A written
    cell keeps `device_answer_matches`. New unit test
    `an_unordered_limit_on_a_sorted_line_meets_with_other_rows_of_its_count`. It goes through
    `variant_answer_matches`, which was already right; the device call site has no test without
    a device and is held by the type check.
  - Run-time facts: `run_facts`, `run_logged` and `logging_hook`, as described above.
    `a_run_time_fact_lands_in_the_log_at_its_place` plants a planning fact (`order scan=2`) and a
    run-time one (`emitted node=1 rows=1`) on tpch q6 at tp1-single and reads
    `rules=none`, `emitted …`, `order …` back. It was red first with the observer at node 0: the
    hook never sees the unload's batches, and the diagnostic run showed nodes 1-5 only.
    `logging_hook` needed `B: Backend<Batch: 'a>` to box a closure generic over the backend.
  - The write-order text names three checks against the cpu's files and four calls in
    `gpu_case` (`build-test.md`, the `gpu_case` comment); `visibility.rs` says seven components.
  - `test_corpus_goldens`' `corpus_files()` reads every variant's `.cpu.txt`: 30 files, 15 before
    (3 datasets × 5 modes, now × 2 variants), held by `the_checks_read_every_variants_cpu_golden`.
    The root-rows check and the enabled-cell check read every variant's file, and the cost/cpu
    check pairs each variant's `.cost.txt` with its own `.cpu.txt`. Its last section dropped
    from `tpch tp1-single-mini.opt.cost.txt` turned it red, naming `opt`. The file was then
    restored byte for byte.
  - Rerun: `--lib` 1303 passed, 2 ignored (1301 before, 2 new); `test_cpu_corpus` 3574 passed
    (526 s); `test_corpus_goldens` 68 (67 before, 1 new); cost-report `--bin cost-report` 57;
    `test_source_formatting` 61; the device type check (`cargo check -p peacockdb-core --tests
    --features gpu`, peacockdb-ffi's cmake stood in, scratch dir deleted) had no errors and no
    warnings. The checksums of all 269 files under `testdata/goldens` are the same before and
    after.
- Counts and comments after the re-checks:
  - `build-test.md`, recounted from the source: the grand total is 10824 (Rust 8503); the cpu rung
    is 4950 (`--lib` 1305, `test_corpus_goldens` 68); "Corpus goldens, self-consistency" is 68
    and names the every-variant reading; "Corpus helper" is 17 and names its two new tests.
  - The `gpu_case` comment is down to four lines, and the `OutputHook` doc names the
    decision-log hook with the validator inside it. Both edits are comments only, so `--lib` was
    not rerun.
  - `test_source_formatting` 61.
  - The device type check again (`cargo check -p peacockdb-core --tests --features gpu`,
    peacockdb-ffi's cmake stood in, scratch dir deleted): no error, no warning.

## Final device run

- `pipeline.yml` run 48273457633 on `254d7652`: every job green but `GPU Tests (nebius-gpu)`, which
  never ran a test: the VM reached RUNNING and gave no ssh in 900 s, and was stopped (exit 1). The
  device opt cells and the tiers' added minutes wait on the host.
- 2026-12-11, run 48781365903 on `3fe550ba`, after `nebius.sh`'s keyscan fix: every job green,
  `GPU Tests (nebius-gpu)` among them, the device opt cells included (`test_gpu_corpus` 2077
  passed). The tiers' added minutes are in `build-test.md`, *Opt cells*.
