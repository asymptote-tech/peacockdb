# exec_model — the Python prototype

A model of the engine's execution model and a join-order optimizer over the engine's own plans,
run on pandas. Not production code. Why it has the shape it has is [`design.md`](design.md),
every rule the optimizer applies is [`optimizer.md`](optimizer.md); this page is how to work with
it.

## Environment

- **The build image.** On dev, verda and CI every command here runs in the build image, through
  `scripts/build-test.sh -- <command>` ([`build-test.md`](../../llm-wiki/build-test.md), "Build
  and run"). Its venv is Python 3.13 with pandas 3.0.6 and pyarrow 25.0.1 (numpy comes with
  pandas), and its DuckDB is 1.5.4, the GitHub release build (08e34c447b) every golden is
  generated with: the dsdgen column types drift between releases, and another build may write
  other parquet bytes. The image sees the tree alone, so a path a command names must be inside it.
  A variable reaches the image by name, `--pass-env NAME`; `UPDATE_CANONICAL` and `PCK_SHARD` pass
  by themselves. Files that need pandas or pyarrow fail rather than skip without them: a skipped
  operator suite reads exactly like a passing one.

  ```
  scripts/build-test.sh -- python3 -c "import pandas, pyarrow; print(pandas.__version__, pyarrow.__version__)"
  ```

- **shad-gpu**, which has no Docker, is the one host that runs them with its own `python3`:
  3.13.15 with pandas 3.0.6 and pyarrow 25.0.1. There the corpus oracle finds DuckDB 1.5.4 by
  `DUCKDB`, else `duckdb` on the PATH.

- **The sf1 tables**, `testdata/{tpch,tpcds}.sf1`, from `testdata/generate_testdata.sh`
  ([`build-test.md`](../../llm-wiki/build-test.md) has the recipe). Only the dataset and corpus
  tiers read them.

## DPhyp

The optimizer orders joins with the `peacockdb-dphyp` crate through its C ABI
([`peacockdb-dphyp/design.md`](../../peacockdb-dphyp/design.md)). Build the library and name it
with `PEACOCK_DPHYP_LIB`; every file that calls DPhyp refuses to run without it, naming the
build:

```
scripts/build-test.sh -- cargo build --release -p peacockdb-dphyp
export PEACOCK_DPHYP_LIB=$PWD/target-img-25.02/release/libpeacockdb_dphyp.so
py() { scripts/build-test.sh --pass-env PEACOCK_DPHYP_LIB -- python3 "$@"; }
```

`py` runs a file in the image with the library named; the commands below use it. The library
links against the image's glibc. One built on a newer system than shad-gpu's does not load there.

## The tests

Every test file runs on its own with `py <file>`, no pytest: `tests/harness.py` runs a
module's `test_*` functions, and its `bug_*` ones, which assert a known-wrong behaviour beside its
ticket, and provides `raises`. A test file's five-line header puts the repo
root on `sys.path`, so the relative imports resolve either way. Arguments select tests: a test's
full name selects it alone, any other word every test whose name contains it, and `-word`
drops those. `PCK_SHARD=k/n` (k from 0) takes every n-th test from the k-th. A selection that
matches nothing fails.

| tier | files | needs | where it runs |
|---|---|---|---|
| cheap | every `tests/**/test_*.py` but the fifteen below | pandas, pyarrow, `PEACOCK_DPHYP_LIB`; committed files only | `pipeline.yml`, cost-report job |
| dataset | `optimizer/test_stats_sidecar.py`, `optimizer/test_cardinality_corpus.py`, `engine/test_build_gate_corpus.py`, `optimizer/test_ordered_corpus.py`, `optimizer/test_rule_r_corpus.py`, `test_run_corpus.py`, `test_reference_corpus.py`, `test_reference_stages.py`, `test_reference_probe.py` | + the sf1 tables and DuckDB; `PEACOCK_DPHYP_LIB` for the last six | `pipeline.yml`, dataset-matrix (cuDF 25.02 leg) |
| corpus | `plans/test_engine_answers.py`, `optimizer/test_engine_dynamic_filters.py`, `optimizer/test_engine_reassembled.py`, `optimizer/test_engine_optimized.py` | + the sf1 tables, DuckDB, `PEACOCK_DPHYP_LIB` | `exec-model-corpus.yml`, manual dispatch; whole files on shad-gpu |
| manual | `optimizer/test_stats_embeddings.py`; `optimizer/test_call_cost_measured.py` | the embeddings cache, DuckDB and the built CLI (`PEACOCK_CLI`); the fetched sf40 record | by hand; the record check also in `exec-model-corpus.yml`'s call-cost job |

**Cheap.** One file, then the tier as CI selects it, in bash or zsh:

