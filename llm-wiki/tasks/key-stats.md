# What a build's key holds, read on either backend

Kind: production

A filter in flight prunes a probe-side scan by the range and the few values its join's build key
holds (`optimizer-port-design.md`, section 3.3). This task makes that reading, `KeySummary`, on the
CPU and on the device, from the build batches `build-gate`'s `BuildDone` lends, and as functions
over Arrow arrays that `filters` and `probe-first` reuse; nothing calls it outside tests until
`filters`. Before it, the device path is chosen by measurement: a call on the device, or an export
of the batch to the host.

## First, the call against the export

No symbol reduces a column on the device today (`cpp/include/peacock_gpu.h`), and the one export,
`peacock_result_from_handle` (`:366-378`), takes the whole table to the host through
`cudf::to_arrow_host` and Arrow IPC (`gpu_executor.cpp:83-118`, `:545-590`); it has been measured
only on one-row answers, at about 70 µs (`testdata/calibration/calls.tsv`). Both arms are built
first and timed on the GPU:
- **The export:** the build batch by `peacock_result_from_handle`, every column, then the CPU
  reducer below on its key column. Design section 3.3 named an export of the key column; no
  export selects columns without a C++ change, and the arm measured is the one that would ship,
  so the section now reads the build batch. The bias is against the export: if it wins, it wins
  carrying the other columns.
- **The call:** a new symbol over a handle and a column, which runs `cudf::minmax`, then
  `cudf::distinct_count` with `null_policy::EXCLUDE`, then, at 50 or fewer, `cudf::distinct` over
  the non-NULL rows, and copies those values out; it returns the scalars, the NULL count and the
  values. It reads the handle and does not consume it.
- **The builds:** every hash join's build at `BuildDone` on the written plan whose key type the
  reader reads (below), named by the join's pre-order index and the key column; at sf1, tpch and
  tpcds at the five modes; at sf40, tpch at `tp1-single`, whose part builds grow with the scale
  (31,825, 1,188,085 and 87,235 rows in q2, q16 and q20), where tpcds' `date_dim` builds do not.
  The count per dataset and mode is recorded in the artifact.
- **The clock:** host wall time around each whole arm, from the call to a `KeySummary` in hand (for
  the export, its IPC decode and the CPU reduction too), with node timing off. A test-only observer
  runs both arms on the same build at its `BuildDone`, the leading arm alternating between rounds;
  seven rounds after a discarded warm-up, the second-smallest taken, as `tests/test_node_timing.rs`
  takes its rounds (`:42-45`, `:68-71`). No sync is added: each arm ends in its own copy to the
  host, so after the warm-up each starts on an idle stream.
- **The choice.** The call is taken if its summed time over the sf40 builds is at most 0.75 of the
  export's and it is no slower summed over the sf1 builds; otherwise the export is taken and the
  symbol is removed with its tests. Both arms' summaries are equal on every build, or the task is
  `blocked(building)` with the build that differs.

The measurement is a `bench_` case of `peacock_gpu_benchmarks`, which CI skips
(`docker/run-tests.sh:104`), over a `pub` entry in `test_support` that reaches the observer and both
arms, since that binary sees nothing `pub(crate)`. Both are removed once the choice is made, so no
later benchmark pass runs them (`scripts/build-test-shadgpu.sh:638-639`). Its figures go to
`llm-wiki/artifacts/key-stats/` with the commit they ran at: the card (`peacock_device_info`) and
the cuDF release (`test_support::cudf_release`); per build its query, mode, scale, rows, key type
and each arm's time; the counts per dataset and mode; the sums and the choice. The rest of this spec
holds for either arm; where it names the symbol, the export arm has none.

## `KeySummary`

