# clickbench — detail

## Run log

- 2026-12-18: `prepare_clickbench.sh --sf 1` read the 100 pinned sources on DuckDB 1.5.4. They
  hold 14,737,666,736 bytes and 99,997,497 footer rows. It wrote `hits.parquet` in 64 s:
  1,442,018,074 bytes, 82 row groups, file sha256 `9f6ca2a9…2f5a`, aggregate `84322510…2fc4`.
- 2026-12-18: `--sf 10`: 13,828,641,701 bytes, 813 row groups, aggregate `4dd7e430…d993`, in
  410 s.
- 2026-12-19: `--sf 10 --check` gave the pin again in 406 s, and a second `--sf 10` the same
  aggregate in 432 s. `--sf 1 --check` gave its pin in 39 s.
- 2026-12-19: `upload_datasets.sh` published both sets, and each remote size is its manifest's.
  `fetch-datasets.sh clickbench.sf1` with the read key then fetched the set and met its pin in 75 s.

## The tie check

On DuckDB 1.5.4 (Python), 8 threads, under the oracle's two settings, over the 43 texts of
`testdata/clickbench-queries/`. Each ordered query ran again one row wider at each cut. Each
adjacent pair of rows was compared on the whole `ORDER BY`, the tie-break keys included. Q24, Q25
and Q27 order by columns they do not select. Those columns were added to the wider run.

- sf1, 2026-12-19: all 43 ran with no error; 32 ordered queries, no tie.
- sf10, 2026-12-19, before any sf1 golden: all 43 ran with no error, in about 3 min; 32 ordered
  queries, no tie. Q20 returns 4 rows on sf10, Q42 returns 10. No text changes.
- The control, on sf1: ClickBench's texts before the tie-break keys, each compared on its first
  key alone. It found the ten queries of the spec's table, at the same rows:

  | query | tied rows |
  |---|---|
  | Q19 | 7/8 |
  | Q22 | nine pairs |
  | Q23 | 7/8 to 9/10 |
  | Q25 | 4/5, 6/7, 8/9 |
  | Q31 | 2/3 |
  | Q32, Q33 | every pair |
  | Q39, Q40, Q41 | across both cuts |

## Q43's sort key

2026-12-19, through the build image, exit 1:
`cargo run --features rust-only -p peacockdb -- --data-dir testdata/clickbench.sf1
--target-partitions 1 --query "$(cat testdata/clickbench-queries/q43.sql)"`

```
Error: this query cannot be planned: unsupported: sort key date_trunc(minute, m@0) is an expression rather than a column
```

DataFusion keeps the expression as the sort key. So Q43's plan cells are `disabled`, its cpu and
`gpu_*` cells are off, and its line is `none, none, duckdb_none` on #327. CPU: 39 of 43 lines
on.

## CPU memory

2026-12-19, this host: 12 cores, 14 GB of RAM. Each query's cpu cells ran as `test_cpu_corpus`
runs them in CI: the five modes of the query at four test threads, in the build image. The
container had an 11 GB cap and no swap (`docker run --memory 11g --memory-swap 11g`). The spec
asks for 14 GB, but the host has 14 GB in all, and about 10 GB free. The peak is the test process's
`ru_maxrss`. The run also wrote the query's cpu goldens (`PCK_UPDATE_SECTIONS=1`).

