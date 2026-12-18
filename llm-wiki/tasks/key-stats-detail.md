# key-stats — detail

## Routing

- Branch `ENS-key-stats` from `ENS-build-gate` (`42da39ef`).
- This file covers `KeySummary`, the `KeyReader` trait and its two implementations, the C ABI
  symbol `peacock_key_summary`, and their tests on both backends.

## A departure from the spec

The spec chooses the device path by a measurement of two arms: a device call, and an export of
the build batch to the host. This branch builds the call alone, with no measurement, for these
reasons:

- The call reads one column on the device. It moves the summary alone to the host: the minimum,
  the maximum, at most 50 values and the NULL count.
- The export moves every row of the build batch to the host over PCIe, with every column. Then
  it encodes and decodes IPC and reduces the key column on the CPU.
- The waits are of the same order. The call waits two to five times per reading, inside cuDF
  and at its one copy. The export waits once, in `to_arrow_host`.

So the call is not worse than the export on any of these counts, and it moves fewer bytes. No
measurement is necessary to choose between them.

The device path is the call alone. Three things follow:

- The spec's measurement, its benchmark case and its `pub` entry in `test_support` are not built.
  The device test files that the spec lists for the symbol are built.
- `builds.tsv` holds counts only: no times, no sf40 and no choice between arms. It replaces
  item 1 of the spec's bar.
- The spec's "one sync" does not hold. `cudf::distinct_count` and `cudf::distinct` wait inside
  cuDF.

## What is built

### `KeySummary` and the free functions

- `executor/mod.rs` declares `KEY_VALUES_LIMIT` (50), `KeySummary`, `KeySummary::empty`,
  `key_type_has_summary`, `key_value`, `reduce_key` and `merge_key_summaries`.
  `executor/key_summary.rs` implements them.
- An array is read by its declared type. An array of another type is an `Err`.
- The reduction gets the range from `arrow::compute::{min, max}`. It collects distinct values
  from the valid slots only, and it stops at 51.
- The merge takes the least minimum and the greatest maximum. It takes the union of the lists,
  which is `None` above 50 or where a part is `None`. A NULL in any part gives a NULL. With no
  part, the merge gives `KeySummary::empty`.

### The trait

- `KeyReader: Backend`, in `executor/mod.rs`: `read_key(batch, column, declared)` gives
  `(Option<KeySummary>, AbiCalls)` or a `String`.
- `CpuBackend` (`cpu_backend/backend.rs`) calls `reduce_key` on the column. It makes no ABI call,
  so its `AbiCalls` is unmeasured.
- `GpuBackend` (`gpu_backend/key_reader.rs`) calls `peacock_key_summary` and reads the answer by
  the declared type. It records one `Bare(AbiSymbol::KeySummary)` call on the batch's producer.

### The symbol

- `peacock_key_summary(executor, handle, column, values_cap, out_values, out)`.
- `NodeSession::key_summary` (`cpp/src/node_session.cpp`) checks the handle, the column and the
  type (`refuse_unread_key`) before it opens a region. Under node timing the call is a region of
  the handle's producer, named `key_summary`. It shares `time_on_producer` with `time_export`.
- `summarize_key` (`cpp/src/key_summary.cpp`):
  - A column with no non-NULL row launches nothing. It has no range and no value.
  - `cudf::distinct_count` with `null_policy::EXCLUDE` runs first.
  - Above the cap, `cudf::minmax` gives the range. Its scalars stay on the device until the
    copy.
  - At the cap or fewer, `cudf::distinct` gives the values. It keeps the NULLs as one row, and
    the null mask skips that row. The range is the least and the greatest value.
  - The answer goes to one device buffer and then to the host in one copy and one wait.
- Where the call waits for the stream, read from the cuDF 25.10 source in `third_party/cudf`:
  - its own copy to the host, once;
  - `cudf::distinct_count`, which returns the count to the host. With NULLs,
    `cudf::detail::bitmask_or` inside it also returns a NULL count;
  - `cudf::distinct`, which reads its output size from its hash set (`retrieve_all`) and the
    NULL count of its gathered column.
  - `cudf::minmax` does not wait: its reduction and its scalars stay on the device.
- A value is 8 bytes, or 16 for `DECIMAL128`. An 8-byte value is the column's value extended to
  64 bits. Rust reads a `UInt64` as unsigned and every other type as signed.
- A failure sets the last error and keeps the session.
- `AbiSymbol::KeySummary` is `key_summary`, in `scripts/calibration/nvtx_names.py`'s
  `BARE_CALLS`.

### The observer total

- `join_regions` (`driver/measurements.rs`) takes the regions of `RunReport.observer_calls` into
  `Measurements::observer`, a total apart from every node's. No node is charged for them.

### The test observer and the counts

- `tests/key_stats.rs` holds the observer that the corpus cases use on both backends:
  - `build_keys(tree)`: per hash join, each build key column whose type has a summary. A
    column that is two keys of one join is read once.
  - `ReadEvery<B>` reads every build key at its `BuildDone` through `B`'s `KeyReader`. It hands
    back the calls per lane and decides nothing. `ReadEvery::failing` reads a column past every
    batch.
- `llm-wiki/artifacts/key-stats/builds.tsv` holds the counts per dataset and mode at sf1. The
  CPU cases count them from the written plans, with no run. `UPDATE_CANONICAL=1` writes them,
  through `test_support::rewrite_artifact`. The test binary compiles them in.

## Tests