```
py scripts/exec_model/tests/engine/test_determinism.py
shopt -s globstar 2>/dev/null  # bash; zsh globs ** without it
heavy='test_engine_answers|test_engine_dynamic_filters|test_engine_reassembled|test_engine_optimized|test_stats_sidecar|test_cardinality_corpus|test_build_gate_corpus|test_ordered_corpus|test_rule_r_corpus|test_run_corpus|test_reference_corpus|test_reference_stages|test_reference_probe|test_stats_embeddings|test_call_cost_measured'
for f in scripts/exec_model/tests/**/test_*.py; do
  [[ $(basename "$f" .py) =~ ^($heavy)$ ]] || py "$f" || break
done
```

One test by its full name. The image has no pytest; on a host with it, pytest collects the same
files and selects by node id. Do not point it at the whole `tests/` folder: it would import and
run the corpus files, every query of them.

```
py scripts/exec_model/tests/engine/test_plan.py test_height_is_distance_to_root
```

**Dataset.** Seconds to a minute or two each. `test_stats_sidecar` reads every column the committed
sidecars (`testdata/stats/`) list through the reader, their recount being `peacockdb analyze`'s
(`stats::tests::recount`); `test_cardinality_corpus` compares every join's estimate with the golden
`testdata/goldens/<bench>/tp1-single.cardinality.txt` here, and `UPDATE_CANONICAL=1` rewrites it;
`test_build_gate_corpus` runs tpcds q66 at `tp4-single` under `Fidelity.ENGINE` to a `BuildDone`
per join; `test_ordered_corpus` orders every tpch and tpcds golden plan at every mode without
running it, the plan built and no final aggregate's groups split across lanes; `test_rule_r_corpus`
holds rule R's guard and wall and q20's conditions on their queries; `test_run_corpus` runs `run.py`
over three queries into a temp directory; `test_reference_corpus` makes one query per bench of the
reference's written stage again at every mode and compares it with the committed files byte for
byte, resumes a stage stopped short, and holds a default run to the committed goldens;
`test_reference_stages` does the same for one query per bench of stages F, O and OF, makes every
plan golden's `.ordered.txt` section again at plan time against the committed one, OPF's lines up
to its second order included, and counts the samples again with `gen_samples.py`, a few minutes;
`test_reference_probe` makes one query per bench of stages OPF and stop again at every mode against
the committed files, each mode running what its stage adds or reusing the stage it reads, as the
sample says.

```
py scripts/exec_model/tests/optimizer/test_stats_sidecar.py
py scripts/exec_model/tests/optimizer/test_cardinality_corpus.py
UPDATE_CANONICAL=1 py scripts/exec_model/tests/optimizer/test_cardinality_corpus.py
py scripts/exec_model/tests/engine/test_build_gate_corpus.py
py scripts/exec_model/tests/optimizer/test_ordered_corpus.py
py scripts/exec_model/tests/optimizer/test_rule_r_corpus.py
py scripts/exec_model/tests/test_run_corpus.py
py scripts/exec_model/tests/test_reference_corpus.py
py scripts/exec_model/tests/test_reference_stages.py
py scripts/exec_model/tests/test_reference_probe.py
```

**Corpus.** Each file runs the planned queries it applies to, from one mode's plan golden,
`PCK_MODE` (`tp4-single` by default), over whole sf1 tables against DuckDB: every one as planned
(124), those with a dynamic-filter candidate pruned (73), and those with a join cluster
disassembled and rebuilt (111) and reordered by DPhyp (111). A whole file is about a
process-minute per query at `tp4-single`, so run whole files on shad-gpu, in shards, and single
queries locally:

```
PCK_MODE=tp4-single PCK_SHARD=0/3 scripts/build-test.sh --pass-env PCK_MODE -- python3 scripts/exec_model/tests/plans/test_engine_answers.py
py scripts/exec_model/tests/optimizer/test_engine_optimized.py test_tpch_q3
```

The workflow runs the four files in three shards at `tp4-single`, its `filter` input passed as
the selecting argument. The other modes run by hand: tpch q8 and q9 at `tp4-rowgroup` take
eight to fifteen minutes each.

**Manual.** `test_stats_embeddings` generates tpch sf1 with external embeddings in a temp
directory — a minute or two and about 1.5 GB — and checks that `peacockdb analyze --exact` gives
the committed sidecar from it. It needs the embeddings cache (`testdata/fetch_embeddings.sh`),
which no CI host may fetch, and the built CLI, named by `PEACOCK_CLI`. The image sees the tree
alone, so the cache is the tree's own `embeddings-cache/`; shad-gpu names one kept elsewhere with
`PEACOCK_EMBEDDINGS_CACHE`:

```
scripts/build-test.sh -- cargo build --features rust-only -p peacockdb
export PEACOCK_CLI=$PWD/target-img-25.02/debug/peacockdb
scripts/build-test.sh --pass-env PEACOCK_CLI -- \
  python3 scripts/exec_model/tests/optimizer/test_stats_embeddings.py
```

`test_call_cost_measured` fits `optimizer/call_cost.py` to tpch sf40's calibration record and
asks that it order each query's modes as the device did: at least fifteen pairs whose measured
times differ by more than 10 %, none reversed. The record is not in git; it lives in the
`calibration` bucket by its sha256, which `testdata/calibration/records.sha256` pins, and the
fetch puts it in `testdata/calibration/tpch.sf40/records.tsv`, checked. The test fails naming
the fetch when the record is absent. With the bucket's credentials in this shell's environment,
through the image's aws CLI as CI's call-cost job does, or through shad-gpu, whose CLI is not on a
non-interactive ssh's PATH:

```
scripts/build-test.sh --pass-env AWS_ACCESS_KEY_ID --pass-env AWS_SECRET_ACCESS_KEY -- \
  scripts/calibration/fetch_record.sh tpch.sf40
AWS=/home/info/bin/aws scripts/calibration/fetch_record.sh --ssh shad-gpu tpch.sf40
py scripts/exec_model/tests/optimizer/test_call_cost_measured.py
```

## run.py: the corpus through the optimizer

`run.py` runs each (query, mode) twice over the sf1 tables, as planned and through the optimizer
(`optimizer/pipeline.py`), holds the optimized answer to the planned one, and writes what it did.
It checks the sf1 tables and loads DPhyp before any work. Every filter is optional: both benches,
every planned query, all five modes; `--jobs` worker processes, one task per (query, mode).

```
py scripts/exec_model/run.py --bench tpch --query q3 join-int --mode tp1-single --jobs 2 --out target-img-25.02/exec-model-run
py scripts/exec_model/cost_report.py --out target-img-25.02/exec-model-run
```

Under `--out`, by default `testdata/goldens/` here, it writes per bench and mode:

- `<bench>/<mode>.cpu.txt` — the optimized plan's run, in the engine's `cpu.txt` format, plus one
  field: each join in a cluster carries its cluster's id, `mj=MJ<n>`, before `output_rows`;
- `<bench>/<mode>.optimizer.txt` — what each rule did, worded to read without the code: a line on
  what the estimates are made of and one on the names; dynamic filters on the plan as written, each
  DPhyp call headed by its cluster's id (`MJ<n>: K relations, ordered before the run`), dynamic
  filters on the order DPhyp made (`dynamic filters after join order`), each replan (`replan K: the
  build of MJ<n>'s join on … came out R rows, est E (q-error Q)`), then `plan unchanged` or a line
  pointing to the plan's diff in `.plandiff.txt`; `nothing fired` where no rule ran. A call lists
  each relation `rN` by name with its rows (exact, est or measured), bytes per row and the NDV of
  its key columns, each edge (an aggregate's output bracketed and marked, a non-inner join's kept
  side, a residual's 0.2, a one-row relation's `one row crossed in, keeps every row`), the plan's
  order, DPhyp's and the oriented tree, each join's rows × the width of what is read above it
  (`join rA x rB`, a cross join's too), and C_out in bytes beside the plan's order's, priced by the
  same estimates. A filter block lists its candidates with their row-group spread, each scan by its
  alias with its row groups before and after and the build and key that pruned it, each build run
  first with what it is, its rows, bytes and clusters, and the replans inside its probes (`probe pN
  replan K: …`, `probe pN replan refused, …`);
- `<bench>/<mode>.plandiff.txt` — the plan text before and after the optimizer, as a unified diff
  (`plan diff` and its lines), or `plan unchanged`. It is out of `.optimizer.txt`, four fifths of
  whose bytes it was, so that the log stays small enough for GitHub to display;
- `<bench>/<mode>.optimizer.md` — the same run as a page: a `## <query>` section each; per cluster
  that changed order a table, `### <query> MJ<n>`, of the plan's order and each call that changed
  it — DPhyp before the run, a replan, a probe's replan of the part inside its build — by join tree,
  what changed it and C_out, the calls that kept the order named under it; a line per cluster that
  kept its order; `### <query> dynamic filters`, both passes' scans by alias, the build and key that
  pruned each, the keys and row groups. Trees are in words, the build in brackets, `(f)` a filtered
  relation, joins as SQL names them, a cross join as `cross join`:
  `[[nation (f)] join customer] left join orders`. GitHub's anchors are `#<query>`,
  `#<query>-mj<n>` and `#<query>-dynamic-filters`;
- `<bench>/<mode>.costs.txt` — the planned and the optimized run priced by the engine's cost
  function, the optimized cost's probe-plan and stopped-run parts, and how often each rule fired;
- `cost_report.html` — one page from every `.costs.txt` there, so a filtered run still renders
  the whole corpus. A row per query: per mode non-optimized | optimized | ratio, a ratio other
  than 1.00 linking to the query's section of `<mode>.optimizer.md`; the engine's own
  `-mini.cost.txt` figure at the mode the final ratio takes; DuckDB's `duckdb_cost=`; the final
  ratio, projected; rules fired, a line per mode where a multi-join was reordered, a dynamic
  filter applied or a replan ran, `<mode>: n MJ, k/t + k/t DF, r replans` — the multi-joins whose
  order a DPhyp call or a flip changed, in any call; per filter pass that applied one, the plan as
  written first, the filters that narrowed a scan out of those applied, a scan counted once per
  build that pruned it; the replans, probe plans' included — each linking to its lines of
  `<mode>.optimizer.txt`, every count in the hover. A part whose count is 0 is left out; a plan the
  log says changed with every part 0 reads `the plan changed` — a cluster rebuilt in its own order,
  its projections folded or reordered — and `nothing changed the plan` is
  only where every mode's log says `plan unchanged`. `cost_report.py` reads those counts and lines
  from the `.optimizer.txt` it links to, and renders the page again from the files alone; without
  `--out` it re-renders the committed page here. Its links are relative, to the files beside the
  page; with `--sha` they are those files at that commit on GitHub. CI's cost-report job renders it
  so from the committed files and, on master, publishes it beside the engine's report, at
  `https://asymptote-tech.github.io/peacockdb/join-optimizer/`. It renders without pandas, pyarrow
  or numpy, which `test_cost_report` checks with them blocked.

One `== <query>` section each (`## <query>` in the page), in the engine's registry order (its
`-mini.cpu.txt`); a query the planner refused has a `skipped:` line. A run without `--query` owns
its files and drops sections no query accounts for; with it, only its own sections change — the
rule `UPDATE_CANONICAL` and `PCK_UPDATE_SECTIONS` follow for the engine's goldens. A query that
raises, an optimized answer that is not the planned one among them, gets a `failed:` section, and
the run exits 1. Nothing compares the files with a previous copy.

