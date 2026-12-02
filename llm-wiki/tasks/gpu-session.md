# One session runs a query's plans on either backend, and the CLI plans and runs through it

Kind: production

`optimizer::plan_and_run` is the only code that may execute before a query's main run
(`optimizer-port-design.md`, sections 3.1 and 4.2), and it takes a session that can run several
plans in turn. No such session exists outside `test_support`: the harness opens one executor per
plan and panics on any failure (`test_support/gpu_session.rs`, `Session`), and the CLI runs the CPU
backend alone (`peacockdb/src/main.rs`, its doc and `main`'s call of `run`). This task makes the
session, on the device and on the CPU, the door with no pre-run in it, and the CLI on that door with
a variant switch and the device (design section 7). It needs `build-gate`, `table-stats` and
`multi-plan-runs`: the door takes `build-gate`'s observer and `table-stats`' catalog and passes them
through, and the rules are knobs it does not read. `probe-first` fills the door, moves the opt cells
and the opt arm to it, and gives the CLI its statistics and its failure rule. With no new flag, the
CLI runs today's code and answers as today.

## The session

- **`Session`,** a trait in `optimizer` (design section 12), `pub(crate)`: its backend as an
  associated type and four steps. *Open* makes the backend's context once. *Begin* takes one plan's
  roots (one or several, as one plan) and its join scratch and loads it. *Run* runs the loaded plan
  with its optional schema-validation hook and its optional observer (`build-gate`'s
  `RunObserver`), and answers the plan's `RunReport`, the regions it recorded and its span. *End*
  drains the regions and unloads the plan. *Run a plan* is begin, run and end in turn, and is what
  the door calls. Two implementations, the device's and its CPU twin; the mock backends have none.
  The device's calls the device through `executor`'s wrappers, as production FFI lives only there;
  `optimizer` reaches `executor`, never the reverse, so this adds no cycle.
- **The footer cache** is the session's alone (`table-stats.md`, "The footer reader and its
  cache"): it lives as long as the session, planning reads it across the session's plans, and the
  observer is handed the same by reference, so its decode and hit counts are one.
- **Opening on the device** creates the executor once (`peacock_executor_create` takes a budget it
  stores and never reads, `gpu_executor.cpp:301-310`, #148). What is process-wide is asked for at
  open, each ask an `Option` whose `None` leaves the process as it is: the pool (`install_rmm_pool`)
  and the pinned cache's size (`apply_pinned_host_cache` from a DataFusion `SessionConfig`). Node
  timing is no ask: nothing in production turns it on. Only the CLI's function asks; every harness
  open passes `None` for both, so the benchmark's timing and prefilled cache
  (`corpus_benchmark.rs:138-139`, `:414-419`) and `test_node_timing`'s mode (`node_timing.rs:1-3`)
  stay what their callers set. The session's drop destroys the executor.
- **The steps on the device:** begin attaches the recipes at the join scratch
  (`wire/mod.rs:394-399`) and calls `begin_plan` with the node count checked; run drives the plan;
  end drains its regions while the plan is loaded (`gpu_session.rs`, `Session::regions`) and calls
  `end_plan`. A plan's span runs from the attach to `end_plan`.
- **After every plan,** the main one too, end checks what `assert_closed` checks today
  (`gpu_session.rs`, `assert_closed`): `in_flight_bytes` 0 and `holds` equal to `releases`, each a
  `RunError::Protocol` on a breach, never a panic. The regions are drained by end itself, and the
  handles are freed by `end_plan` (the next plan's count from 1 again, `node_session.cpp:328-333`).
  These are design section 4.2.7's checks that a pre-run leaves nothing to the next plan:
  `multi-plan-runs`' `run_plans` becomes a loop over this method on one session, and its checks
  between plans are these.
- **After a failure.** A call that fails once work has begun ends the query and drops the plan; a
  validation arm refuses before any work and leaves the plan loaded (`peacock_gpu.h:287-293`).
  Either way the method returns the `RunError`, runs none of the checks, drops the plan's regions
  unread and calls `end_plan` once, which is harmless with no plan loaded; the executor stays, and
  the next plan begins and runs as it would alone. Running out of device memory is a failing call
  like any other.
- **On the CPU,** open holds the DataFusion task context (`cpu_backend/backend.rs:35`) and each
  plan runs on `CpuBackend` with the same checks and the same failure path.
- **The harness opens through it.** `test_support`'s `Session` keeps its functions and its callers
  (`corpus_gpu.rs:49`, `node_timing.rs:46`, `corpus_benchmark.rs:418`, `:517`, the fused paths of
  `test_support/mod.rs`, `run_roots` and its capped twin): `open` is the device session's open with
  no asks and its begin, `open_roots` the same over several roots, and its drop is end and the
  executor's destruction; each panics on an error as today. The callers' runs and clocks stay where
  they are, so `test_node_timing`'s `total_us` still starts after the open. The benchmark opens one
  session per round, as it opens one per run today (`corpus_benchmark.rs:503-508`), so both arms of
  `multi-plan-runs` pay the same.

## `plan_and_run`, with no pre-run

- **The door,** in `optimizer`, `pub(crate)`, generic over a `Session`: the open session, the
  DataFusion physical plan, `PlanKnobs`, `OptimizerKnobs`, `table-stats`' catalog or none, the
  observer for the run or none, and a per-plan callback or none, in; an `OptimizedRun` or an error
  out. It makes `PlanStatistics` from the catalog and the session's cache, plans by
  `planner::plan_optimized`, then runs the tree that planning returned on the session.
- **The per-plan callback** is the harness's: called with a plan's ordinal and tree before its run,
  it answers that plan's schema-validation hook or none, and it is told when the plan's run ends,
  failed or not, so the harness keeps one `PlanIndex` and hook per plan and opens and closes its
  NVTX range (`multi-plan-runs`) around each. Production passes none.
- **`OptimizedRun`:** the plans in the order they ran, each with its ordinal (0 for the main plan,
  as `multi-plan-runs` numbers them), its tree, its run and its span; the decision log; `plan_us`,
  from the door's entry to the main tree ready to run, pre-runs included once they exist; the
  answer, the main plan's batches. One plan until `probe-first`. The main plan's attach and
  `begin_plan` fall in its span, as in `run_us` today; a benchmark round's `run_us` is that span
  with the session's open and drop around it, today's span.
- **The recipe depth** (#169). The device's verifier refuses a plan past depth 1024 at
  `begin_plan`, after planning, where the CPU runs it. `wire::depth` reads a serialized
  `RecipePlan` (`wire/mod.rs:407`, `wire/read.rs:160-177`), not a tree, so the optimizer's tree, and
  only it, has its recipes attached at `wire::join_scratch_bytes(knobs)` before `checked`, on both
  backends, and its depth read over them; an attach error or a depth past 1024 is logged as
  `fallback error=<variant>` and takes design section 3.2's fallback to the written tree. The
  planner reaches `wire` for this, a reach new here. The written tree is not checked, as today.
- **A failing run is the query's error** on both backends: the door returns the `RunError`.
  `probe-first` adds the failure rule that turns a failed pre-run into a logged fallback.
- **With every knob off and no observer** the door's tree is `planner::plan`'s, so its run is the
  CLI's run today.

## Variants by name

The variants of `opt-identity` (`written`, `opt`, and each later named knob set) move from
`test_support`'s private table into `optimizer`: one function from a name to its `OptimizerKnobs`,
and the list of names. The corpus registry, the benchmark arms (`multi-plan-runs`) and the CLI read
that one table. Each corpus binary holds every registry variant name to a table entry beside
`assert_registry_matches_csv` (`test_support/registry.rs:468`, which iterates the inventory at
`:482`, filled only in the corpus binaries), with a red case of an entry whose variant the table
lacks; `--lib` holds an unknown name refused.

## The CLI

- **The flags,** beside the run arguments and `analyze` where `table-stats` has landed:
  - `--optimize <variant>`: the knob set by name. An unknown name is refused by the parser, listing
    the names. Without the flag the knobs are `OptimizerKnobs::default()`, so `port-close`, which
    decides the end default (design section 5.2), changes one place; `--optimize written` turns
    every rule off whatever the default.
  - `--decision-log <file>`: the decision log, written; the parser refuses it without `--optimize`.
  - `--gpu`: the device session. A build with `rust-only` has no device and refuses the flag with a
    message. A build with the device on a host with none exits non-zero with a message before
    planning. Without `--gpu` the CPU runs, as today.
  - `--gpu-pool-bytes <n>`: a pool of `n` bytes; the parser refuses it without `--gpu`. A host
    that cannot meet it (`RmmPool::Unavailable`) exits non-zero: the pool was asked for. Without
    the flag, rmm's default resource, as the device corpus runs; #148 is untouched.
  - `--timing`: one stderr line, `plan_us=`, `run_us=` and the process's `total_us=` from `main`'s
    entry to the answer printed.
- **Today's path.** With no `--optimize`, no `--gpu` and `OptimizerKnobs::default()` all off,
  `main.rs` runs `planner::plan` and `run::<CpuBackend>` as it does now, so the binary's calls,
  `SURFACE` and `coding-style.md`'s "the crate's API is the CLI's" stay true. Any other flags go
  through the door.
- **Lanes** default to `num_cpus` on the CPU (`main.rs`, `target_partitions`) and to 4 on the
  device: with the default budget, 2 GiB (`main.rs`, `memory_budget`), the device's knobs are then
  those of the `tp4-sized` device cells for tpch and tpcds (`test_support/mod.rs`, the mode table).
- **The session stated.** A device run writes one line to stderr before its answer: `device=`,
  `allocator=` and `pinned_cache=` in the benchmark trailer's spellings, and three keys new here,
  `mode=`, `lanes=` and `budget=`. With no pool asked, `allocator=` reads `rmm-default (no pool
  asked)`, a third spelling beside `RmmPool`'s two (`executor/mod.rs:857-887`), which this task
  owns; `Unavailable` keeps meaning a pool asked for and not built.
- **The answer** is printed as today (`main.rs`, the batches' print), the main plan's. A failing run
  exits non-zero with the `RunError`'s text, after the session's line.
- `main.rs`'s doc, which says the device refuses most queries, is rewritten: the registry's device
  cells are enabled at 201 or 202 of 225 queries per mode (`testdata/cost-registry.csv`).

## The surface

- The CLI reaches the door through one `pub` function in `optimizer/mod.rs`: the DataFusion
  `SessionContext` (the CPU twin's task context and the device's cache option), the physical plan,
  `PlanKnobs`, `OptimizerKnobs`, the backend choice, the pool or none and whether a decision log is
  asked, in; the answer's batches, the log text, the session's line and the two spans out. Its
  signature names only those, std, Arrow and DataFusion types. `SURFACE` (`visibility.rs`, the
  `SURFACE` table) gains the function, `OptimizerKnobs` with no field `pub`, the variant function,
  the list of variant names the parser prints, the backend choice and the result, each with its
  receipt, and the doc above `SURFACE` (`visibility.rs:36-43`, what the CLI calls) names them; the
  surface's count in
  `coding-style.md` ("The crate's API is the CLI's") moves with them. `Session`, `plan_and_run`,
  `OptimizedRun`, `GpuBackend` and its executors stay `pub(crate)`.
- **The `dead_code` attributes** that wait for a production device caller leave where the CLI's
  device path now reaches: `gpu_backend`, `GpuBackend`, `GpuContext`, `GpuBatch`
  (`executor/mod.rs:20-30`, `:99-100`, `:437`, `:446`) and `apply_pinned_host_cache`
  (`:1047-1054`). `GpuBatch::executor` (`:142`) keeps its attribute: the harness is its only caller.
  `PinnedCache`, `PinnedCacheState` and `PinnedCacheSource`, compiled in `rust-only` where nothing
  calls them, narrow theirs to `feature = "rust-only"`; the prefill's items keep theirs. `wire`'s
  (`wire/mod.rs:12-17`) narrows to its items where test code is still the only caller (its reader
  and renderers). `coding-style.md` ("Two
  components and a subcomponent have no production caller") says which.

## Built where a gate sees it

The CLI's device path is compiled by nothing today: CI and `build-test.sh` build the CLI with
`rust-only` only (`pipeline.yml:280-284`, `scripts/build-test.sh:339`).
- **`stage-install.sh`** builds the CLI without `rust-only`, the device build, by an inline
  `cargo build -p peacockdb` (`stage_cargo_binary` runs `cargo test --no-run -p peacockdb-core`,
  `scripts/lib/stage-cargo.sh:42`, and cannot stage a bin), and stages
  `target/<profile>/peacockdb` as `cpp/install/cli/peacockdb`: a debug build under
  `--no-release-bench`, which CI's GPU build job ("Build and stage rust GPU test binaries") runs,
  and a release build otherwise. `cli/` joins what it stages from empty. A failed CLI build exits 1.
  The job's compile is the gate.
- **The guard.** A reader in `runners.rs`, beside `staged_lib_in`, finds the staging script's CLI
  build line; `ci_coverage.rs`'s `each_rung_has_its_ci_line_and_the_cli_is_built` holds that it is
  outside the `release_bench` block, carries no `rust-only` and is no comment, with one red case per
  false mode as the `named(...)` cases beside `staged_lib_in`'s test have.
- **`test_stage_install.py`:** its fake cargo answers `cargo build` (today it indexes `--test` on
  any call but `--lib`, `:35`, so every case would go red), and it gains cases: a debug CLI under
  `--no-release-bench`, a release one otherwise, no `rust-only` on the line, `cli/` staged from
  empty, a failed CLI build exiting 1.
- **`run-gpu.sh cli`,** one new verb, with its VM half in `scripts/env/run-gpu-vm.sh` beside
  `vm_run_staged`, under the card lock and the runner as every verb. Arguments: a dataset, a list of
  query names, an arm label and the CLI flags to pass. In the run image, per query, one process of
  the staged CLI reads `testdata/<dataset>-queries/<q>.sql` with `--data-dir` at the dataset's
  directory on the host and `--gpu --timing` and the flags, `PEACOCK_PINNED_HOST_CACHE_BYTES` passed
  on as `run` passes it. Each process appends one row to
  `testdata/benchmark-results/cli/<stamp>.tsv`, which `pull` already brings home: dataset, query,
  arm, exit code, then its session line's and timing line's keys; a process that exits non-zero has
  its row with the code and empty keys.

## Stated and measured

The mode, lanes and pool are stated: `tp4-sized`'s lanes and sizing at the default budget, and no
pool, as design section 7 states. The pinned cache's default for the CLI is measured, on a GPU at
sf1, over the device-enabled `tp4-sized` cells of tpch and tpcds, through `run-gpu.sh cli` at the
CLI's other defaults:
- two arms, the cache at the engine's default and off (`0`);
- per query one warm-up process of each arm dropped, then three rounds with the leading arm
  alternating; per query and arm the median `total_us`, summed over the queries;
- the CLI's session option changes from the engine's default only if off is more than 5 % lower; a
  query that fails in either arm is left out and listed;
- the choice applies to the CLI's session option alone, set in `main.rs`; the engine's default and
  the benchmark's prefill are untouched.

The figures, the session lines and the choice go to `llm-wiki/artifacts/gpu-session/`, and
`build-test.md`'s CLI section states the choice.

## Tests

- **CPU** (`--lib` under `rust-only`, and `peacockdb/tests/cli.rs`):
  - `multi-plan-runs`' tpch q1 then q6, moved onto one CPU session, each run equal to its
    single-plan section; the checks between plans red on a made-up report ending with a batch held
    and on one whose holds and releases differ; a plan after a planted failing plan (a scan of a
    row group past the file's count) runs as alone, the failing plan's `RunError` variant asserted;
  - the door on the CPU twin at `tp4-sized` with the `opt` variant's inputs as the opt cell's
    `test_support` entry builds them, over every enabled `cpu_tp4_sized` cell of the three datasets,
    counted when the task lands: its run text equal to the committed `.opt.cpu.txt` section and its
    log to `tp4-sized-mini.opt.decisions.txt`; its added seconds in the cpu rung measured and
    written into `build-test.md`;
  - the per-plan callback called for plan 0 and told of its end, a failed run's too; the order over
    several plans is `probe-first`'s to test;
  - `checked` refusing a planted optimizer tree past depth 1024 into the fallback, and a written
    tree past it untouched;
  - the variant table: an unknown name refused (the registry's names are held in the corpus
    binaries, above);
  - the CLI (`peacockdb/tests/cli.rs`, made by whichever of `table-stats` and this task lands first,
    with its pipeline lines and `ci_coverage.rs` rows): with no new flag, stdout equal to a literal
    captured at the base commit for tpch q1 and q6 at sf1, and stderr empty; `--optimize opt`
    answers rows equal to the written run's by design section 1's rule; `--optimize written` equal
    to no flag; an unknown variant refused; `--decision-log` written, and refused without
    `--optimize`; `--gpu` refused in a `rust-only` build; `--gpu-pool-bytes` refused without
    `--gpu`; a failing run's exit code and text.
- **ffi rung** (`--lib -- ffi_tests::`, cuDF linked, no device): the CLI's function with the device
  chosen errs before planning, naming the missing device.
- **GPU,** in `gpu_tests::` of the lib binary:
  - `multi-plan-runs`' q1 then q6 on one device session, nothing carried over; a plan after a
    planted failing call (a scan of a row group past the file's count, which ends the query, its
    `RunError::CallFailed` asserted) runs on the same session with an answer equal to its run alone;
    and the same after a validation-arm refusal (a load with an empty row-group list,
    `gpu_executor.cpp:390-395`);
  - a harness open after `set_node_timing(Events)` and a cache apply of a size other than the
    default leaves both as they were, and the test restores both before it returns, as
    `tests/test_node_timing.rs:63-81` restores `off`;
  - the door on the device session over tpch at `tp4-sized` with the `opt` variant: run text equal
    to the CPU's and to `.opt.cpu.txt`, log equal to the CPU's; its added `gpu-tests` minutes
    measured and stated in the signoff;
  - the CLI's function with the device on tpch q1 and q6 at sf1, no pool: answers equal to the
    device cells' at `tp4-sized` by their lines' rule, and the session's line with
    `allocator=rmm-default (no pool asked)` and the cache;
  - every device corpus case, now opened through the production session, unchanged.
- **C++ device test** (`cpp/tests/gpu/test_plan_executor.cpp`): under a
  `limiting_resource_adaptor`, an `execute_node` that runs out of memory fails, and the next
  `begin_plan` and run on the same executor succeed.

## Scope

- `optimizer/mod.rs` (the trait, the door, `OptimizedRun`, the variant table, the `pub` function)
  and a module for the sessions; `planner/pipeline.rs` (the attach and depth read of the
  optimizer's tree before `checked`); `test_support/registry.rs` (the variant names held);
  `executor/mod.rs` (the attributes, the no-pool spelling); `wire/mod.rs` (its attribute);
  `test_support/gpu_session.rs`, `mod.rs` (the variant table read from `optimizer`, `run_plans` over
  the session); `peacockdb/src/main.rs`.
- `scripts/env/stage-install.sh` (the CLI staged) and `scripts/env/tests/test_stage_install.py`;
  `scripts/env/run-gpu.sh` and `scripts/env/run-gpu-vm.sh` (`cli`) and
  `scripts/env/tests/test_run_gpu.py`; `cost-report/tests/test_source_formatting/ci_coverage.rs`,
  `runners.rs` (the CLI line's reader), `visibility.rs` (`SURFACE` rows and its doc);
  `cpp/tests/gpu/test_plan_executor.cpp`.
- Tests: the lists above.
- `llm-wiki/architecture.md`: the sentence on the backend chosen at the CLI's entry (now by
  `--gpu`), the one on what turns instrumentation on (the CLI's device session, with a pool asked),
  the one on who applies the cache option (the CLI's device session too), and a subsection under
  `## Execution`: the session, its four steps, the checks after a plan, the failure path, what is
  process-wide and who asks for it, the door, and the planner's new reach into `wire`.
- `llm-wiki/coding-style.md`: "The crate's API is the CLI's" (the rows and the count), "Two
  components and a subcomponent have no production caller".
- `llm-wiki/build-test.md`: the CLI's build line (staged by `stage-install.sh` too), the
  cpp-build-2502 paragraph and the `stage-install.sh` paragraph (what they stage), the `run-gpu.sh`
  verb list (`cli`), the cpu rung's added seconds and the staging's added CLI build, the new tests'
  rows and the counts, and a section, "The CLI": the flags and their defaults, the CPU and `--gpu`,
  the stderr lines, the exit codes, building and running it on a GPU host through `run-gpu.sh cli`,
  and the measurement's command and choice.

## Constraints

- No plan changes: every plan golden, `.cpu.txt`, `.cost.txt`, opt golden, decision log and answer
  byte for byte; the CLI without a new flag runs today's code and answers as before.
- Every `OptimizerKnobs` default off, on the CLI too; the end default is design section 5.2's.
- No pre-run: the door runs one plan.
- CPU for the corpus, the door's CPU test and the CLI's tests; GPU for the device tests, by a
  dispatch of the pipeline on the final commit, and for the measurement at sf1.

## Verification bar

- The CPU tests green: the door's sections equal to their opt goldens, the CLI's cases with the
  no-flag literal.
- The GPU build job green with the CLI staged; the GPU tests green, every device corpus case
  unchanged, by a dispatch on the final commit.
- `llm-wiki/artifacts/gpu-session/` holds the measurement and the choice it made.