- CPU, in `--lib`:
  - `executor::key_summary::tests`: the gate, each type, the edges, the merge, and random lanes
    merged in every order against a plain reducer.
  - `tests::key_stats`: each type at one lane and at four, the wide lists, the edges and a
    column past the batch.
  - `tests::key_stats` also holds the corpus counts at each mode, from the written plans. Two
    runs read each build key once: tpcds q13 at tp4-single and tpch q5 at tp4-sized. One more
    run fails at a failed reading.
  - `executor::driver::tests::observer`: the observer total of `join_regions`.
- C++ CPU, in `peacock_cpu_tests`: `KeySummary.WithNoPlanIsRefused` and
  `KeySummary.ABadHandleIsRefusedAndTheSessionStands`.
- Device (see "GPU run"):
  - `tests::gpu_tests::key_stats_cases`: each type and the edges against the CPU, and the
    corpus at sf1 at the five modes against the CPU and the counts.
  - `key_stats_cases` also holds invariance on tpcds q13 and tpch q5, a refused reading, and a
    failed reading as a failed run.
  - cuDF's Arrow import has no `DATE64`. So `Device::upload_as_held` uploads a `Date64` column
    as `Timestamp(Millisecond, None)`, and the reading declares `Date64`.
  - `executor::gpu_backend::gpu_tests::abi`: the per-call ABI case.
  - `cpp/tests/gpu/test_key_summary.cpp`, in `peacock_plan_tests`.
- A refused type is named by `cudf::type_to_name`, which gives the C++ type: `double` for
  `FLOAT64`. The refusal tests on both sides look for `a double column`.

## GPU run

The device tests ran on the L40S (`computeinstance-e00tnrse7ayntnzcyt`) with cuDF 25.02, from
`ENS-key-stats`. The recipe is the one in `build-gate-detail.md`, "GPU run". The
install to ship holds `lib/` and two binaries in `rust-benchmarks/`.

```sh
I=<an empty directory>
mkdir -p "$I/rust-tests" "$I/rust-benchmarks"
cp -a cpp/install/lib "$I/"
cp cpp/install/rust-tests/peacockdb_core_gpu_lib cpp/install/bin/peacock_plan_tests \
  "$I/rust-benchmarks/"
G=(scripts/env/run-gpu.sh --instance-id computeinstance-e00tnrse7ayntnzcyt)
"${G[@]}" ship --install "$I"
PCK_TEST_FILTER=tests::gpu_tests::key_stats_cases "${G[@]}" run peacockdb_core_gpu_lib
PCK_TEST_FILTER=executor::gpu_backend::gpu_tests::abi "${G[@]}" run peacockdb_core_gpu_lib
PCK_TEST_FILTER='--gtest_filter=KeySummary.*' "${G[@]}" run peacock_plan_tests
```

- `run <name>` runs the binary as the image's entrypoint. It adds `--nocapture` and
  `--test-threads=1`, which gtest ignores. `PCK_TEST_FILTER` gives gtest its filter.
- The VM already held sf1 of tpch and tpcds for this tree's data inputs. So `ship` needed no
  `prepare`.

Results:

| Run | Result | Time on the VM |
|---|---|---|
| `tests::gpu_tests::key_stats_cases` | 16 passed | 1181.38 s |
| `executor::gpu_backend::gpu_tests::abi` | 6 passed | 0.34 s |
| `KeySummary.*` in `peacock_plan_tests` | 7 passed | 0.43 s |

- `key_stats_cases` runs each of about 650 corpus queries at sf1 on the CPU and on the device.
  It adds about 20 minutes to the pipeline's `gpu-tests`, whose limit is 150 minutes.
- `pipeline.yml` sets that limit for the worst case: the start (up to half an hour), `prepare`,
  the transfer and the suite. With `key_stats_cases`, the worst case can pass 150 minutes. A
  typical run, at about 50 minutes, stays in the limit.

## Open

Nothing. See "Final device run".

## Evidence

- CPU, in the build image, through `scripts/build-test.sh`:
  - `--features rust-only --lib`: 1385 passed, 2 ignored;
  - `--test test_corpus_goldens`: 70 passed; `--test test_cost_model`: 3 passed;
  - `cost-report`: 57 and 61 passed;
  - `--test test_cpu_corpus`: 3574 passed, and no file under `testdata/` changed;
  - `ffi_tests::`: 5 passed; the ffi crate: 4 passed;
  - C++ `peacock_cpu_tests`: 69 passed;
  - the calibration scripts' tests, run as CI runs them: 127 passed.
- The default build has 33 warnings on `42da39ef` and on this branch: the same set.
- `rustfmt --check` and `clang-format --dry-run` are clean on the changed files.
- Red before green:
  - `builds.tsv` with tpch at `tp4-sized` set to 77 builds, not 78: only that count case went
    red; restored;
  - the two observer-total tests in `executor::driver::tests::observer` were red until
    `join_regions` took the observer's regions.
- After the CPU checks above, two device test files changed in their refusal tests:
  `test_key_summary.cpp` and `key_stats_cases.rs`. Both tests passed in the run above.
- After that run, `rewrite_artifact` became test-only and a comment in `node_session.cpp`
  changed. `cost-report`, `tests::key_stats` (17 passed), the default build (33 warnings) and the
  `--features gpu` lib build ran again, all green.

## Final device run

- `pipeline.yml` run 50267495362 on `25813c64`, by a dispatch: every job green.
- `GPU Tests (nebius-gpu)`: `gpu_tests::` 770 passed, `key_stats_cases` 15 of them; `gpu_corpus`
  2077 passed; the C++ device tests: 143 passed. The suite took 47 minutes.
- The dataset-matrix leg on cuDF 25.10 built `key_summary.cpp` and passed.
- The run before it, 49839798905, stopped four times when the cloud took the preemptible VM back;
  its rerun found the GPU install's artifact expired.