The committed files are one whole run per bench under Python 3.13, pandas 3.0.6 and pyarrow
25.0.1, with the sf1 tables beside the tree. A batch's bytes are pandas'
`memory_usage(deep=True)`, so another pandas moves every cost line: regenerate in that
environment, and send exploratory runs elsewhere with `--out`. Python 3.13.0 and 3.13.15 give the
same bytes.

```
py scripts/exec_model/run.py --jobs 16
```

A whole run is 620 (query, mode) runs. The committed one ran on a 12-core, 15 GiB host in one
invocation at `--jobs 1`: 5 h 20 min, at most 7.7 GiB resident (`time -v`), the host's available
memory never under 4.2 GiB. tpcds q25's and q29's tp4 sections and the twelve tp4 `.optimizer.txt`
and `.optimizer.md` files come from a run on a second host, which reproduces every other file byte
for byte. At `--jobs 16` on shad-gpu's 22
cores, 600 runs took 15:59. The tail is one task, tpch q9 at `tp4-rowgroup`, whose planned run
takes about 17 minutes alone (20 on the 12-core host); the optimized one takes 27 seconds.
A worker peaks at about 8 GB (7.7 GiB in the committed run); size `--jobs` to free memory over that.

### `--reference`: the stages the optimizer's port is measured against

```
py scripts/exec_model/run.py --reference --stage written --bench tpch --jobs 2
py scripts/exec_model/run.py --reference --bench tpch --query q3 q9      # their sections again
py scripts/exec_model/run.py --reference --stage OF --bench tpcds --jobs 1
py scripts/exec_model/run.py --reference --stage OPF --jobs 4             # then --stage stop
```

`--reference` writes `testdata/reference/<bench>/<stage>/` here (or under `--out`) and nothing
else: no golden, no `cost_report.html`. Its runs are under `Fidelity.ENGINE` (`fidelity.py`): a
batch priced in the engine's widths (`plans/widths.py`), rows laned by the engine's hash
(`operators/murmur3.py`), and the empty cases as the engine's driver has them. The optimizer's
rounding and numbering (`optimizer/join_order.py`) sit behind the same switch, reached from an
`ordered(…, fidelity=)` call; the written stage orders nothing. `--stage` names one stage and
runs only it; `written`, the default, is the plan as written run to its answer. Per mode,
`<mode>.cpu.txt` is the run in the engine's format and widths; `<mode>.costs.txt` has the goldens'
five lines (the written stage runs no probe and stops nothing) and `pandas`, the same run in
pandas' bytes.

