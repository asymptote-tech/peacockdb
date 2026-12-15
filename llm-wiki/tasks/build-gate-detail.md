# build-gate — detail

## Routing

- Branch `ENS-build-gate` from `ENS-opt-identity` (`254d7652`).
- This file covers every section of the spec.
- CPU: builds and tests through `scripts/build-test.sh`, `CARGO_BUILD_JOBS=4`.
- GPU: the five device cases `tests::gpu_tests::prune_cases`, on the L40S, by the commands in
  "GPU run" below. The first step's device run and the observer cases' run are green, and
  `llm-wiki/artifacts/build-gate/first-step.md` records both.

## What is built

### The first step

- **`executors_for`** takes the lane mapping, `groups: &[Vec<u32>]`, after `lane`, on every
  backend: CPU, GPU, the mock, `Injected`, `stub_backend!`. The driver keeps
  `mappings: Vec<Cow<RowGroupMapping>>`, per node per lane, borrowed from each load's
  `partition_groups` and owned once pruned, and hands `LaneSite.groups` to the lane's build.
  Cross-lane builds and forwarders pass `&[]`. `CpuSource::new` and `GpuSource::new` read
  `groups` instead of `node.partition_groups[lane]`.
- `mapping::lane_groups` gives the lane's entry of the mapping. A load lane that the mapping
  does not have is refused as `RunError::Backend`: "lane N of a scan the partitioner mapped
  into M lanes", the message the backends gave before. Every other node gets `&[]`.
- `plan::RowGroupMapping` is `Vec<Vec<Vec<u32>>>`: per lane, per batch, the row groups the batch
  reads. The new code uses it: `RunReport.executed_groups`, the driver's mappings and
  `batch_shape`. `partition_groups` keeps its own declaration. `RunNode` and `BenchNode` keep
  `Vec<Vec<Vec<u32>>>`: a `pub` field of `test_support` names no engine type
  (`no_test_support_signature_names_a_component_type`).
- **The row groups beside each scan call.** `AbiCalls` holds a `Journal { calls, row_groups }`:
  `record_scan(call, groups)` files the scan's groups beside its `AbiCall`, which stays `Copy`.
  Every other `record` files `None`. `AbiCalls::row_groups()` reads them, `None` when
  unmeasured. Only `GpuSource::read_next` calls `record_scan`, and only under node timing.
- The test-only swap entry is deleted. The cases run on the observer (below).

### The build gate

- `executor/driver/partitioned/builds.rs`: `build_gate_is_open(join)` is true when every lane
  that awaits its build has a batch or a done flag in `BUILD_SLOT`.
- `run_lane_scoped` reads the gate once per step, before the loop over lanes. A lane that awaits
  its build does not step while the gate is closed. When the gate is open and a lane has not set
  its build, `deliver_build_done` runs first. It does nothing for a join whose event has
  fired, so the event comes once per join.
- `lane_ready` reads the gate for a join lane that awaits its build. `refresh` re-checks every
  lane of a reader, so no counter is added.

### `BuildDone` and the observer

- `executor/mod.rs`: `BuildLane`, `StopPoint`, `BuildDone`, `ObserverDecision`, `ObserverAnswer`,
  `ObserverCalls`,
  `RunObserver`, `ObserverCounts`. `run_observed(root, ctx, budget, hook, observer)` is the entry
  beside `run_with_hook`, which calls it with no observer. Production and the corpus pass none.
- `BuildDone` carries each lane's batch, borrowed from the build slot by `OutQueue::peek`, and
  its rows; every load of the probe region; and `stop_point`.
- `StopPoint` is read off the driver's record of calls:
  - `builds`: the joins whose event has fired and that have called nothing but `SetBuild`;
  - `covered`: those joins and their build subtrees;
  - `elsewhere`: whether a node outside `covered` has made a call.
- `ObserverAnswer.calls` has one `AbiCalls` per lane of the event, as `BuildDone.lanes`, or
  none. Calls for another lane count are refused as `RunError::Protocol`, naming the join.
- The observer's calls are numbered through the per-seq counter that numbers every call
  (`number_calls`). `RunReport.observer_calls` keeps one `ObserverCalls { join, lanes }` per
  event.
- An `Err` from the observer fails the run as `RunError::CallFailed`, naming the join.
- A debug assertion holds that no load of the probe region has started at the event.

### The override

- `executor/driver/partitioned/mapping.rs`: `apply` keeps, per load, the planned row groups
  that every decision keeps, and cuts them with `plan::batch_shape`. `prunable` refuses, as
  `RunError::Protocol`:
  - a node that is not a load;
  - a load with more than one reader;
  - a load outside the join's probe region;
  - a `Right`, `Full` or `RightAnti` join;
  - a nested loop join or a cross join: no build key, so no key range applies, and a cross
    join with a non-empty build keeps every probe row;
  - NULL-equal keys;
  - a row group outside the load's planned mapping.
