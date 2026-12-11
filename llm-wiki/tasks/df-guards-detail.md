# df-guards — detail

## Routing

- Worktree `/build/peacock/tmp/q-df-guards`, branch `ENS-df-guards` from master `f2426f4d`.
- Builds and CPU tests locally, artifacts under `/build/peacock` only (`scripts/docker-build.sh
  --no-image --cache-dir /build/peacock`, or `CARGO_TARGET_DIR=/build/peacock/...` for a direct
  cargo; `~/.cargo/bin/cargo`). No verda host this round.
- GPU step: cleared later for nebius-gpu (L40S), the six lines' device answers and goldens only.

## Run log

### Round 1 (developer)

- **The six lines' faults reproduce exactly as the spec's table**, measured by
  `without_the_barrier_each_line_shows_its_fault` on DataFusion's own session (ours minus the
  barrier): 1/5, 1/5, 1/6, 0/10 rows, the union 10/10 with sorts below both joins at 1 partition
  only, `sort-below-join` 3,854 with its sort below the join at both. The union's sorts below its
  joins carry no `fetch` at 1 partition.
- **The barrier moved no committed plan golden.** tpch and tpcds plan goldens pass unchanged; the
  five pbench `.plans.txt` gain only the six new sections (`git diff --numstat`: additions, 0
  deletions). So `ProjectionPushdown` removes or merges every identity projection the barrier adds
  in the corpus, including where a select list's projection sits above it.
- **Between `EnforceSorting` and the first `ProjectionPushdown` runs `OptimizeAggregateOrder`**, not
  nothing as the spec words it; it does not touch projections.
- **The footer is read once per reader** (`parquet_nulls::read_footer`): the partitioner's
  `survivor_metadata` and `rowgroup_prune::surviving_row_groups` each read it, as each read its
  `SerializedFileReader` before. `null_counts` takes the footer's count where the thrift records
  one and a null entry where not; with no parquet leaf for the column it keeps the converter's.
- **The crafted file** is `nulls_unrecorded.parquet` (`g`, `id`, `k`), four row groups of 100,
  chunk statistics only (no page index), `k` NULL on every seventh row of groups 1 and 3 (29
  NULLs, every `g` holding one). Before the fix the engine answered 29 rows to the correlated `NOT
  IN` and 0 to `k IS NULL`, at tp1; after, 0 and 29 at tp1 and tp4.
- **`duckdb_result.py --only` writes a file of only those sections.** Regenerate the whole dataset
  (`--dataset pbench`) instead; the diff was additions only.
- **Disk.** /build had 2 GB free after the rust-only build; removed the stale
  `/build/peacock/tmp/vmspec/target-img-25.02` (13 GB, last built 2026-11-11) and this tree's
  `debug/incremental`. Builds run with `CARGO_INCREMENTAL=0` (`--pass-env`).
- **`third_party/cudf`** is not checked out in this worktree; its files were copied (no `.git`) from
  the main clone's checkout at the same commit, 43505bb9, for the `--gpu --build`.
- **GPU step, nebius-gpu (L40S).** `nebius.sh start` 2026-12-07 09:38:04 MSK, RUNNING 09:40:22;
  `run-gpu.sh ship`, then `PCK_WRITE_GPU_RESULT=1 run --detach list` 09:41:21, exited 0 at
  09:58; `pull`; `nebius.sh stop` 10:01:17 MSK, STOPPED. Green: C++ suites 67, 5, 56, 136;
  `peacock_gpu_benchmarks --skip bench_` 9; `gpu_tests::` 748; `test_gpu_corpus` 1039;
  `test_node_timing` 1. Log `~/.cache/peacock/run-gpu/q-df-guards/list-20261207T064135.441Z.log`.
- **`run-gpu.sh ship` sends only git-tracked testdata**, so the six untracked `.sql` files went to
  the VM by a tar over `nebius.sh ssh`.
- **The pulled `gpu-result.txt` were merged, not taken whole.** pbench's took its 30 new sections
  (six lines × five modes), no other section moved. The pull also rewrote tpch's (35 lines) and
  tpcds's (16 lines) with last-digit float drift in aggregates; both were put back to HEAD.
- **Disk, second time.** The local gpu-feature test binaries were deleted after `ship` staged
  them.

### Round 2 (developer)

- **DataFusion's file statistics read the missing count as zero too.** `ListingOptions` collects
  statistics, `ParquetFormat::infer_stats` sums parquet's `Some(0)` into an exact NULL count, and
  `AggregateStatistics` folds `count(k)` into the row count: 400 over the crafted file where 371
  is right, in the engine and the oracle. `planner::NullCountParquet` wraps `ParquetFormat` in
  `read_table`; its `infer_stats` makes a column's count absent where a chunk records none
  (`Footer::null_count_recorded_in_every_group`), and every other method forwards. Two
  dependencies, `async-trait` and `object_store`, because `FileFormat`'s signatures name them;
  both are DataFusion's, so the lock gains no package.
- **The engine cannot answer an unfolded global aggregate over this file at tp4.** DataFusion
  plans `AggregateExec mode=Single` over the file's one partition, the tp4 knobs split the scan
  into four lanes, and validation refuses it: #267, the same refusal `not_in.rs` pins. `sum(id)`
  is refused alike before and after the wrapper. So `count(k)` is checked in DataFusion's answer
  at tp1 and tp4 and in the engine's at tp1.
