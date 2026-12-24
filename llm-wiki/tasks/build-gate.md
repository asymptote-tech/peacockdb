# A join's build is set at once, and a scan not yet started can be pruned

Kind: production

Filters in flight (`optimizer-port-design.md`, section 3.3) prune a probe-side scan by what its
join's build holds, in the same run. Three things in the driver make that possible, and this task
builds them with no rule using them:
- a gate, so a join sees its whole build at one moment;
- an event at that moment, delivered to an observer;
- an override of the row groups an unstarted scan reads, which every reader of the mapping then
  sees.

Before any of it, the swap is proved on a device, since no one has run it there.

## First, the swap on a device

The driver builds a scan's executor at its lane's first run (`single_partition.rs:242-244`), and a
scan in a building join's probe region is held from time zero (`scheduler.rs:105-109`), so its
lanes are still unbuilt when the join's last lane leaves build (`lane_left_build`, `:191-211`).
The device reads a scan's row groups as arguments of each call (`gpu_backend/source.rs:49-60`,
`:81-90`), and the plan buffer carries none (`wire/node_writer.rs:80-101`). So a mapping replaced
before the scan's first run needs no device call.

The first step proves it on the GPU before anything else is built:
- **The hook,** test-only and temporary: when a join's hold lifts, it replaces the mapping of a load
  in that join's probe region by a mapping it was given, before the load runs.
  `Backend::executors_for` (`executor/mod.rs:424-429`) takes a load's lane mapping from the driver
  instead of the node, as `&[Vec<u32>]`, the type of `partition_groups` and of the pointer the ABI
  is given (`gpu_backend/source.rs:85`) (the lane's batches, each a list of row groups), on every
  backend. Each scan call records the row groups it read beside its `AbiCall`
  (`executor/mod.rs:202-225`), which keeps `Copy`; the test arms node timing, without which no scan
  call is recorded (`gpu_backend/source.rs:101`), and disarms it after.
- **The mapping given** is the probe scan's row groups that can hold a build key: the test runs the
  build subtree on the CPU, takes its key's minimum and maximum, and keeps the groups
  `surviving_row_groups` (`rowgroup_prune.rs:94`) keeps for a `ParquetExec` carrying the predicate
  `key >= min AND key <= max`, shaped by the batch rule below.
- **The cases:** tpcds q13 (`store_sales`, 24 row groups to 6 in the prototype) and q85
  (`web_sales`, 6 to 2) at `tp1-single` and `tp4-single`, and one planted case at `tp4-single` whose
  mapping leaves a lane with no row group.
- **It holds** when, per case:
  - the given mapping differs from the planned one;
  - scan calls were recorded, and their lanes, batches and row groups are exactly the given mapping;
  - the device answer equals the unpruned one under design section 1's answer rule.

If it does not hold, the task stops as `blocked(building)` with what failed, and design section 3.3
and tasks 4–7 and 16 are drawn again before the chain goes on. Once the override below exists, the
test moves onto a `RunObserver` answering `Decision::Prune`, stays in `gpu_tests::` as the device's
proof of the override, and the hook is deleted.

## The build gate

Today each lane of a join sets its build as soon as its own build slot has a batch or is done
(`single_partition.rs:163-180`, `:202`; `partitioned.rs:336-340`). Behind a `GpuInterleave` or any
per-lane coalesce over unequal sources, lane 0's batch is set before lane 3's arrives, and the
build is never whole at one moment.
- **The gate:** a join in build is ready on none of its lanes until every lane that has not set its
  build has a batch in its build slot or a done slot; then every lane sets its build in the same
  step. It sits where readiness is computed for the whole driver, `Driver::lane_ready`
  (`partitioned.rs:636-642`), and in `run_lane_scoped` (`:332-345`), which must agree. There it is
  evaluated once per step, before the loop over lanes: after lane 0 takes its batch from a build
  child that is an executor, that slot is neither holding a batch nor done
  (`single_partition.rs:264-266`, `queues.rs:15-22`), so a check of every lane inside the loop would
  refuse lanes 1–3. Twenty-seven four-lane joins have such a child (a `GpuProject` or `GpuFilter`;
  `build_side` adds a coalesce only over a build of several batches, `nodes.rs:707-716`), among them
  tpcds q58, q64, q77, q78, q83, q97 and tpch q18 at `tp4-*`. `LaneDriver::can_step` stays per lane.
  The condition is one entry per lane, since the scatter drops empty outputs (`:500-506`) and a list
  of batches would shift.
- **Unconditional:** a schedule that differs with a switch would be two schedules. It changes step
  order only: `SetBuild` queues nothing (`single_partition.rs:343-345`), the probe region is held
  until the last lane leaves build, and no build waits on its own join, so no deadlock is added.
- **What may move:** steps, the trace, and peak bytes, since a build batch stays queued a little
  longer. The run text prints none of them (`plan_text/run_text.rs:52-95`). It does print `in_rows`
  and `abandoned`, which a gated batch would move if a limit were satisfied while a multi-lane join
  below it is in build (`queue.rs:82-97`). The one early-exit section with a join, `nested-limits`,
  is single-lane, so every `.cpu.txt` stays byte for byte, and a test holds it.

## `BuildDone` and the observer

- **`BuildDone`** fires once per join, when the gate opens and before any lane's `SetBuild`. It
  carries:
  - the join, by the driver's pre-order index, as `RunReport` names nodes
    (`executor/driver/index.rs:122-124`);
  - each lane's build batch borrowed, or none, and each lane's rows;
  - every load of its probe region, by index, with its `&GpuLoadParquet`;
  - whether any node has made a call outside this join, the joins whose `BuildDone` has fired and
    that have called nothing but `SetBuild`, and their build subtrees, taken from the driver's
    record of calls, as the prototype's stop test reads it
    (`scripts/exec_model/engine/adaptive.py:108-119`; `prototype-probe.md`, "The stop").

  A load of the probe region has never started at that moment, and a debug assertion holds it.
  `key-stats` reads the batches. The loader ordinal that design section 3.1 and the decision log
  name scans by is mapped from the index by the optimizer, in `filters`.
- **`RunObserver<B: Backend>`,** a trait in `executor`, gets each `BuildDone` with the run's
  `&B::Context` and answers `Result<ObserverAnswer, String>`: its `Decision`s and the `AbiCalls` it
  made reading the batches. The driver numbers those calls when the observer returns, in the order
  made, from the same per-seq counter as every call (`record_calls`, `partitioned.rs:812-822`),
  before the join's first `SetBuild`, so its count and C++'s agree, and files them in the observer's
  slot. An `Err` fails the run naming the join, as an `OutputHook`'s `Err` does
  (`executor/mod.rs:1206-1209`). The ABI calls it makes are recorded in `RunReport` apart from the
  plan's nodes, so `key-stats`' device time is reported apart.
- **The door.** `run` keeps its signature (in `SURFACE`, `visibility.rs:79`, `:103`); the observer
  enters through a `pub(crate)` entry beside `run_with_hook` that takes an optional hook and an
  optional observer; `gpu-session`'s session runs a plan through the same entry. Production and
  every corpus case pass none, and with none no event is built.
  The several-root entries (`run_roots*`, `executor/mod.rs:1229-1250`) take no observer: fused
  plans run written, with none (design section 8).
- **`Decision::Prune`** names a load by index and the row groups that survive. The driver applies
  it before any lane's `SetBuild`, so the region is still held. `Decision` is an enum so that
  `stop-resume` can add a stop.
- **Counters** in `RunReport`: `BuildDone`s delivered, prunes applied, row groups dropped. The CPU
  corpus asserts all three zero, as design section 5.1's invariance reads them, and `filters-on`'s
  floor counts from them.

## The override

- **Refused,** as a run error naming the load and the reason, on:
  - a shared source (`readers.len() > 1`, `executor/driver/index.rs:25`);
  - a load outside the join's probe region (`JoinShape.probe`);
  - a join that keeps unmatched probe rows as oriented (`Right`, `Full`, `RightAnti`), or one with
    NULL-equal keys;
  - a row group outside the load's planned mapping: a limited scan's mapping is its covering prefix
    (`plan/mod.rs:934`), and `validate` (`plan/source.rs:38`) and `load_bytes` read a subset.
- **Several builds** may reach one load, or one build may send two decisions for it; its survivors
  are the planned mapping's groups intersected with each decision's, and the batch shape is made
  from the planned mapping each time, never from an earlier executed one.
- **Batch shape,** as the prototype's: re-partitioned over the same lane count for the single and
  row-group modes, as `partition` does (`scan_mapping/partition.rs:20-42`); for sized, each batch
  kept less its dropped groups, an emptied batch dropped. The rule is one pure function in
  `plan/partition.rs`, since the executor reaches nothing in `planner` (design section 3.1) and
  `probe-first` calls it at plan time; it calls `plan::partition`, today's `partition` with its
  chunking (`balanced_chunks`, `batches_of`) moved there unchanged by whichever of this task and
  `wiring-split` lands first. The translator calls `plan::partition`, the driver the batch shape.
  The mode and target travel on the load: `GpuLoadParquet` gains its `Batching`
  (`plan/mod.rs:1105-1117`), set by the translator from `batching_for_source` (`nodes.rs:520-529`)
  and, in the budgeted arm once `wiring-split` lands, by its remap of the loaders. It is not
  printed, and the plan buffer does not carry it (`wire/node_writer.rs:80-101`), so no plan golden
  moves.
- **No survivors** keeps the lane count with every lane empty, since `partition` refuses an empty
  list (`:25-31`) and validation accepts a lane with no batch (`plan/source.rs:21-57`).

## The executed mapping

`RunReport` (`executor/mod.rs:649-701`) gains each load's executed mapping where it differs from the
planned one. The load's node line keeps the planned `partition_groups`
(`plan_text/node_text.rs:74-79`), so the plan text and the sf40 digest of `opt-identity` (node
lines, run figures stripped) are not moved by a run. The executed mapping is printed on the load's
figure line, as `executed_groups=`, only where it differs, in run text and the benchmark tree
(`bench_text.rs:39-61`). Every reader of the planned mapping reads the executed one:
- `a_loaders_batches_line_up_with_the_row_groups_that_made_them`
  (`tests/test_corpus_goldens.rs:298-329`), its per-section check tested over a made-up section with
  `executed_groups=`;
- the three strict parsers of run and benchmark text, which refuse an unknown key:
  `parse_run_section` (`test_support/golden_text.rs:233-238`, which that check goes through),
  `test_support/benchmark_tree.rs:82-88` and `prototypes/fuser/section.rs:309-315`; `RunNode` and
  `BenchNode` gain the field, read by a three-level reader beside `nested_numbers`, which reads two,
  with one parse case each;
- the benchmark's `load_bytes` (`test_support/corpus_benchmark.rs:438-451`), which reads
  `RunReport`, not text;
- `scripts/calibration/nsys_calls.py` (`:105-179`), which reads only the capture and `plans.txt`,
  and a captured run publishes no tree (`:38`). It takes a new argument, the same device's committed
  `testdata/benchmark-results/<device>/<ds>.sf40/<mode>.benchmark.txt`, and matches a recipe's `#N`
  to the tree's node by post-order position. A declared call whose node emitted no batch on any
  lane, by the tree's `batch_rows`, is exempt from "declared but never driven" (`:161-176`) and from
  nothing else; that covers a load pruned to nothing and every per-batch node above it, as the
  filter over `store_sales` in q13. Tested with a pruned load under a filter.

With no observer nothing differs from the plan, so every golden and tree stays as it is.

## Scope

- `executor`:
  - the gate (`driver/partitioned.rs`), `BuildDone`, `RunObserver`, `ObserverAnswer`, `Decision`,
    the counters, the numbering of the observer's calls;
  - the override and its refusals, the executed mapping in `RunReport`;
  - the entry beside `run_with_hook`;
  - `executors_for`'s lane mapping on every backend: `cpu_backend/source.rs`,
    `gpu_backend/source.rs`, the mock, `Injected` (`tests/injection.rs:133-160`), `stub_backend!`
    (`executor/tests.rs:118-140`), and its callers in `gpu_backend/gpu_tests/` and
    `tests/gpu_tests/script.rs`;
  - the groups beside a scan's `AbiCall`.
- `plan`: `GpuLoadParquet`'s `Batching` and the batch-shape function; every constructor of the
  load: `planner/translator/nodes.rs`, `plan/rebuild.rs:33-40` and `tests/rebuild.rs`
  (`fields_with_one_value` varies `Batching`), `prototypes/fuser/fuse.rs:238-255` and the other
  constructor sites; `partition`'s chunking moves into the function.
- `plan_text`: `executed_groups=` on the load's figure line in run and benchmark text.
- `test_support`: `corpus.rs` (the counters asserted zero), `corpus_benchmark.rs` (`load_bytes`),
  `golden_text.rs` and `benchmark_tree.rs` (the parsers, `RunNode`, `BenchNode`);
  `prototypes/fuser/section.rs`; `tests/test_corpus_goldens.rs`; `scripts/calibration/nsys_calls.py`
  and its test.
- Tests over the mock backend (`driver/tests/flow.rs`, `driver/scheduler/tests.rs`), whose source
  emits one batch per batch of its mapping:
  - lanes whose builds arrive at different steps;
  - a four-lane build whose child is an executor;
  - an empty lane (`scattered_build_plan`);
  - a `GpuInterleave` build;
  - nested joins;
  - `BuildDone` before any `SetBuild`, once per join, with every lane's batch;
  - an observer's `Err`;
  - each refusal;
  - two builds intersecting, and two decisions from one build;
  - the batch shape at each mode;
  - no survivors;
  - the executed mapping in the report and the run text;
  - no event and zero counters with no observer.
- On the CPU, end to end over parquet at `tp4-single`: an observer pruning a sized load and leaving
  a lane empty, its answer equal to the unpruned one and its `batch_rows` following the executed
  mapping. On the device: the first step's cases, kept on the observer.
- `llm-wiki/architecture.md`:
  - `:123-127` (one owner of the mapping), `:195` (the loader's row);
  - `:781-786` (`executors_for`'s signature), `:801-807` (the observer beside the hook);
  - `:811-813` and `:827-829` (a join in build), `:899-913` (scatter and the incremental schedule);
  - `:913-923` (the Python model's differences, if its gate differs);
  - `:1035` (batch boundaries), `:1593-1597` (a source's rendered mapping).
- `llm-wiki/build-test.md`: `:109-112` (the loader's batches), `:430` and `:536` (counts), `:1064`
  (`gpu_tests::` count), `:1447` (`partition_groups`), `:3789-3794` (`nsys_calls.py`).

## Constraints

- Nothing is on: no observer in production or the corpus. Every plan golden, `.cpu.txt`,
  `.cost.txt` and answer stays byte for byte, and so do the benchmark trees' node lines and batch
  fields; their `--- run ---` trailer prints `peak_bytes=` (`corpus_benchmark.rs:336`), which may
  move.
- The gate is unconditional and has its own invariance test: the CPU corpus's run text unchanged.
- CPU for the corpus and the mock and end-to-end tests; GPU for the first step, and for `gpu-tests`
  on the final commit by a dispatch of the pipeline.

## Verification bar

- The first step green on the GPU, or the task `blocked(building)` with its figures.
- The mock and CPU end-to-end tests above green; the CPU corpus and every golden unchanged, its
  counters zero.
- Each reader of the mapping tested with an executed mapping that differs.
- The pipeline green on the final commit, `gpu-tests` by a dispatch.
- `llm-wiki/artifacts/build-gate/`: the first step's answers and calls per case; the peak moves,
  as `RunReport.peak_bytes` per query and mode over the CPU corpus, base against the gate, each
  rise named with its query and cause (design section 1).

Solved under its constraints. No golden moved, and no peak of the 2,094 CPU corpus runs moved. The
five observer cases ran green on the L40S. Departures, none of them a shortcut or bandaid:
- No planted case: prune gives groups and the driver lays out lanes. q13 at `tp4-sized` empties
  three lanes, and q85 at `tp4-single` empties two. The sized case runs at `tp4-sized`.
- `plan/partition.rs` and its tests equal those of `wiring-split`, plus `batch_shape`. Until both
  merge, the module text names the remap of the loaders, which only `wiring-split` has.
- `Decision` is `ObserverDecision`, and `Started` is `StopPoint`. A prune under a nested loop or
  cross join is also refused. Observer calls carry their join and their lanes.