- `plan/partition.rs` (from `planner/translator/scan_mapping/partition.rs`) holds `partition`
  and `batch_shape(planned, survivors, batching, kept)`:
  - `Off` and `PerRowGroup`: `partition` over the survivors, at the planned lane count;
  - `Sized`: each planned batch less its dropped groups, an emptied batch dropped;
  - no survivor: the planned lane count, every lane empty;
  - a kept group that is not a survivor: `PlanError::Invalid`, naming the group.
- `GpuLoadParquet` carries its `Batching`. Every constructor passes it: the translator, `rebuild`,
  the fuser, and the tests. `tests/rebuild.rs` makes its first fixture `Sized`, so
  `fields_with_one_value` sees `Batching` vary.

### The executed mapping

- `RunReport.executed_groups`: per node, `Some(mapping)` only where it differs from the plan.
  `RunReport.observed`: the counts. Both are filled in `answers.rs`.
- Run text (`run_text.rs`) and benchmark text (`bench_text.rs`) print ` executed_groups=[[[…]]]`
  at the end of the load's figure line. The node line keeps `partition_groups`.
- The readers:
  - `parse_run_section` (`golden_text.rs`), `benchmark_tree.rs` and `prototypes/fuser/section.rs`
    read the key into `RunNode.executed_groups` and `BenchNode.executed_groups`, through
    `nested_groups`, a three-level reader beside `nested_numbers`;
  - `test_corpus_goldens`'s loader check (`loaders_line_up`) reads the lane batch counts of
    `executed_groups` where the line has one;
  - `load_bytes` (`benchmark_trailer.rs`) reads `executed_groups` and
    `GpuLoadParquet::compressed_bytes_read(mapping)`;
  - `scripts/calibration/nsys_calls.py --trees-dir`: a declared call whose node emitted no batch
    in the device's committed tree is exempt from "declared but never driven". The recipes and
    the tree are matched by post-order position, node name against node name.
- `test_support/corpus.rs`: `observed_nothing(report)` refuses a report whose
  `ObserverCounts` are not zero. Every CPU corpus run calls it. The device corpus does not.

### The prune cases

- `src/tests/prune.rs` holds `PruneCase`, `prepare` and the `PruneAt` observer. q13 prunes
  `store_sales` on `ss_sold_date_sk`, and q85 prunes `web_sales` on `ws_sold_date_sk`. The
  observer prunes the load at its join's `BuildDone` to the row groups the build keys can reach. `prepare` takes the build
  key's minimum and maximum from the written plan's CPU run, with an output hook on the join's
  build child. The kept groups are those that `surviving_row_groups` keeps for
  `SELECT key FROM table WHERE key >= min AND key <= max`. The executed mapping is
  `plan::batch_shape` over them.
- The cases, on the CPU (`tests::end_to_end::prune`) and on the device
  (`tests::gpu_tests::prune_cases`):

  | case | planned | executed |
  |---|---|---|
  | q13 `tp1-single` | `[[[0..23]]]`, 24 groups | `[[[13,14,15,16,17]]]` |
  | q13 `tp4-single` | `[[[0..5]],[[6..11]],[[12..17]],[[18..23]]]` | `[[[13]],[[14]],[[15]],[[16,17]]]` |
  | q85 `tp1-single` | `[[[0,1,2,3,4,5]]]` | `[[[2,3]]]` |
  | q85 `tp4-single` | `[[[0]],[[1,2]],[[3]],[[4,5]]]` | `[[[2]],[[3]],[],[]]` |
  | q13 `tp4-sized` | as q13 `tp4-single`, one batch per lane | `[[],[],[[13,14,15,16,17]],[]]` |

- The CPU cases check:
  - the report's executed mapping;
  - the load's batch rows against the executed groups' rows;
  - the bytes read: the pruned run's `load_bytes` plus the dropped groups' bytes is the unpruned
    run's;
  - the answer against the unpruned one, by `answers_meet`.
- The device cases check:
  - the executed mapping on the recorded scan calls, lane by lane and batch by batch;
  - the batch rows;
  - the answer against the unpruned device run.

## Calls made

- **No planted case.** A prune names row groups, and the driver cuts them. Thus a mapping with
  lane 0 empty and the survivors over lanes 1–3 cannot be given. A lane is left empty by the
  prune itself: q85 at `tp4-single` leaves two, and q13 at `tp4-sized` leaves three.