- **The upstream check's red is half the condition.** A DataFusion that stops carrying the
  `fetch` and still pushes the sort gives the device-order fault, so the barrier goes only once
  `without_the_barrier_each_line_shows_its_fault` also finds no sort below `sort-below-join`'s
  join; the test comment and the three wiki places say so. The frozen spec (`df-guards.md`,
  "Upstream checks") still words red as "the guard can go".
- **build-test.md's cpu block, counted.** Its rows summed one over its header: "Corpus, cpu"
  carried the whole `test_cpu_corpus` binary while "Registry ↔ CSV, cpu" is a case of the same
  binary (2526 + 1), and "Fused batches on the report page" said 7 of
  `prototypes::fuser::report::tests`' 8 (`duckdb_warm_times_are_summed_over_the_batch`
  uncounted), so `--lib` read one under the cases run. Both predate this task. Round 1's
  report misplaced this: the gpu block sums, its corpus row plus its registry row, and
  `test_golden_format` belongs to the harness table, not the cpu block.

### Round 3 (developer)

- **The parquet upstream check's red is half the condition too.** `StatisticsConverter` defaults
  to `missing_null_counts_as_zero: true` and DataFusion 45 keeps it, so a parquet that reads a
  missing count as `None` still hands DataFusion's file statistics a zero. A red lets
  `nulls_possible` trust parquet; `NullCountParquet` and the pruning's own counts stay until the
  crafted-file tests say otherwise. Test comment, `df-upgrade.md` and the archive entry reworded.
- **The engine's tp4 refusal of `count(k)` is pinned**, as `not_in.rs` pins #267's.

### Round 4 (developer)

- **An upstream check per NULL-count reader, over the crafted file with the guards off.**
  `datafusion_45_file_statistics_read_a_missing_null_count_as_zero`: plain
  `ParquetFormat::infer_stats` reports `Exact(0)` for `k`; red says only that the exact zero is
  gone. `NullCountParquet` goes once the count is reported absent: DataFusion 45 sums the
  converter's counts skipping nulls, so an all-null answer would read as every row NULL and fold
  `count(k)` to 0. The `count(k)` answer test decides.
  `parquet_54_statistics_converter_reads_a_missing_null_count_as_zero`: the converter DataFusion's
  pruning builds reads group 1's `k` as 0; red retires the pruning's own counts. Read through
  `NullCountParquet`, the first went red (`Absent`). The second cannot be shown red here:
  parquet 54.2.1's `from_thrift` already makes the count `Some(0)`, so the converter's
  `missing_null_counts_as_zero` never acts, and turning it off left the test green. It goes red
  only once both the decoding and that default change, which is the condition it guards.
- **The barrier's `Right` case.** `(SELECT d_k, d_name FROM dim WHERE d_id % 40 = 1) d RIGHT JOIN
  fact ON d_k = f_k ORDER BY f_id LIMIT 10` plans a `Right` hash join on DataFusion 45, CollectLeft
  at one partition and Partitioned at four, with `TopK(fetch=10)` below it without the barrier and
  none with it. It answers 10 rows either way: `Right` keeps every probe row, so only the device's
  order is at stake. With the barrier unregistered the test went red at one partition.
- **#267's refusal is its own `bug_` test**,
  `bug_an_unfolded_count_over_a_scan_split_into_lanes_is_refused_at_tp4`, and #267's ticket names
  it.
- **The final tree, run whole** (`scripts/build-test.sh --rust-only --build --run`): `--lib` 1269
  passed and 2 ignored, `test_cpu_corpus` 2527, `test_corpus_goldens` 66, `test_cost_model` 3,
  `test_golden_format` 41; cost-report 49 and 61; the prototype's plan checks (`test_engine_plan`
  9, `test_engine_expr` 7, `test_engine_ir` 21, `test_engine_corpus` 1, `test_disassembly_corpus`
  2, `test_cardinality_modes` 2). No golden moved with `NullCountParquet` in `read_table`: the
  goldens' diff is still the six lines' pbench sections, 18 files, additions only.

## Final device run

- 2026-12-07 19:44Z, `pipeline.yml` run 47902700625 on `0c43b5b1`: every job green but `GPU Tests
  (nebius-gpu)`, which never ran a test: the VM reached RUNNING and gave no ssh in 900 s, and was
  stopped (exit 1).
- 2026-12-07 21:08Z, run 47919458675, same commit: the same, ssh absent from 21:20 to 21:36Z.
- The PR's own CI is green.
- The cause was `nebius.sh`'s, not the VM's: the runner's newer `ssh-keyscan` prints the server's
  banner as a `# <ip>:22 SSH-2.0-…` line on stdout ahead of the key, and `trust_current_key` stored
  that line as the host key, so every ssh after it failed host-key verification until the 900 s
  ran out. It skips `#` lines now; `test_a_keyscan_banner_ahead_of_the_key_is_not_stored_as_the_key`.
- 2026-12-11, run 48770871864 on `f0c79cf0`, after the keyscan fix: every job green, `GPU Tests
  (nebius-gpu)` among them.