| query | peak RSS, GB | five cells, s |
|---|--:|--:|
| Q2 | 0.17 | 0.47 |
| Q3 | 0.35 | 0.82 |
| Q4 | 0.43 | 0.80 |
| Q5 | 0.53 | 2.90 |
| Q6 | 1.07 | 4.41 |
| Q8 | 0.17 | 0.46 |
| Q9 | 0.97 | 3.59 |
| Q10 | 1.63 | 5.28 |
| Q11 | 0.53 | 1.31 |
| Q12 | 0.58 | 1.50 |
| Q13 | 0.83 | 4.52 |
| Q14 | 1.05 | 6.13 |
| Q15 | 0.92 | 4.48 |
| Q16 | 0.64 | 2.99 |
| Q17 | 1.73 | 7.53 |
| Q19 | 2.34 | 16.39 |
| Q20 | 0.18 | 0.41 |
| Q21 | 2.91 | 6.39 |
| Q22 | 3.40 | 7.54 |
| Q23 | 6.72 | 22.27 |
| Q25 | 1.26 | 3.94 |
| Q26 | 0.78 | 3.13 |
| Q27 | 1.01 | 3.52 |
| Q28 | 3.89 | 8.84 |
| Q29 | 4.09 | 40.03 |
| Q30 | 0.40 | 6.63 |
| Q31 | 0.94 | 4.81 |
| Q32 | 1.15 | 6.49 |
| Q33 | 4.19 | 36.70 |
| Q34 | 4.37 | 21.51 |
| Q35 | 4.46 | 22.15 |
| Q36 | 1.33 | 4.56 |
| Q37 | 0.62 | 1.77 |
| Q38 | 0.41 | 1.02 |
| Q39 | 0.51 | 0.89 |
| Q40 | 1.12 | 5.01 |
| Q41 | 0.18 | 0.47 |
| Q42 | 0.17 | 0.46 |

Q24 at four threads was killed at the cap (SIGKILL, peak 10.92 GB). Each of its cells alone, at
one thread: `tp1-single` killed at the cap; `tp4-single` 8.83 GB; `tp4-sized` 4.82 GB;
`tp1-rowgroup` 0.37 GB; `tp4-rowgroup` 0.55 GB.
- `tp1-single` is off on #328. In CI it runs beside `tp4-single` and `tp4-sized`, at least
  13.6 GB together, so it cannot fit a 16 GB runner.
- `tp4-single` is on. The four cells without `tp1-single` were killed at the 11 GB cap. Their
  single-cell peaks sum to 14.57 GB, but that sum counts the process's base four times. So it is
  an upper bound, about 14.1 GB, and this host cannot tell whether they fit in 14 GB.
- The 25.10 leg of run 50531749087 decides it, on the 16 GB runner. Q24's four cpu cells passed
  there at four test threads, so `tp4-single` stays on. That run covers Q23's cells beside Q24's too.

## The PR comment

2026-12-19, `the_pr_comment_fits_under_the_body_cap` with ClickBench's 43 rows tabled: "49623
bytes of 65536, 15913 spare — about 60 more queries at 261 bytes a row". So ClickBench has a full
table in the comment; pbench keeps its one-line summary.

## Q1, Q7 and Q43's plan cells

Their plan goldens read `refused: unsupported: …`, a refusal by our planner, not
`refused by datafusion`. `the_registry_matches_the_goldens_in_both_directions` takes that for
`disabled`, so the three rows' plan cells are `disabled`, as tpcds q12's are. The spec's "The
queries" has them `na`.

## The full CPU run

2026-12-19, this host, `RUST_TEST_THREADS=2 scripts/build-test.sh --rust-only --run`:

| target | passed | failed | ignored |
|---|--:|--:|--:|
| `test_corpus_goldens` | 65 | 1 | 0 |
| `test_cost_model` | 3 | 0 | 0 |
| `test_cpu_corpus` | 2724 | 169 | 0 |
| `test_golden_format` | 41 | 0 | 0 |
| `--lib` | 1268 | 1 | 2 |

`test_cpu_corpus` ran in 739 s. Its 169 are the 168 `duckdb_gpu_clickbench_*` cases and
`every_enabled_device_cell_has_its_gpu_result_section_and_no_other`: each names
`goldens/clickbench.sf1/gpu-result.txt`, which the device cycle writes. `test_corpus_goldens`'s
one is `the_h100_list_is_the_lists_measured`: "clickbench q2: the tree holds no section at
tp1_single", which the first sf10 run writes. `--lib`'s one was the plan cells above; with them
`disabled`, `plan_goldens` passed 30 of 30.