Stages F, O, OF, OPF and stop are made over `written`, which must be there
(`optimizer/stages.py`, `optimizer.md`, "The reference's stages"): F runs the written plan with
filters in flight, O the plan ordered under rule R, q20's condition and the guard, at `tp1-single`
only, and OF that order with filters in flight; none of the three replans. OPF is O with the
builds O's order lost run first under a bound, their pruning and figures, O again over them, and
filters in flight; stop is OPF replanned at a build more than twice off (`optimizer.md`, "Lost
builds first (OPF)" and "The stop"). OPF reads OF's sections and stop OPF's, which must be there
too: a query that runs nothing first, or whose pre-runs leave O's plan, reuses OF's run, paying
the pre-runs; one that ran nothing first and stops nowhere reuses OPF's. Stop writes its
`.costs.txt` alone. Their `.costs.txt` prices the written stage's run as
`planned` and theirs as `optimized`, pre-runs and stopped runs in it and on the `probes` and
`stopped` lines, and its `fired` line counts filters fired, scans pruned, clusters reordered,
clusters walled and guard reverts, then pre-runs (OPF, stop) and stops (stop). In place of a `.cpu.txt` they write what
they decided: `.ordered.txt`, per cluster its relations by loader ordinal, rule R's verdict
(`written` for F, which orders nothing), the sets asked and not counted, their columns in schema
order, the condition, the order over the ordinals, then the guard's costs (O, OF), each node's
estimate (rows, width, NDV and NULL share per column, its default predicates) and the plan where
it is not the written one; OPF's then each candidate, its pairs and the build reaching each, the
verdict, each pre-run's plan, estimated cost against the bound, rows and measured figures, the
scans pruned, and the second order; `.survivors.txt`, per `BuildDone` its build, key, estimated and true
rows, whether anything outside the builds had started, and each scan of its probe region, started
or not, with its survivors or why it was not swapped (`untouched` for O, which filters nothing).
`.ordered.txt` is made at plan time, so `test_reference_stages.py` makes it again from every plan
golden and compares. Each answer is held to DuckDB's committed one (`plans/answers.py`,
`held_to_duckdb`); one that differs is a `failed:` section unless `differences.txt` names it. Stage
F's list does not take `answer`, because the engine's tests read it and refuse the line.

`inputs.txt` records, per section, the digests of what it was made over — its plan golden's
section, the statistics sidecar's counts (not its footers' hash or how a count was made),
`cost_model.conf`'s categories, the columns' samples where a stage reads them, and, for a stage
made over another, that stage's section, and the sections a stage reuses (OPF's of OF, stop's of
OPF) — and the
code's beside them, which is not an input. A run resumes: each section is written as its run ends,
and one whose recorded inputs equal the present ones is kept, so a stopped run started again does
only what is left; `--query` makes its sections again whatever they record. `differences.txt`, kept
by hand, names what a stage does apart from the engine, a line each, in the grammar the docstring of
`reference.py` states. `test_reference.py` is red on a stale section,
`test_reference_cost.py` holds the written stage to the engine's `-mini.cpu.txt` node by node less
each side's batch overhead and lane by lane, and `test_reference_corpus.py` makes a sample again
byte for byte.

The engine's Rust tests compile stage F in, so a change to it can turn them red:
- `every_opt_cost_is_stage_f_s` and `no_fewer_filters_fire_than_in_stage_f`, in
  `test_corpus_goldens`;
- `the_compiled_reference_holds_stage_f_s_counts`, in peacockdb-core's unit tests;
- parity, in the tpch and tpcds `cpu_opt_` cells of `test_cpu_corpus`.

## What is here

One folder per component: `engine/` the runtime, `operators/` the pandas-backed operators,
`plans/` an engine plan's text turned into the prototype's tree, `optimizer/` statistics,
estimates, cost and the rules that change a plan. `errors.py` sits at the root, since all four
raise from it. The tests mirror the folders under `tests/`; `harness.py`, `corpus.py` and
`rescan.py` serve more than one and sit in `tests/` itself, and `tests/engine/mocks.py` holds the
driver tests' mock executors.