- **The sized case runs at `tp4-sized`.** The spec asks for a sized load at `tp4-single`. A load
  is `Sized` only at `tp4-sized`, so the case runs there. q85 at `tp4-single` is the
  `tp4-single` case with an empty lane.
- **The mock tests are in two new files**, `driver/tests/gate.rs` and `driver/tests/observer.rs`,
  and not in `flow.rs` and `scheduler/tests.rs`: `flow.rs` has 728 lines, and the 25 tests would
  take it past the limit of 1000.
- **`--trees-dir` needs `--plans-dir`**, since the trees only exempt calls from the recipe check.
  A missing tree is refused, as a missing golden is.
- **`partition` moved to `plan`**, since the driver calls `batch_shape` at run time and the
  planner's relays of it are removed.
- **`plan/partition.rs` and `plan/partition/tests.rs` are `ENS-wiring-split`'s two files, word
  for word, plus `batch_shape` and its six tests.** Both branches start at `254d7652` and add
  these files, so the merge of the two keeps the union. Thus the module doc names the remap of
  the loaders, which only `ENS-wiring-split` adds.
- **`GpuLoadParquet::compressed_bytes`** became `compressed_bytes_read(mapping)`, so
  `load_bytes` counts only the row groups read.
- A join gated with no observer calls `deliver_build_done`, which returns at once. The event is
  built only when an observer exists.

## Figures against the spec

- q85 `web_sales` 6 groups to 2: as the prototype.
- q13 `store_sales`: 24 groups to 5, where the spec and design section 2 quote 6 from the
  prototype.
  - The engine's figure is `surviving_row_groups` over `ss_sold_date_sk`, within `[min, max]`
    of the `d_year = 2001` build's `d_date_sk`.
  - The group the prototype keeps beyond these is group 23, the all-NULL `ss_sold_date_sk` tail:
    54,164 rows, null count 54,164, no min or max.
  - DataFusion's pruning drops a group whose null count equals its row count.
  - The prototype keeps every group without statistics (`dynamic_filters.py`'s
    `row_group_survives`: `footer_range is None` survives).
  - The answers agree: an inner join whose keys are not NULL-equal never matches a NULL.

## Artifacts

- `llm-wiki/artifacts/build-gate/first-step.md`: the first step's device run and the observer
  cases' run, per case the planned mapping, the mapping given or executed, the scan calls' row
  groups, the batch rows and the answer.
- `llm-wiki/artifacts/build-gate/peak-moves.md` and `peaks.tsv`: `peak_bytes` per query and mode
  over the CPU corpus, with and without the gate. No run moves. In the `tp4-*` runs no join's gate
  closed while a lane held its build, and the traces are the same.

## GPU run

The five observer cases on the L40S (`computeinstance-e00tnrse7ayntnzcyt`), from a checkout of
`ENS-build-gate`. Only the GPU lib test binary is shipped, not the whole install. `I` is any
empty directory.

```sh
# Locally, the VM stopped: cuDF's sources, then the install with the lib test binary.
git submodule update --init --depth 1 third_party/cudf
CARGO_BUILD_JOBS=4 scripts/build-test.sh --gpu --build --no-release-bench
rm -rf "$I" && mkdir -p "$I/rust-tests" "$I/rust-benchmarks"
cp -a cpp/install/lib "$I/"
cp cpp/install/rust-tests/peacockdb_core_gpu_lib "$I/rust-benchmarks/"

# The VM: on for the run only.
scripts/nebius.sh --instance-id computeinstance-e00tnrse7ayntnzcyt start
G=(scripts/env/run-gpu.sh --instance-id computeinstance-e00tnrse7ayntnzcyt)
"${G[@]}" ship --install "$I"
PCK_TEST_FILTER=tests::gpu_tests::prune_cases "${G[@]}" run peacockdb_core_gpu_lib
scripts/nebius.sh --instance-id computeinstance-e00tnrse7ayntnzcyt stop
```

- `ship` exits 2 with `no <dataset> on the VM: run prepare first` when the VM has no sf1 for
  this tree's data inputs. `run` refuses a run image whose inputs are not this tree's. Either
  way, run `"${G[@]}" prepare --no-sf40`, then `ship` and `run` again.
- `build.sh` runs `cmake --build --parallel $(nproc)`. On a shared host, hold it with
  `OMP_NUM_THREADS=4` through `scripts/build-test.sh -- bash -c 'export OMP_NUM_THREADS=4; mkdir
  -p cpp/build && printf "%s\n" 25.02 > cpp/build/.peacock-cudf && scripts/env/stage-install.sh
  --cudf 25.02 --no-release-bench'`.