With Q24's `tp4-single` back on, `test_cpu_corpus --list` gives 2895 cases. The binary holds
1211 cpu cells, 248 `duckdb_` lines, 236 `device_order_` lines, 1176 `duckdb_gpu_` cells and 24
other tests, the registry test among them. build-test.md's rule: a block header gives each
binary's `--list` total, and a row leaves out the registry test, which "Registry ↔ CSV" counts.
With the six cases on the answer check's modes ("The first sf10 run") it lists 2901.
So the header takes 2901 and "Corpus, cpu" 2900. Master gave 2455 for both, its binary's total
(1017 + 205 + 202 + 1007 + 24), so its row was one too many. `--lib` lists 1272 tests, 2 of them
ignored, and its header takes 1272. Its rows summed to one less: "Fused batches on the report
page" gave 7 of `prototypes::fuser::report`'s 8 tests, from before this change, and now gives 8.

## The dataset-matrix legs

Run 50531749087, 2026-12-19, on `dbb8eb0c`, with no `gpu-result.txt` in the tree:

| leg | "Run Rust tests" | the five new steps | bar | result |
|---|--:|--:|--:|---|
| 25.10 | 529 s | 21 s | 1031 s | `test_cpu_corpus` 2725 passed, 170 failed; `--lib` 1269 passed |
| 25.02 | not reached | — | 917 s | `test_corpus_goldens` 65 passed, 1 failed |

- The 170 are the 169 `duckdb_gpu_clickbench_*` cases and the device coverage test. Each names the
  missing `gpu-result.txt`.
- The 25.02 leg stops at `the_h100_list_is_the_lists_measured`, before "Run Rust tests".
- The 25.02 leg fetched the set from S3 and saved it to the cache. The 25.10 leg restored it.

Run 50605908956, 2026-12-20, on `1f200efa`, with the device's answers in the tree:

| leg | "Run Rust tests" | the five new steps | bar | the leg | result |
|---|--:|--:|--:|--:|---|
| 25.10 | 704 s | 17 s | 1031 s | 32.8 min | green: `test_cpu_corpus` 2895 passed, `--lib` 1269 passed |
| 25.02 | not reached | 30 s | 917 s | — | `test_corpus_goldens` 65 passed, 1 failed |

- Both legs restored the set from the cache.
- The 25.02 leg stops at `the_h100_list_is_the_lists_measured` again: that tree has no sf10 run.
- Each runner's disk is 145 GB. `df -h` after the set's check gives 93 GB free on the 25.10 leg and
  97 GB on the 25.02 leg. A job stops below 16 GB.
- The s3-datasets job says `PASS` for `clickbench-sf1` and for `clickbench-sf10`: the sizes are the
  manifest's, and the rows, columns and types are the set's.

Run 50626273449, 2026-12-20, on `9b2b75a5`, with the sf10 run in the tree. Both legs are green and
meet their bars:

| leg | "Run Rust tests" | the five new steps | bar | the leg |
|---|--:|--:|--:|--:|
| 25.02 | 600 s | 20 s | 917 s | 28.8 min |
| 25.10 | 594 s | 17 s | 1031 s | 25.9 min |

- Both legs restored the set from the cache, so the fetch and the save were skipped.
- The 25.02 leg: `test_corpus_goldens` 66 passed, `test_cpu_corpus` 2895 in 463 s, and `--lib` 1269 with
  2 ignored.

Run 50631052816, 2026-12-20, on `9f025db9`, green with `gpu-tests`. "Run Rust tests" takes 616 s on
the 25.02 leg and 489 s on the 25.10 leg, under the same bars. On the L40S:

| target | passed | failed |
|---|--:|--:|
| `peacockdb_core_gpu_lib` | 748 | 0 |
| `test_gpu_corpus`, 169 of them clickbench | 1178 | 0 |

The `gpu-tests` job takes 22 min.

## The device cycle

2026-12-20, the L40S, cuDF 25.02, the binaries of run 50531749087, `PCK_WRITE_GPU_RESULT=1`:

| target | passed | failed |
|---|--:|--:|
| `peacockdb_core_gpu_lib` | 748 | 0 |
| `test_gpu_corpus`, filtered to clickbench | 169 | 0 |

- The `test_gpu_corpus` line reads "finished in 300.58s". The bar is 10 min.
- `gpu-result.txt` has 169 sections. Every `gpu_*` cell that was on stays on.
- `test_cpu_corpus`, filtered to the device's answers and the coverage test: 170 passed. Every
  device answer meets DuckDB's.