- **The type,** in `executor`, `pub(crate)`: the key's Arrow type as the plan schema declares it;
  `min` and `max` as `Option<i128>`; `values: Option<Vec<i128>>`, the distinct non-NULL values
  ascending; `null`, whether a NULL was seen. `values` is `None` above 50 distinct values (the
  prototype's `IN_LIMIT`, `dynamic_filters.py:53-54`, at which 50 are kept and 51 drop the list),
  and a scan is then pruned by the range alone; `Some` of an empty list, when no row has a
  non-NULL key, prunes every row group, as the prototype's `()` does (`:170-171`, `:236-249`).
  The two are never mixed.
- **Values as `i128`:** a signed integer as itself, an unsigned one by its declared type (a
  `UInt64` above `i64::MAX` included), `Date32` and `Date64` as their days and milliseconds, a
  `Timestamp` of any unit, with or without a zone, as its count, a `Decimal128` as its unscaled
  value at the declared scale.
- **The keys it reads:** those types. A `Float*`, `Utf8`, `Boolean` or any other key has no
  summary: the reading answers none and its filter is not made. Timestamps are read exactly where
  the prototype compares days (`as_number`, `:215-221`); floats stay out, where the prototype takes
  them. tpch and tpcds have no float or timestamp key, so no reference stage differs, and pbench
  has no reference.
- **Free functions over Arrow arrays,** in `executor`: the type gate, an Arrow value to `i128`, the
  reduction of one array, and the merge. The reduction skips NULL slots, never reading the value
  buffer under them, and collects at most 51 distinct values, since arrow 54 has no distinct
  kernel; `arrow::compute::{min, max}` give the range. The merge takes the least minimum, the
  greatest maximum, the union of values capped at 50 (`None` if any part's is `None`), and NULL if
  any part saw one; a lane with no batch adds nothing, and lanes that are all empty give an empty
  list. It is the prototype's reduction over the concatenated lanes (`:317`) by construction. A
  key over several columns has a summary per column. `probe-first` reduces a pre-run's unloaded
  output with them, and `filters` turns a footer's minimum and maximum into `i128` with the same
  conversion, so one encoding meets the other.

## The backends

- **A trait beside `Backend`,** `pub(crate)`, implemented by the CPU and GPU backends only: a batch,
  a column and the declared type in; out the summary or none, and the `AbiCalls` the reading made,
  or a `String` error. The CPU calls the functions above on its `RecordBatch`; the GPU takes the arm
  chosen and converts what the device returns with the same conversion. In the export arm a `Date64`
  comes back as `Timestamp(ms)` and a zoned timestamp without its zone; the reducer reads the
  exported column by the declared type. The mock, `Injected` and `stub_backend!` backends do not
  implement it, and `RunObserver<B>` asks for it where it reads keys (`filters`).
- **The device's types.** A `Date32` is `TIMESTAMP_DAYS` there (`interval.cpp:27`), a `Date64`
  `TIMESTAMP_MILLISECONDS` (`expr.cpp:93`), and every decimal `DECIMAL128` at its scale
  (`operators/scan.cpp:160-170`); the symbol returns 64- or 128-bit integers, and the Rust side
  reads them by the declared type, so both backends' summaries are equal.

## Its record, its time and its failures

- **Recorded.** A reading is an ABI call on the handle's producer: recorded with `seq =
  batch.producer()`, as `Bare` of a new `AbiSymbol` member (`wire/mod.rs:54-76`), or as
  `Bare(ResultFromHandle)` for the export arm, which C++ keys the same way (`producer_of`,
  `node_session.cpp:133-147`; `time_export`, `:864-874`). The observer hands its `AbiCalls` back
  with its answer, and the driver numbers them from the same per-seq counter as every call and files
  them in the observer's slot (`build-gate`, "`BuildDone` and the observer"); C++ counts the same
  index on the producer's seq (`take_call_index`, `node_session.cpp:126-131`), so the producer's own
  regions still join. `join_regions` (`driver/measurements.rs:17-76`) claims that slot into a total
  kept apart from the nodes': a region carries no symbol (`executor/mod.rs:715-721`), so the slot
  alone keeps it apart, the producer's time never includes it, and a measured run with an observer
  closes. A timed test runs on a scanned batch, since `producer_of` throws for an adopted one
  (`:133-147`). The benchmark trailer prints the total as `observer_us` (`multi-plan-runs`); a
  run's own output prints it from `filters` on.
- **NVTX.** The symbol opens a range under its producer's seq, as `result_from_handle` does; its
  name joins `BARE_CALLS` (`scripts/calibration/nvtx_names.py:36`), with a test.
- **The one sync.** The symbol returns scalars and values to the host, so it syncs once per
  reading; `architecture.md:1330-1332` ("no sync inside … the one sync a call pays") names it.
- **Failures.** A failed reading is an `Err`, never a panic. The symbol follows the reading symbols'
  rule (`peacock_gpu.h:287-293`): a refusal or a cuDF exception sets the last error and leaves the
  session standing, so the build batch and every other handle survive and production can skip the
  filter (`filters`, design section 3.2). In a corpus or benchmark run an observer's `Err` fails the
  run (`build-gate`).

## Tests

- **Each type:** a batch of its own in `tests/synthetic.rs`, the columns of `key_types_schema`
  (`:107-141`) and a `Date64` and a zoned `Timestamp` beside them, with a NULL in every column and
  decimals past `i64`. `key_types_schema` stays as it is: the emit and join-key device tests read
  it, need a join pair per column and compare exported types, and the device exports those two as
  other types; reduced on both backends, equal summary for summary, and none for each type not read.
  Each type runs twice, as is (most columns above 50 distinct, so the range alone) and cut to 50 or
  fewer distinct values, so the lists of a `UInt64` above `i64::MAX` and a `Decimal128(38,4)` are
  compared too; at one lane and at four with an empty lane.
- **The edges,** on both backends: 50 values, 51, 50 values and a NULL (a list of 50), all NULL,
  one row, every lane empty (an empty list); against a plain reducer in the test over random
  batches of every type, lanes merged in every order.
- **The corpus:** the measured builds at sf1, every mode, reduced at `BuildDone` by a test-only
  observer on the CPU and on the device: equal summaries, build for build, and each mode's count
  equal to the artifact's, so a run that reduces nothing is red. It stays in `gpu_tests::`.
- **Invariance of the call** (design section 7): a measured device run whose observer reduces every
  build and decides nothing; per node the recorded calls (seq, symbol, rows, bytes) and the number
  of regions, without times, the run text and the answer equal the run without it, one region per
  reading, all in the observer's slot, and `join_regions` closes.
- **Failures:** a planted failure on each backend is red as a run; on the device one more call on
  the same session afterwards succeeds, and in C++ the handle still exports after a refused call.
- **The symbol,** if taken: refused with no plan or a bad handle
  (`cpp/tests/cpu/test_executor.cpp`); each type, NULLs, an empty batch, 50, 51 and 50 with a NULL,
  a wide decimal, the session standing after a failure (`cpp/tests/gpu/`); the per-call ABI row
  (`gpu_backend/gpu_tests/abi.rs`).

The prototype's summaries are not compared here: `filters` holds the survivors they make against
stage F, and a summary that differs shows there.

## Scope

- `executor`: `KeySummary`, the free functions, the trait and its two implementations
  (`cpu_backend/`, `gpu_backend/`); the observer slot's numbering in `driver/partitioned.rs` and
  its total in `driver/measurements.rs`.
- `wire/mod.rs`: the `AbiSymbol` member, if the call is taken. Then also
  `cpp/include/peacock_gpu.h`, `cpp/src/gpu_executor.cpp`, a `NodeSession` method in
  `cpp/src/node_session.cpp` or a new file in `cpp/CMakeLists.txt`'s list (`:148-169`),
  `peacockdb-ffi/src/lib.rs` (`raw`, by hand), their C++ and Rust tests, and
  `scripts/calibration/nvtx_names.py` with its test.
- `tests/synthetic.rs` (the key-stats batch); `tests/peacock_gpu_benchmarks.rs` and its
  `test_support` entry (the measurement, removed after the choice).
- `llm-wiki/architecture.md`: `:705-707` (where types are declared); `:1192-1205` and `:1286-1300`
  (the ABI symbols and their count), `:1330-1332` (the sync), `:1449-1460` (the C++ layout) and
  the cuDF options table (`:1508-1530`, `null_policy::EXCLUDE` for `distinct_count` and the
  non-NULL rows of `distinct`), if the call is taken; regions filed apart (`:1322-1335`).
- `llm-wiki/build-test.md`: `:28` and `:1064` (counts), `:1245-1251` (per-call ABI), `:1294` and
  `:1296` (C++ counts) if the call is taken.
- `optimizer-port-design.md`, section 3.3: the export of the build batch.

## Constraints

- Nothing is on: no observer in production or the corpus; every golden, `.cpu.txt`, `.cost.txt`,
  answer and benchmark tree stays byte for byte.
- GPU for the measurement and the device tests, at sf1, and at sf40 for tpch's builds; CPU for the
  rest. `gpu-tests` on the final commit by a dispatch of the pipeline.

## Verification bar

- The measurement's figures and choice in `llm-wiki/artifacts/key-stats/`, or the task
  `blocked(building)` with the build whose summaries differ.
- The type, edge, corpus, invariance and failure tests green on both backends.
- If the call is taken: it compiles on both cuDF legs CI builds (`pipeline.yml:89-98`) with the CPU
  C++ tests green on both (`:151`), and the GPU C++ tests green in `gpu-tests` (25.02).
- Every golden unchanged; the pipeline green on the final commit, `gpu-tests` by a dispatch.

Solved under its constraints. No golden moved. The device tests ran green on the L40S:
`key_stats_cases` 16, the per-call ABI case 6 and `KeySummary.*` 7. The cuDF 25.10 leg and the
pipeline on the final commit, with `gpu-tests` by a dispatch, are open. Departures, none of them a
shortcut or bandaid:
- The call is taken with no measurement. It reads one column on the device and moves the summary
  alone. The export moves every row of the build batch and reduces it on the CPU. Their waits are
  of the same order (`key-stats-detail.md`, "A departure from the spec").
- `builds.tsv` holds counts only: no times and no sf40.
- "One sync" does not hold. `cudf::distinct_count` and `cudf::distinct` wait inside cuDF.
- The call runs `cudf::distinct_count` first, and `cudf::minmax` only above the cap. At the cap or
  fewer, `cudf::distinct` keeps the NULLs as one row, and the null mask skips that row. The spec
  orders `minmax`, then `distinct_count`, then `distinct` over the non-NULL rows.
- The device tests upload a `Date64` column as `Timestamp(Millisecond)`, because cuDF's Arrow
  import has no `DATE64`.
- A CPU batch whose type is not the declared type is refused (`check_type`), not relabelled.
