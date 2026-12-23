# Task board

One `##` section per chain, lettered, naming its base. States and transitions: the "Board protocol"
section of `llm-wiki/prompts.md`. A coordinator writes this file only on its own chain
branch, which is why two chains need no locking.

## Chain J (base: master)

> **Host override, from 2026-10-08 until the human lifts it.** It overrides the specs and
> `build-test.md` wherever they disagree.
>
> **GPU host:** nebius-gpu through `scripts/nebius.sh`, `nebius-sync.sh` and `nebius-test.sh`
> (`build-test.md`, "Nebius host"). The L40S list only; sf40 and benchmarks are out and deferred.
> The final device run is the dispatched `GPU Tests (nebius-gpu)` CI job.
>
> - **This chain's tree on the VM is `~/peacockdb-J`**: sync with `nebius-sync.sh --dest
>   peacockdb-J`. Its sf1 data is already there.
> - **Large tests and benchmark measurements are out of every task.** That means the sf40
>   binaries (`peacock_tpch_tests`, `peacock_tpchv_tests`), `--run-benchmarks`, Nsight captures,
>   and any H200 timing a spec asks for. Record each skipped item in the task's detail file as
>   deferred; it does not block the task.
> - **On resuming the chain, reset the board first, in one commit:**
>   - duckdb-oracle: `completeness approved` → `building`;
>   - pbench: `completeness approved` → `building`;
>   - repartition-keys: `blocked(reviewing)` → `building`;
>   - stale-cells: `blocked(approved to build)` → `approved to build`.
>
>   Then take the first task, duckdb-oracle, and finish it on nebius-gpu's card under the rules
>   above. The GPU halves those tasks deferred for want of a device are now runnable.
>
> - **stale-cells moves after refcounted-scatter** (resequenced 2026-10-08), and branches from it
>   rather than forking the chain off duckdb-oracle. The order is now duckdb-oracle, pbench,
>   repartition-keys, refcounted-scatter, stale-cells, exit-copies, join-session-cpp, join-backend,
>   verify-26.02.
> - **Cost regressions are accepted for repartition-keys, join-session-cpp and join-backend.** For
>   these three, a red cost-report job does not block `done`:
>   - for repartition-keys, the +423-byte lane-split regression its developer diagnosed;
>   - for join-session-cpp and join-backend, any regression they bring, approved in advance.
>
>   Name each regression in the task's detail file and its PR, with the queries and the byte
>   delta, so the acceptance has a record. For every other task the gate still decides. Master's
>   gate now fails only past +10%, so a rebase onto master turns small regressions green anyway.

The join rewrite, and what it stands on. Joins leave the recipe architecture for a C++ session
(built once, probed per batch, finished once) behind four new C symbols; every non-join node keeps
its recipes. Shared design: [`join-rewrite-design.md`](join-rewrite-design.md). Replaces chain A's
refcounted-tables, whose scatter half is refcounted-scatter and whose join half the session makes
unnecessary.

### 1. [`verify-26.02.md`](verify-26.02.md) — closes no ticket — state: new

Every tier on shad-gpu's cuDF 26.02 environment, fixes, and the tpch sf40 benchmark of the cells
the chain turned on, against 25.02; the evidence #244 waits on. On hold: not to be built for now.

## Chain M (base: master)

Should peacockdb become a GPU backend for Apache Comet, and how. One research task, run in
workspace alpha alongside chain L. It drives the H100 and the CPU VM through the `nebius` CLI
directly (new-hosts has not landed), stops only VMs it started, and keeps to its VM-hour caps
(CPU VM 6 h, H100 1 h, L40S 1 h). Every git write and the PR are the coordinator's.

### 1. [`comet-research.md`](comet-research.md) — closes no ticket — state: approved to build

Prototype with a PR against master, no reviewer. `llm-wiki/reports/comet-gpu.md`: go, conditional
go or no-go against 2× lower cost per query than Comet on CPU, from desk research, S3 throughput on
three VMs, Comet on 128 cores (1 × 128 and 8 × 16) and a cost model; on a go, the alpha design.

## Chain O (base: master)

The Sirius sf40 comparison on the H100, made like for like.

### 1. [`sirius-timing.md`](sirius-timing.md) — closes [#311](../archive/archived-tickets.md#t311) — state: done

Sirius timed by its execution window, planning out, beside peacockdb's `run_us`; why its GPU part
is slow, from Nsight and one-setting experiments; the harness fixed where it is at fault, Sirius
rerun once at sf40, the page and `benchmarks.csv` with both clocks. H100 at most 3 hours.

## Chain P (base: master)

The prototype's optimizer before its port to Rust.

### 1. [`one-row-cross-join.md`](one-row-cross-join.md) — closes [#320](../archive/archived-tickets.md#t320) — state: done — PR #208

A cross join with a side of at most one row joins the inner-join cluster beside it: the one-row
relation gets an edge of selectivity 1 to every other, DPhyp places it, and disassembly rebuilds a
`GpuCrossJoin`. tpcds q23 crosses `max_store_sales` onto `customer` instead of `store_sales ⋈
customer`. CPU only; the corpus made again at all five modes.

## Chain Q (base: master)

The prototype's optimizer ported into the GPU engine, under `optimizer-port-design.md`: nothing
breaks or gets worse, and at most the prototype's ratios are repeated. A rule is two tasks, the
rule merged dark and its enabling task that turns it on in the opt cells. Specs come in two
batches; a task without a spec stays blocked until its spec is frozen.

### 0. [`optimizer-port-design.md`](optimizer-port-design.md) — port-specs — closes no ticket — state: completeness approved

No code: the design, the first batch of specs, tickets #322 and #323, and this chain on the board.

### 1. [`df-guards.md`](df-guards.md) — closes [#322](../tickets/df-upgrade.md#t322), [#323](../tickets/df-upgrade.md#t323) — state: blocked(new)

The sort barrier that keeps DataFusion from pushing a sort below a join (#322) and the direct
reading of a chunk's NULL count (#323), with their corpus lines and upstream checks.

### 2a. [`prototype-widths.md`](prototype-widths.md) — closes no ticket — state: blocked(new)

The prototype prices the written plan in the engine's widths, lanes, rounding and scan names; the
reference's mechanics; the written stage.

### 2b. [`prototype-stages.md`](prototype-stages.md) — closes no ticket — state: blocked(new)

The prototype's driver runs filters in flight, rule R, the guard and the default mark; q20's
condition 1 or 3; stages F, O and OF.

### 2c. [`prototype-probe.md`](prototype-probe.md) — closes no ticket — state: blocked(new)

Lost builds run first in the prototype, with the bound and q20's condition 2 if chosen; stages OPF
and stop.

### 3. [`opt-identity.md`](opt-identity.md) — closes [#306](../tickets/testinfra.md#t306) — state: blocked(new)

`OptimizerKnobs`, the empty optimizer component, variant identity, the decision log's type, the
answer rule, the bytes and coverage checks, the base-SHA gate without `.opt`.

### 4. [`build-gate.md`](build-gate.md) — closes no ticket — state: blocked(new)

First the swap of an unstarted scan on a device; then the build gate, `BuildDone`, the observer,
the override and the executed mapping, mock-tested. Nothing is turned on.

### 5. [`key-stats.md`](key-stats.md) — closes no ticket — state: blocked(new)

First the device call measured against the export; then `KeySummary` on both backends.

### 6. [`filters.md`](filters.md) — outline — closes no ticket — state: blocked(new)

The candidate, lift and NULL rules in flight on the written plan; dark. Needs 2b, 5 and 8.

### 7. [`filters-on.md`](filters-on.md) — outline — closes [#16](../tickets/optimizer.md#t16) — state: blocked(new)

`filters` on in the opt cells, held to stage F.

### 8. [`table-stats.md`](table-stats.md) — closes no ticket — state: blocked(new)

`analyze` and `analyze --exact`, the catalog, the sidecars (sf1 exact and HyperLogLog, sf40,
pbench), the composite lists, the footer range reader and cache, `stats.py` on format 3.

### 9. [`estimator.md`](estimator.md) — outline — closes no ticket — state: blocked(new)

Cardinality and cost in Rust, equal to the reference's per-node estimates; the per-statistic
lookup; the non-refusing sizing; q20's condition 1 if chosen. Nothing reads them. Needs 2b and 8.

### 10. [`wiring-split.md`](wiring-split.md) — closes no ticket — state: blocked(new)

The wiring module in `plan`, the split of `keyed_join`, `JoinWiring::swapped`, `wired_cross`,
`plan::partition`, the remap of the loaders and of the optimizer's tree; no plan changes.

### 11. [`clusters.md`](clusters.md) — outline — closes no ticket — state: blocked(new)

Clusters, walls, conflicts and rule R, `unwire` and the re-wire check of every hash join, with the
cluster text equal to the reference's. Needs 9 and 10.

### 12. [`join-order.md`](join-order.md) — outline — closes no ticket — state: blocked(new)

`peacockdb_dphyp` over GpuNodes, orientation, disassembly, sizes, the fallback, the guard, q20's
condition 3 unless 1 is chosen, the planning budget, `test_conflicts` ported; dark.

### 13. [`order-on.md`](order-on.md) — outline — closes [#20](../tickets/optimizer.md#t20) — state: blocked(new)

`order` on with filters in flight, held to stages O and OF; the HyperLogLog pass. Needs 7 and 12.

### 14. [`multi-plan-runs.md`](multi-plan-runs.md) — closes no ticket — state: blocked(new)

Sections of several plans, the plan ordinal in records, sums over plans, the benchmark's opt arm
with `plans=[…]` and the paired statistic.

### 15. [`gpu-session.md`](gpu-session.md) — closes no ticket — state: blocked(new)

The production device session and its CPU twin, `plan_and_run` with no pre-run yet, the CLI on it
with its switches. Needs 4, 8 and 14.

### 16. [`probe-first.md`](probe-first.md) — outline — closes no ticket — state: blocked(new)

The lost test, the pre-runs with their pruning, bound and failure rule, inside `plan_and_run`; the
opt cells and the opt arm moved to it; dark. Needs 2c, 13 and 15.

### 17. [`probe-first-on.md`](probe-first-on.md) — outline — closes no ticket — state: blocked(new)

`probe_first` on in the opt cells, held to stage OPF; q20's condition 2 if chosen.

### 18. [`kept-builds.md`](kept-builds.md) — conditional, outline — closes no ticket — state: blocked(new)

Device state that survives a plan change, `GpuMemorySource`. Written only if the design's trigger
opens.

### 19. [`stop-resume.md`](stop-resume.md) — conditional, outline — closes no ticket — state: blocked(new)

A driver that stops, keeps finished builds and hands them on. Written only if the trigger opens.

### 20. [`replan-on.md`](replan-on.md) — conditional, outline — closes no ticket — state: blocked(new)

The adaptive loop, `replan` on. Written only if the trigger opens.

### 21. [`time-session.md`](time-session.md) — outline — closes no ticket — state: blocked(new)

The H100 session of design section 5.4, measurement only. Needs 17 (20 if it runs).

### 22. [`port-close.md`](port-close.md) — outline — closes [#301](../tickets/optimizer.md#t301) — state: blocked(new)

Cures of what the session found, the end default, pages, the reference's fate, the tickets' ends.

## Chain S (base: master)

ClickBench in the correctness corpus and the benchmark.

### 1. [`clickbench.md`](clickbench.md) — closes no ticket — state: done

`hits` prepared once by DuckDB into `clickbench.sf1` (10M rows) and `clickbench.sf10` (the full
set), served from S3; the 43 queries in the corpus on CPU and GPU, refusals declared; the first
sf10 benchmark run. The engine does not change.

## Chain R (base: master)

Chain R makes a batch of queries read each table once, or as few times as device memory allows.

### 2. [`fused-plan.md`](fused-plan.md) — closes no ticket — state: done

A CPU script that plans one fused batch for all of TPC-H, and one for all of TPC-DS, from the sizes
that the H100 recorded at sf40. It shares the loads, replaces filters by bitmasks, and splits the
queries into clusters where memory does not fit. Output: text plans, HTML pages, a short report.

### 3. [`fused-exec.md`](fused-exec.md) — closes no ticket — state: building

A CPU executor on polars that runs the plans of `fused-plan` on real data: TPC-H and TPC-DS at
sf40, ClickBench at sf10. It checks each answer against DuckDB's, and the rows of each node against
the H100's recordings. Output: the checks, the measured sizes, a short report.

### 4. [`mask-join.md`](mask-join.md) — closes no ticket — state: approved to build

The device time of a hash join after a filter that copies and after a mask, on an H100 with cuDF
25.02, at selectivities from 0.01 to 0.99. Output: the program, the committed run, its checks, a
short report, and the result in the fused-plan report.