- The spec's command, `PCK_TEST_FILTER=clickbench run-gpu.sh … run list`, is refused. `list` takes no
  filter, so the cycle ran `run filter`.

## The first sf10 run

2026-12-20, the H100, cuDF 25.02, binaries built in the build image: 33 cases at `tp1_single` and 34
at `tp4_sized`. All 67 are timed, and none failed. The VM was up for 108 min.

| mode | cases | sum of `run_us`, s | of it `load_us`, s | largest peak, GB |
|---|--:|--:|--:|--:|
| `tp1_single` | 33 | 11.8 | 10.3 | 21.3 (Q23) |
| `tp4_sized` | 34 | 224.8 | 220.4 | 8.9 (Q33) |

- The device's memory risks of the spec fit. At `tp1_single` the peaks are 8.1 GB for Q33, 0.8 GB for
  Q16 and 2.2 GB for Q17.
- Loads are 98 % of the time at `tp4_sized`, in 602 calls. #330 has the cost of a call by the
  columns it loads. The cause is open: no profile of these calls exists.
- Q24 runs at `tp4_sized` alone, because its `tp1_single` cells are off on #328. `cases.csv` takes a
  query with any mode of `H100_MODES`, so Q24 has a row and its answer is held to DuckDB's.
- The run's record, 31,700 calls in 3.3 MB, is in the `calibration` bucket.
  `testdata/calibration/records.sha256` pins it, and
  `scripts/calibration/fetch_record.sh h100-80gb-hbm3/clickbench.sf10` fetches it.
- `every_bench_device_answer_meets_duckdb` holds every mode of a row. A missing answer fails, except
  at a later `tp4_sized` of tpch and tpcds while their sf40 file holds no section at that mode. A
  `wrong` row needs one mode that differs. All 67 clickbench answers meet DuckDB's.

## Departures from the spec

- **CPU memory** was measured under an 11 GB cap, where the spec asks for 14 GB: the host has 14 GB in
  all. CI's 16 GB runner decided the one cell that the cap left open, Q24's `tp4-single`.
- **The plan cells** of Q1, Q7 and Q43 are `disabled`, where the spec has `na`. The registry test
  takes a refusal by our planner for `disabled`.
- **The device cycle** uses `run filter`, not `run list`, which takes no filter.
- **DuckDB's sf10 times** are not measured. No 128-core CPU host exists, so #329 holds them. There is
  no `duckdb-cpu128/clickbench.sf10/` tree, and the report's clickbench tables show no DuckDB time.
- **DuckDB's sf10 answers** were made on the 12-core host that ran the CPU tests, with DuckDB 1.5.4.
  It ran the 34 query texts at `threads=1` over a view of `hits.parquet`, in about 6 min.
  `duckdb_result.py --dataset clickbench --sf 10 --answers` wrote the golden from them. An answer does
  not depend on the host: the tie check finds no tie in the texts.
- **Files outside the spec's Scope** change too:
  - `scripts/env/provision-vm.sh` sends `peacock.env` before it runs `bootstrap-vm.sh`, which fetches
    clickbench.sf1 with its keys. `scripts/env/tests/laptop.py` and `test_provision.py` hold that order.
  - `cost-report/tests/test_source_formatting/ci_images.rs` lists the fetch among the commands that run
    outside the build image. Its keys come on stdin, which `build-test.sh` does not pass in CI.
  - `peacockdb-core/tests/test_cpu_corpus.rs` changes past the renames. The sf10 run is the first with
    answers at two modes, so the answer check covers each mode.
  - `peacockdb-core/tests/peacock_gpu_benchmarks.rs` and
    `scripts/exec_model/tests/optimizer/test_disassembly_corpus.py` change in a comment alone, since
    each names the datasets.
  - `llm-wiki/architecture.md` says that clickbench, like pbench, has no DuckDB cost oracle.
  - `llm-wiki/tickets/benchmarks.md` and `performance.md` gain #329 and #330, which the sf10 run
    showed. `llm-wiki/tasks/tasks.md` holds the board's line.