| File | Holds |
|---|---|
| `engine/layout.py` | `NodeKind`, `KeyDistribution`, `SortOrder`, `BatchLayout`, `PartitionLayout` |
| `engine/batch.py` | the `Batch` value type and `CallStats` |
| `engine/executors.py` | `Executor` plus the seven executor traits and `LaneEvent` |
| `engine/forwarder.py` | `BatchForwarder` and the merge / union / interleave mappings |
| `engine/node.py` | `GpuNode`, `NodeExecutors`, `ExecutorBackends`, `BackendSelector` |
| `engine/plan.py` | heights, left-to-right order, whole-tree structural validation, which limit lowering applies |
| `engine/accounting.py` | `ResidentAccountant` — the resident formula, the cached-delta executor total, and the budget trip (`ResidentBudgetExceeded`) |
| `engine/limit.py` | `RowInterval`, `RowRange`, and the per-batch decision behind the two lowerings |
| `engine/runtime.py` | per-node queue state and one lane's view of its inputs |
| `engine/single_partition_driver.py` | one lane of one lane-scoped node |
| `engine/partitioned_driver.py` | everything cross-partition, and the events it tells the scheduler: a readiness index, a join lane leaving build, a limit satisfied; under `Fidelity.ENGINE` the build gate (`build_gate_open`: a join's lanes take their build only once every build lane has a batch or is done) and `remap`, a scan's executors rebuilt over a new mapping |
| `engine/scheduler.py` | which node runs next — `executor/driver/scheduler.rs`'s interface: events in, `pick() -> Pick{run, prefetch}` out, holds as counters; with the `prefetch` policy the pick also names unheld source lanes to fetch ahead |
| `engine/adaptive.py` | the adaptive loop's events: a driver that reports each join's `BuildDone` before it sets a build (true rows, bytes, key NDV) — and `BuildExceeds` where a build passes its cap — to a hook that may stop the run with the build left queued; a stopped run's `extraction` — the build just done and those set but not probed, where nothing else has started; the observer, handed each `BuildDone` and the build's frames by lane, and `swap`, an unstarted scan of the join's probe region given a new mapping on every lane |
| `errors.py` | `PlanError`, `DriverError`, `ResidentBudgetExceeded`, `EnginePlanFormatError`, `StatsError` — what each failure class means |
| `operators/frame.py` | the pandas batch, and the rules that keep pandas inside cuDF's vocabulary |
| `operators/expressions.py` | the expression IR — what `cudf::ast` accepts, plus a LIKE against a column, which DataFusion answers and the device refuses |
| `operators/aggregates.py` | an engine plan's aggregates run as the plan decomposed them (`PlanAggregate`): its init and merge calls over expressions — Welford's `m2` and `merge_m2` among them — grouping sets with DataFusion's id, and its `final` expressions |
| `operators/source.py` | the loader and the row-group → (partition, batch) policy; an engine scan's real row groups as row ranges, a batch's bytes fetchable ahead of its decode (read once either way); a memory source's lane, its one kept batch |
| `operators/exec_ops.py` | filter, project, sort, an engine plan's aggregate, unload |
| `operators/accumulators.py` | coalesce-all, limit, re-batch, an engine plan's aggregate-batches, accumulate-and-sort, merge-sorted |
| `operators/partition_ops.py` | the hash scatter |
| `operators/murmur3.py` | the engine's lane hash, comet's murmur3 at seed 42 with its three departures, vectorised, each key encoded by the type the plan declares; what an engine plan's scatter lanes rows by behind `Fidelity.ENGINE` |
| `operators/join_types.py` | `JoinType` in the fbs vocabulary, and the two facts the executors read: every probe streams, five types finish |
| `operators/joins.py` | the pandas join backend — the hash join and the nested loop at all nine types, and the cross join, each answering a call as the device's join session does; their positional forms for engine plans, and what each type emits before its projection |
| `operators/nodes.py` | `GpuNode` implementations wiring the operators into plans; the builders an engine plan's nodes need — its scan, positional joins, plan-level aggregates — and the layouts they declare |
| `operators/validation.py` | the checks a node's `_validator` is composed from with `all_of` — what it needs of its children's layouts. The method is abstract on `GpuNode` (`node.py`) and implemented once, on `PandasNode` (`operators/nodes.py`), which just runs that validator |
| `operators/injection.py` | `LayoutInjector` — rewrite a plan's partitioning, batching and hash placement |
| `plans/engine_plan.py` | the engine planner's `<mode>.plans.txt` goldens read back into trees, and `plan_text` writing one back — node lines and refusals, field values verbatim, the schema as (name, type) pairs with names unquoted; `GpuMemorySource`, the prototype's own kind the engine does not have yet, is read too |
| `plans/engine_expr.py` | the engine's expression text parsed back into a syntax tree and rendered again (`expr_text`) — `plan_text/expr_text.rs` both ways; a literal stays text, since the rendering does not print its type |
| `plans/engine_ir.py` | a node's expression fields in the expression IR — ordinals resolved to frame names (`name@ordinal` where a schema repeats a name), each literal typed by what it meets; a zoneless timestamp of any unit is one datetime64 |
| `plans/engine_nodes.py` | an engine plan tree built as a prototype plan, one engine node to one prototype node; each output named by its node's schema; a hash join's fanout from the estimate, where one is given; a `GpuMemorySource` from the frames `tables.materialized` holds, laid out as they were made |
| `plans/engine_run.py` | a prototype run of an engine plan — `run_plan`, read as one answer or by lane, under `CORPUS_BUDGET` for a corpus query — rendered as the engine renders its own (`cpu.txt`): node lines, a clustered join's `mj=`, `output_rows`, per-lane `in_rows`/`batch_rows` |
| `plans/tables.py` | the generated parquet tables as an engine plan's scans read them, decimals as float64 and dates as datetime64; a scan's columns read once per `ParquetTables`, since a replan builds every scan again |
| `plans/goldens.py` | where the engine's goldens and this prototype's live, the five modes they are named by, the engine's plan goldens of every sf1 dataset, pbench's included, the `== <query>` sections every golden is cut into, and the anchor GitHub gives a page's heading |
| `plans/cost_model.py` | the engine's cost function (`test_support/cost_model.rs`) over a run in the `cpu.txt` format, by `testdata/cost_model.conf`, read, summed and rounded as the Rust is; `GpuMemorySource` free, outside the conf |
| `plans/answers.py` | two answers to one query compared as strictly as SQL allows — a multiset, the ORDER BY columns by position, money within a tolerance — and the queries whose LIMIT leaves which rows open; `held_to_duckdb`, a run's answer against DuckDB's committed `duckdb-result.txt`, a table read at the plan's declared types, a fingerprint compared as `fingerprint.rs` compares one |
| `plans/widths.py` | a batch's bytes in the engine's widths (`type_structural_size`) and the overhead a batch boundary adds, which the cost test takes out of each side |
| `optimizer.md` | every rule the optimizer applies and when — dynamic filters, clusters and TES, the cost DPhyp is given and the selectivities in it, orientation, disassembly, replanning — each with the function that applies it, and its constants |
| `optimizer/dynamic_filters.py` | dynamic filters: which joins can prune a fact scan's row groups (on the engine's plan a build with a filter and no join, on DPhyp's order one with a filter, a join or both; the key lifted through hash joins of any type and every branch of a union to an ordered scan column; a join that equates NULLs pruning nothing by a build key holding one), the probe plan — the build side itself, whose lanes the main plan then reads as a memory source, so the side is read once — nested builds probed innermost first, the host reducer, and the replan that re-maps each pruned scan as the engine's partitioner would |
| `optimizer/stats.py` | table statistics for the estimator — NDV and strings' mean length from the committed sidecar (`peacockdb analyze`), rows, min/max and nulls from the footer over the row groups a scan reads; a sidecar that is missing or no longer matches its file is refused |
| `optimizer/observed.py` | the NDV of an intermediate result: a materialized build side's from per-lane counts — exact where the lanes are hashed on the counted columns, bounds otherwise — and a stream's cap |
| `optimizer/estimator.py` | filter selectivity from NDV, min/max and nulls — equality as 1/NDV, a range as the share of evenly spaced values, bounds on one column merged, DuckDB's 20% where statistics cannot speak |
| `optimizer/cardinality.py` | every node's row estimate over an engine plan — column lineage and NDV carried up, a join over containment and the key domain its sides share, semi / anti / outer by the share of rows that match; a memory source is `known`, `measured` from its frames — true rows, NDV clamped into what the lanes' counts bound; a node a pre-run measured is in the `overlay`; `certainty`, whether a node's rows are counted, measured or estimated |
| `optimizer/cost.py` | C_out in bytes — each join's estimated rows times the width of what it passes on, a string by its mean length from the sidecar; a plan's estimated cost, every node's whole bytes weighted by the conf |
| `optimizer/join_order.py` | what DPhyp is asked of a set of a cluster's relations — its rows by `cardinality`'s formulas in one canonical order, a non-inner join's by its type, a one-row relation's as a product, and its C_out bytes, infinite for a cross product of two larger relations — the orientation pass: each inner join's cheaper build, a cross join's one-row side, a non-inner join's the plan's, the build priced at 1 + `copies` × the probe's batches, which no longer prices a copy and stays because pricing the build as the session holds it measured worse (tpch q9; #294), a probe shuffled onto the join's lanes cut once per lane — and `optimize`: every cluster of a plan reordered by DPhyp on C_out, oriented and disassembled |
| `optimizer/rule_r.py` | the order behind the reference's switch: each cluster ordered by DPhyp unless rule R walls it for a statistic the sidecar lacks, the key sets asked and not counted, q20's condition, and the guard keeping the written plan where the ordered one prices dearer |
| `optimizer/in_flight.py` | dynamic filters in flight: the `AdaptiveDriver` observer that reduces a build's keys at its `BuildDone`, keeps the row groups each candidate's scan can meet and swaps its mapping, recording every build and the fate of each scan of its region |
| `optimizer/samples.py` | the string columns' samples (`testdata/stats/<bench>.sf<N>.samples`, `gen_samples.py`): a `LIKE`'s share of a column's rows read from its sample, and the samples' digest |
| `optimizer/stages.py` | the reference's stages F, O, OF, OPF and stop: each run under `Fidelity.ENGINE`, with no replan but stop's, what it decides at plan time (`.ordered.txt`), its builds (`.survivors.txt`) and its `fired` line |
| `optimizer/probe_first.py` | lost builds first: the lost test, each pre-run planned, priced against the bound and run, its plan-time pruning and its measured figures over the estimates |
| `optimizer/replan.py` | the adaptive loop: a build further than `threshold` times off its estimate stops the run, every build made so far becomes a memory source, the plan is optimized again with their sizes known and run by a new driver; a replan that would run started work again is refused. A `Planner` says how each plan is estimated, ordered again and observed. `WithMaterialized`, the tables such a plan reads its memory sources from |
| `optimizer/call_cost.py` | the cost of one device call by kind, `fixed + slope × volume`, fitted from the benchmark's calibration record — what lanes and batch size would be chosen by where C_out sees no difference; no rule reads it yet. The record is fetched into `RECORD` (above) |
| `optimizer/dphyp.py` | DPhyp from the `peacockdb-dphyp` crate through its C ABI (`ctypes`): the library by `PEACOCK_DPHYP_LIB`, refused without it; the tree as disassembly takes it |
| `optimizer/multijoin.py` | a cluster of joins as DPhyp takes it in — inner and non-inner ones, each join then one edge on its TES where one is non-inner, and, where none is, the cross joins beside them whose side `at_most_one_row` holds for and no key or residual reads — relations, a one-row edge from each one-row relation to every other, edges between relation masks, every column an identity `(relation, ordinal)`; `clusters` finds them all, nested ones included, and `named` gives each its id, `MJ<n>`, on every join it holds |
| `optimizer/conflicts.py` | conflict detection for non-inner joins: each join's TES by CD-A, from the `assoc`, `l-asscom` and `r-asscom` tables, and the edges a join of two sets applies |
| `optimizer/disassembly.py` | a join order back into an engine plan — type, keys, residual and projection from the MultiJoin's identities, a non-inner join mirrored where its kept side probes, a `GpuCrossJoin` where only one-row edges cross, the root on the plan root's hash or its one lane, wiring as the translator derives it; `baseline` is the order the plan already has, `join_type_of` a join's type from its two sides |
| `optimizer/pipeline.py` | the optimizer end to end over one plan — clusters named, each table the plan reads more than once numbered, dynamic filters, DPhyp and orientation with the probes' builds known, dynamic filters again on that order, each probe plan run adaptively, then the adaptive run — and its report; each mode's lanes and batching, by name |
| `optimizer/report.py` | what the optimizer did to a plan, as data: dynamic-filter candidates, pruned scans and the builds probed, each DPhyp call (the cluster's id, each relation's name, rows, width and key NDVs, the edges, the sets priced through the cost callback, its budget, the plan's order, the tree, the chosen joins and the plan order's C_out, the flips, the non-inner joins' types), each replan — its miss, the builds kept and what they are — and refusal, the plan text before and after; `fired`, how often each rule acted |
| `optimizer/fired.py` | `Fired`, those counts, apart so that `cost_report.py` reads them back without pandas |
| `optimizer/names.py` | how the report names a relation — its table, `(f)`, `agg(…)`, a memory source, `t#2` for the plan's second read of a table — which a call keeps until the relation itself becomes a memory source, a join tree in words, the build bracketed, and a missed join's words |
| `optimizer/report_text.py` | that report as a `.optimizer.txt` section |
| `optimizer/report_md.py` | that report as a `.optimizer.md` section, the page's preamble, and the headings other pages link to |
| `run.py` | the corpus through the optimizer, [above](#runpy-the-corpus-through-the-optimizer) |
| `fidelity.py` | `Fidelity`: whether a run is the prototype's own (`PANDAS`, every default) or the engine's — its widths, lane hash, empty cases, rounding and relation numbering (`ENGINE`, the reference's) |
| `reference.py` | the reference's stages under `testdata/reference/<bench>/<stage>/`, what `run.py --reference` writes: each section's run in the engine's widths, its costs and pandas' beside them, the inputs it was made over and the resume they decide, `differences.txt` read, and a run's nodes less their batches' overhead |
| `cost_report.py` | each (query, mode)'s costs as a section of `<mode>.costs.txt` and back; each `.optimizer.txt` section's changed multi-joins, filters applied per pass, replans and the lines of their blocks, and whether the plan changed; and `cost_report.html` rendered from those files, linking to them |
| `tests/corpus.py` | the tests' default budget, the generated datasets found or the generator named, DuckDB's answer to a query's text, and an engine `cpu.txt` golden's rows per node |