- `run filter` is not the route: it runs all of `gpu_tests::` and the C++ suites.
- Data: tpcds sf1 only, which `prepare` generates on the VM. No sf40.
- Expected time: the local build 3.5 min warm. On the VM: start 2 min, `ship` a few minutes,
  the run under 2 min.

**Green** is `test result: ok. 5 passed; 0 failed`. Each case prints
`prune: tpcds/<q> at <mode>: planned=… executed=… read=… rows=…`, then its answer sorted.
- `read` equals `executed` on each line, lane by lane and batch by batch. Else the case fails as
  `no scan call was recorded`, `a scan call recorded as …`, or with the two mappings.
- The observer pruned once.
- The answer is the unpruned device run's by the answer rule, else the rule's first differing
  row.

A red case stops the task `blocked(building)` with these figures.

The run on the tree before the last fixes (the renames, the refusals and the guards):
`test result: ok. 5 passed; 0 failed` in 12.42 s. On each `prune:` line `read` equals
`executed`. The pipeline's `gpu-tests` on the commit runs these five cases again.

## Evidence

- Red before green:
  - gate: with the gate check moved into the loop over lanes, unfiltered, the uneven-build case
    did not end ("no termination after 10000 steps"); restored;
  - `batch_shape`, the run text, the benchmark text, the intersection and the NULL-equal
    refusal: each mutated, its test red, restored;
  - `nsys_calls.py`: the three new tests failed on the unknown `--trees-dir` before it existed,
    and the tree without `batch_rows` ended in a traceback before its refusal existed;
  - the observer's call numbering: with the observer's calls numbered from a counter of its
    own, `an_observers_calls_share_the_seq_counter_with_the_plans_and_are_reported_apart`
    read `[[0, 1], [0, 1]]` against `[[4, 5], [10, 11]]`; restored. The plan's build-side
    coalesces call on the observer's seq, 0, before and between the two events;
  - the per-lane observer calls: the tests on `ObserverCalls` and on an answer for 3 lanes of 4
    did not compile before the type existed;
  - `observed_nothing`: with the check made always `Ok`, `a_report_that_observed_a_build_is_refused`
    went red; restored;
  - the last fixes, each test red before its fix: a second delivery for one join counted 2
    events against 1; the prunes under a nested loop join and under a cross join ran to an
    answer; `batch_shape` with a kept group that is not a survivor panicked; a load lane beyond
    its mapping ran and read nothing.
- CPU, `CARGO_BUILD_JOBS=4 RUST_TEST_THREADS=2 scripts/build-test.sh -- cargo …`:
  - `build -p peacockdb-core`, `build -p peacockdb`, `test -p peacockdb-core --lib --no-run`:
    exit 0;
  - `test -p peacockdb-core --features rust-only --lib`: 1349 passed, 2 ignored, 1351 in all;
  - `--test test_corpus_goldens`: 70 passed; `--test test_cost_model`: 3 passed;
  - `--test test_cpu_corpus`: 3574 passed in 436 s, and no file under `testdata/` changed. This
    is the gate's invariance test: every `.cpu.txt` is the same byte for byte.
- GPU, compile only: `cargo test -p peacockdb-core --features gpu --lib --no-run` finishes with no
  warning, and `--list tests::gpu_tests::prune_cases` lists 5.
- GPU, on the L40S, on the tree before the last fixes: `tests::gpu_tests::prune_cases`, 5 passed
  in 12.42 s (see "GPU run").
- The pipeline's `gpu-tests`, by a dispatch, on the final commit: see "Final device run".
- `cost-report`: 57 and 61 passed; `test_crate_privacy`: 1 passed.
- `scripts/calibration/tests/test_calls.py`: 14 passed.
- rustfmt (edition 2024) over the changed files that are not `mod.rs`. The two files whose
  rustfmt output differs at the base, `cpu_backend/source.rs` and `gpu_backend/backend.rs`, are
  left as they are, and so is the one line of `plan/partition/tests.rs` that ENS-wiring-split
  has unformatted.
- The carried-over build cache once failed with `flatc_fork`'s rlib holding another worktree's
  `OUT_DIR`. `scripts/build-test.sh -- cargo clean -p flatc-fork` fixed it.

## Final device run

- `pipeline.yml` run 49390714254 on `a45ae2fa`: every job green but `GPU Tests (nebius-gpu)`, which
  never ran a test: the VM reached RUNNING and gave no ssh in 900 s. The branch did not have
  `nebius.sh`'s keyscan fix.
- 2026-12-15, run 49478318770 on `97f82144`, the merge of that fix: every job green, `GPU Tests
  (nebius-gpu)` among them. In it, the device lib tests 753 passed, `prune_cases` 5 of them, and
  `test_gpu_corpus` 2077 passed. The VM was stopped at the end of the job.
