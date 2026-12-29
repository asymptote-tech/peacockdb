# peacockdb architecture

The code is authoritative: where this page and the code disagree, fix the page rather than the
reading, and say so.

Pipeline: SQL → DataFusion logical/physical plan → the engine's node tree
(`peacockdb-core/src/plan/`) → a recipe plan in the FlatBuffers vocabulary
(`flatbuffers/gpu_plan.fbs`) → the C++/cuDF executor, one node at a time. One tree runs on
either backend: `CpuBackend` relays a call to DataFusion, `GpuBackend` makes it through the
C ABI.

A **lane** holds a *stream of batches* rather than one resident table, and that is the whole of
why the engine is shaped this way. Load → filter at 1% selectivity → aggregate into few groups materializes
the whole scan before the filter runs if a lane is one table; with batches only the aggregate's
state stays resident, so the query fits a budget the table does not.

## Contents

[Planning](#planning) · [The node set](#the-node-set) · [Joins](#joins) ·
[Execution](#execution) · [Prototypes](#prototypes) · [The wire format](#the-wire-format) ·
[Interfaces](#interfaces) · [Rehash and the comet hash](#rehash-and-the-comet-hash) ·
[C++ executor layout](#c-executor-layout) · [Column indexing](#column-indexing) ·
[cuDF options](#cudf-options) · [Node display](#node-display) ·
[Multi-GPU notes](#multi-gpu-notes-cudf-2602) ·
[Cost model and DuckDB's cost oracle](#cost-model-and-duckdbs-cost-oracle)

## Planning

`planner::plan()` takes DataFusion's physical plan, built at the target lane count by the
caller, and **translates** it into the engine's node vocabulary (`planner/translator/`). It is
`planner::plan_optimized` with every optimizer switch off (*The optimizer*, below), so it plans
the tree as written.
Translation, not annotation: a 1:1 wrapper carries
DataFusion's execution semantics along with it, and this model's semantics are different at
every node.

**It translates once, then sizes**, because the two halves define each other: a batch size
needs the tree it flows through, and the mapping needs a batch size. In the budgeted mode the
translation seeds every source with the smallest batch the mapping can express and is priced;
then `plan::remap_loaders` maps each loader again at the size the estimator solved for it. A
loader takes the target at its post-order position, which is the estimator's own order, and a
count of targets other than of loaders is a plan-time error. A target reaches a loader's mapping
and nothing else: lane counts come from row counts and pushed-down limits, never from the batch
size, so the tree's shape does not move. `planner/tests/remap.rs` holds the remap equal to a
second translation at the same sizes over every corpus query at `tp4-sized`. The other two
modes are the plan already.

What DataFusion is reused for is its planning, never its execution:

- physical expression planning and type coercion — the coercions it resolved and the
  decimal precision and scale it derived;
- per-aggregate state layouts — how many state columns and whether each is nullable
  (sum+count for avg, Welford's triple for stddev), read off `AggregateExpr::state_fields()`;
  the types are `PlanAgg::state_type`'s. The *split* is ours, since a batched lane needs a
  per-batch init and a merge whatever the lane count;
- grouping-set expansion, which arrives as an ordinary `__grouping_id` column;
- row-group pruning, which hangs off `ParquetExec`'s predicate. The NULL counts it prunes by are
  ours (`planner/parquet_nulls.rs`): a chunk whose footer records none counts as unknown, not zero.
  `stats`' footer cache reads them through the same decoder ([Table statistics](#table-statistics)).

The layer makes a conscious decision per DataFusion node kind, and an unrecognized one is a
plan-time error naming it — never a silent pass-through. Expressions are translated the same
way, kind by kind, into the engine's own IR (`plan/mod.rs`), because a column
reference is an ordinal into a child whose column order the engine decides. Ordinals rebase at
every node the layer inserts, so a per-branch cast project or an inserted merge shifts every
reference above it.

An aggregate's phases read different tables, and *The aggregate sequence* below says which.
An argument expression is valid against the input only, so it runs once, in the init,
and a merge reads state columns by reference. #55 and #56 were the old executor breaking this
rule: its final phase evaluated the argument again, over state, and the C++ found out at run time.

**Targeted unit tests are the coverage; the plan goldens are not.** One test per node kind,
per expression kind, per planner rule — the shuffle insertion, the limit lowering, the
aggregate split, the mapping, the small-table drop — each from the smallest plan that reaches
it. A golden over a whole TPC-DS query goes red when anything upstream moves and names a file
rather than a rule.

### The optimizer

`optimizer` is a component of its own (`optimizer/mod.rs`; the design is
`tasks/optimizer-port-design.md`). `planner::plan_optimized` takes its switches, `OptimizerKnobs` —
`filters`, `order`, `probe_first`, `replan`, all off by default. It returns the tree, its memory
model and a decision log. Where the optimizer's tree runs, it also returns the carried ordinals
(`Option<LoaderOrdinals>`), which the corpus observes a run by. The pipeline hands it the written
tree, sized, in every arm. It returns a new tree, none to keep the written one, or a `PlanError`,
and never panics. The written tree is sized before the order, since orientation reads its batch
counts. With `order` on it is sized without the budget's refusal (`estimate_unrefused`), since the
ordered tree may fit where the written tree does not. In the budgeted arm a tree it returns is sized
for itself: priced, and its loaders mapped again at its own sizes. An error, or a `PlanError` from
sizing or pricing its tree, is logged as `fallback error=<variant>`. Then the written tree, which it
never consumed, is priced instead. A tree the guard prices dearer comes back marked so, and the
written tree runs. Where the budget refuses the written tree and the ordered one fits, the ordered
tree runs. The log then says `refused plan=written`: the budget wins over the guard. `probe_first`
without `order` and `filters` is refused before the pipeline runs, to the caller. `order` is the one
switch that changes the tree. It orders each join cluster by DPhyp over the estimate's C_out,
orients each join, and rebuilds the chosen tree as GpuNodes. A cluster rule R walls keeps its
written order. The guard prices the written and the ordered plan by C_out and keeps the written one
where the ordered is strictly dearer. The facts are `cluster`, with the verdict and the order, one
`asked` per set asked, `guard` and `budget`. Without statistics it falls back.

**The decision log** is one text per optimized run, the same on every backend: a `rules=` header
naming the switches on (`rules=filters`, or `rules=none`), then one fact per line,
`<kind> key=value …`, ordered by kind, then by the scan's loader ordinal, then by text, never by
when it was made. Its reader parses a text back, and a round-trip test holds the two to each other.
The corpus commits one per `opt` cell (build-test.md, *Opt cells*).

### The cardinality estimate (`optimizer::estimate`)

The rules' rows and bytes: `Estimator` (`optimizer/mod.rs`, built in `optimizer/estimate/`) is the
exec-model prototype's estimator ported to equal it node for node. It is not the memory model's
estimate (*Batch sizing*), which prices a budget; this one counts rows, distinct values and NULLs
for choosing among plans. `order` plans by it: rule R, the costs of DPhyp's sets and the guard
read it, beside the parity target and the tests.

```
  tree ──► Lookups::gather          every scan: rows of the row groups its mapping reads,
     │       (footer cache, catalog)  each column's NDV (capped by the rows), NULLs, least and
     │                               greatest over those groups, its table's mean length
     ▼
  pass 1 ──► equi-join edges between base columns ──► classes (union-find)
  pass 2 ──► one Estimate per node, preorder: rows, a Column per output column, the marks
     │
     ▼
  at(i), join_bytes() (C_out), key_ndv / resolution / asks (rule 3, for DPhyp)
```

- **A scan's figures** are its row groups' footers: NULLs summed where every group counts them,
  bounds where every group records statistics, a group of no rows included, and every group
  holding a non-NULL row records bounds. Its NDV is the sidecar's, capped by the rows.
- **Two passes.** The first estimates every node with no class and keeps the equi-join edges
  whose keys are both base columns; the second joins those into classes, so keys of one class
  count once in a multi-key join's NDV and its domain.
- **A filter** keeps the share DuckDB's rules give it: an equality one value of NDV and nothing
  outside the bounds, a range the evenly spaced values it covers, bounds on one column merged
  before anything multiplies, an OR of equalities on one column its distinct values. What the
  statistics cannot speak to keeps 0.2 (0.8 negated), and its text joins the node's **default
  mark**, carried up through every node above without repeats. A `LIKE` with a literal
  pattern on a base column reads the column's sample instead, when the statistics carry samples
  (*Table statistics*), and marks nothing. A filter's columns thin by Cardenas' formula.
- **A join** spreads both sides over the larger of their key NDVs and the domain the two keys'
  ranges share; a key set of one table is rule 3's (counted, a key within 0.98 of the rows, bounded
  by the product, or unknown), keys of several tables the product capped by the side's rows. The
  type then picks the rows: inner, semi, anti, outer with the unmatched rows padded with NULLs.
- **Width and C_out.** A row is as wide as Arrow lays it out, a validity bit per column and a
  string's mean length; C_out is every hash, nested-loop and cross join's whole rows times its
  width, to whole bytes, summed. Every figure compares by `whole` (a half away from zero).
- **What it refuses**: `new` a node only a fused plan holds and a footer it cannot read;
  `join_bytes` and `row_width` a column type without a width. A table or column the catalog lacks
  or refuses is no error; its column is `lacking`, its NDV its rows, which rule R reads.

### Table statistics

`stats` is the component that counts a dataset's distinct values and samples its string columns
once, ahead of any plan, and serves them back with the footers' ranges (`stats/mod.rs`; the design
is `tasks/optimizer-port-design.md`, section 3.5). Four parts:

```
  peacockdb analyze <dir> [--exact] [--composites L] [--asked LOG]
        │  every <table>.parquet, flat columns, batch by batch
        ▼
  testdata/stats/<dataset>.json        exact         (sf1)
  testdata/stats/<dataset>.hll.json    estimated     (sf1, sf40)
  testdata/stats/<dataset>.samples     string columns' samples (sf1)
        │
        ▼
  StatisticsCatalog::open(sidecar, dir) ── fingerprint per table, checks per entry
  FooterCache::ranges(file, column)     ── rows, NULLs, min/max per row group;
                                           a file's group rows and flat columns
  Samples::open_beside(dir)             ── a LIKE's share of a column
        │
        ▼
  planner::PlanStatistics { catalog, footers, samples } → Estimator, plan_optimized
```

**`analyze`** reads each flat column of each table — a path without a dot, so list and struct
leaves, the vector columns among them, are never read, and one sidecar fits either embeddings
mode — and the sets of columns its benchmark's composite list (`testdata/stats/<bench>.composites`)
names, a set's tuples over the rows where none of its columns is NULL. Values are counted by
their encoding: an integer widened to 8 bytes, a float to a double with every NaN one value and
-0.0 as 0.0, bytes behind their length, a tuple as its columns' concatenation. `--exact` keeps
every value; the default keeps them up to 65,536 and then switches to HyperLogLog (14 bits,
DataFusion's estimator over XXH64), and holds its figure between bounds the footers prove: no
less than the largest `distinct_count` a chunk records, no more than the non-NULL rows and, for
an integer, date, timestamp or decimal column, its span. A set is held to its rows. Measured
against the exact counts at sf1, the bounded estimate is within 2.1 % on every column and set
of tpch and tpcds (`artifacts/table-stats/`). A file whose footer records no column orders is
refused: its bounds are the deprecated pair, which no reader can trust.

**Format 3** is the sidecar: `format`, the `method`, and per table its fingerprint — its rows
and the sha256 of a text of one line per flat column and row group, rows, NULL count and
min/max, rendered from the footer's typed statistics — per column its `ndv`, `method` and, for
a string or binary column, `avg_bytes`, its mean length to three places; per set its columns,
`ndv` and `method`. The prototype's `stats.py` makes the same fingerprint text, held to it by a
committed fixture (`testdata/fixtures/fingerprint.parquet`).

**The catalog** opens a sidecar against its data directory. A table whose fingerprint differs,
whose footer cannot be read, or which only one side has is listed and answers nothing; its
neighbours answer. An entry the footers contradict is dropped and listed: an NDV over its
non-NULL rows, under a chunk's `distinct_count`, over its range, or a set's over its table's
rows. Nothing is repaired or guessed. The corpus's opt cells open the committed sf1 sidecar and
assert nothing listed.

**The footer cache** decodes a file's footer once, keyed by path, through the same decoder as
the planner's NULL counts (`planner/parquet_nulls.rs`), so an absent count stays unknown, and
reads a flat column's range per row group by path, never by leaf name, a file's rows per row
group, and its flat columns in schema order, which name the sets rule 3 is asked for. A range says
whether its chunk records statistics at all: one that does not bounds nothing, even with no rows.
A bound the footer does not mark exact is no bound.

**The samples** are `analyze`'s second file, `<dataset>.samples` beside the sidecar: per top-level
string column of every table, tables by file and columns in footer order, a heading
`== <table>.<column> null_ppm=<n>` and 1,024 values at row `floor(i × rows / 1024)` in file order
(every row of a table under 1,024), `\`, newline, return and tab escaped, NULL as `\N`. A sample
is positional, so the file is the same on every run over the same data, and a test recounts the
committed sf1 files byte for byte. `analyze` counts and samples before it writes either file, so a
table it cannot sample leaves the sidecar, the samples and the composite list as they were.
`Samples` opens one beside the data or at a path; a missing or malformed file fails the opening. Its
share of a `LIKE` is the sampled non-NULL values the pattern matches (`%` any run, `_` one
character, case-sensitive), at least 1/2,048, `1 − s` for `NOT LIKE`, times one less the whole
column's NULL share.

`PlanStatistics` carries the three to the estimate (*The cardinality estimate*), which reads all
of them; `plan_optimized` hands them to the optimizer, where `order` reads them. The filter in
flight reads the cache when it is made. A CPU opt cell passes its dataset's committed sidecar and
samples, each opened once per test binary, and a footer cache of its own.

### Modes and knobs

Two knobs, and five modes over them; the optimizer's switches are another set, beside these
(*The optimizer*). **Lane count** is `target_partitions`. **Batching** is an
enum rather than a magic target value, and it is two enums because a mode asks for a shape
before there is a number: `BatchSizing` is what a mode names, `Batching` what the partitioner
gets — `Off` one batch per chunk, `PerRowGroup` one per row group, `Sized { target_batch_bytes }`
the estimator's number.

| Mode | Lanes | Batching | Budget |
|---|---|---|---|
| `tp1-single` | 1 | `Off` | no |
| `tp1-rowgroup` | 1 | `PerRowGroup` | no |
| `tp4-single` | 4 | `Off` | no |
| `tp4-rowgroup` | 4 | `PerRowGroup` | no |
| `tp4-sized` | 4 | `Sized` | **yes** |

There is no `tp1-sized`: at one lane a source takes essentially the whole budget, so the
sized form collapses to `Off` and the mode carries no signal. One mode sizes its batches from a
budget, and it records the tier in-band in its `--- memory ---` section since the label does not
carry it; the other four reproduce from the data alone. Every mode is still checked against the
budget: the planner refuses a plan whose certain accumulators exceed it (`planner/pipeline.rs`).

Even with batching off the loader declares `MultipleBatches` — no downstream node may assume
one batch per lane. The count is known at plan time, so saying so is available and is
[#170](tickets/optimizer.md#t170).

**The small-table rule is per region, and a region ends at the nearest shuffle.** A source
reading fewer than `planner::SMALL_TABLE_BYTES` drops to one lane even at tp4, measured in bytes
actually read — the parquet column-chunk total over the projected columns of the surviving row
groups. Rows would misjudge it both ways: a narrow table of many rows reads less than a wide
table of few, so the threshold is a property of the scan and the same table can be above it in
one query and below it in another.

The threshold is per dataset where the corpus plans. `test_support::small_table_bytes_for` gives
pbench `0` and every other dataset `planner::SMALL_TABLE_BYTES`: pbench's five tables are all
under 5 MB, so the rule as tpch and tpcds see it would plan every pbench scan as one lane — and
pbench exists to show the multi-lane shapes those two cannot reach. With it off, `fact` splits
across four lanes at tp4 and the one-row-group tables leave three of those four with no batch at
all, which is the shape a lane rule is wrong about.

Demoting a region changes the lowering, not a number, and the two halves of a shuffle answer to
different things. The `GpuMergePartitions` goes, since there is nothing to merge. The
`GpuEmitPartitions` stays whenever its consumer still wants n lanes hashed on its keys — a
small dimension table joins a four-lane fact table by emitting into four lanes, having merged
nothing — and goes only when the consumer is itself at one lane. So the two batching modes
differ in plan shape and not only in the loader's mapping, and a small dimension table is where
to look for the difference.

### The row-group mapping

The row-group → (lane, batch) mapping is computed at plan time by a pure policy function,
`plan::partition` (`plan/partition.rs`), over the survivors `planner/translator/scan_mapping/`
reads off the footers, and everything else consumes its output: the loader stores it verbatim,
the plan golden renders it verbatim as `partition_groups=[…]`, validation checks the declared
lane count against it. One fact, one owner; the translator and the remap of the loaders both
call it. The one mapping the policy never sees is a scan with no surviving row group: the
translator writes `[[]]` itself, and the remap keeps it.

Survivors split into `n` contiguous chunks balanced by row count — a chunk ends where taking
the next group would land further from its share than stopping does, rather than where the
share is first reached, which overshoots by a whole group. Within a chunk, consecutive row
groups pack greedily into batches while bytes stay under target; a single row group over target
is still its own batch, so the minimum granularity is one row group, and the planner produces a
plan for any non-empty survivor list. An empty one — a file with no row group, or a filter that
prunes every group — maps to one lane holding no batch, `[[]]`, never `[]`, which the validator
refuses as no lanes.

**A run can read less than the planned mapping.** A `RunObserver` can prune a load at a join's
`BuildDone` (*The scheduling rule*). The driver then cuts the surviving row groups into batches
with `plan::batch_shape`, from the planned mapping and the load's `Batching`. `Off` and
`PerRowGroup` partition the survivors again over the same lane count. `Sized` keeps each planned
batch less its dropped row groups, and drops a batch that becomes empty. With no survivor, every
lane is empty. The load's `partition_groups` stays the planned mapping. `RunReport` holds the
executed mapping where it differs, and run and benchmark text print it as `executed_groups=`.

**The balance bound holds for uniform row groups, and contiguity is why it is not universal.**
Max−min lane rows ≤ one row group is true of what a parquet writer emits — one group size per
file, a short last group — and tight there rather than loose. Row groups differing by orders of
magnitude within one file beat it, because a contiguous chunk cannot step over a large group to
balance around it. Contiguity is the stronger rule and stays; the bound is the property it buys
on real files, so it is asserted with that qualifier.

`bytes` is the parquet column-chunk total over the projected columns, not rows × a width
derived from types: a varchar's width is a property of the data and the file metadata already
holds it. Type widths are for columns the plan creates rather than reads.

### Batch sizing

`target_batch_bytes` is derived, not configured. The budget is what the hardware fixes; batch
size is how the planner spends it, so an estimator pass (`planner/memory_estimation.rs`)
solves for it per source.

The walk starts at each source and follows its batch up every reader's path to the nearest
accumulator, passing through a limit, an aggregate's init and a hold buffer, which transform per
batch or only keep it; the figure is the largest over those paths. Every
node in between is a per-batch transform, so what it holds is proportional to the source batch,
and the **amplification** is a product along the path: filter selectivity, the width change
across a project, a join's cardinality, and the lane count in force at that point. A source's
figure is the maximum over its path, not the value at either end — a batch is rarely widest
where it starts, and above a merge point it costs one lane's worth rather than n.

A hold buffer is charged like an accumulator but does not end the walk. Accumulators end the walk because they are where residency stops scaling with batch size: a
join's build side holds a whole relation, an aggregate's state one row per group. Those are
constants, so they come off the budget first.

```
Σ_sources  amplification_s × lanes_s × batch_bytes_s   ≤   budget − Σ held_by_accumulators
```

The remainder is split **equally** across sources, each dividing by its own amplification; a
proportional split would hand the most budget to the source already producing the most bytes.

Four limits on the number it produces.

- The sum over sources is an upper bound, not a peak: the driver runs one node at a time, so
  two sources are rarely at their widest in the same instant.
- If the constants alone exceed the budget, the planner refuses only where the constant
  **cannot be an overestimate**. A build side is its input's rows. An aggregate's state rests
  on a cardinality estimate, and with today's trivial estimators ([#19](tickets/optimizer.md#t19)) that is
  one row per input row — tpch q1 groups 6M rows into four and is modelled at 3.8 GB. Refusing
  on that would turn "we do not know" into "you cannot run this", so it goes in the memory
  section as the worst case it is and `ResidentAccountant` decides at run time.
- The output is a target, not a bound: the mapping is quantized to whole row groups.
- The inputs are estimates. Underestimating amplification produces a batch too large and a query
  the accountant kills; overestimating produces one too small and a query that is merely slower,
  so the derived target rounds down onto a coarse grid — a drifting estimate should not
  regenerate every golden.

## The node set

| Node | Category | Semantics |
|---|---|---|
| `GpuLoadParquet` | Source | reads survivor row groups per the mapping the driver hands it, the planned one or a pruned one; `next_batch()`. Carries no limit: one DataFusion pushed into the scan is a `GpuLimit` above it, or the unload's interval, and the survivors are cut to the row groups it needs |
| `GpuEmpty` | Source | one lane, no batch, no call: what DataFusion folded to an `EmptyExec` |
| `GpuFilter`, `GpuProject` | Exec | 1:1 per batch. A filter also projects, and carries that projection |
| `GpuSort` | Exec | sorts each batch independently, optional per-batch `fetch`; output `BatchSorted` |
| `GpuAccumulateBatchesAndSort` | BatchAccumulator | accumulates sorted batches, one `cudf::merge` at done, `fetch` applied — except that the device's merge skips the slice when handed one batch ([#204](tickets/system-hardening.md#t204)); one batch out, stream-sorted. Ranged emission is [#138](tickets/optimizer.md#t138) |
| `GpuMergeSortedPartitions` | PartitionAccumulator | N sorted lanes → 1, all k·m batches into one `cudf::merge`, `fetch` applied — except over one input, where the device concatenates and does not slice ([#204](tickets/system-hardening.md#t204)) |
| `GpuCoalesceAllBatches` | BatchAccumulator | concatenates a lane's batches into one at done |
| `GpuMergePartitions` | BatchForwarder | N lane streams → 1, forwarding each batch as visited, round-robin; accumulates nothing, no backend calls |
| `GpuEmitPartitions` | PartitionEmitter | 1 → N per batch by hash scatter; one call per input batch |
| `GpuAggregate` | BatchAccumulator | init aggregators per batch with rows, plus the finalize where it is also the single-node shortcut; a zero-row batch is released uncalled; at done, where nothing went out, the same calls over no input — one row keyless, nothing grouped |
| `GpuAggregateBatches` | BatchAccumulator | merges pre-aggregated batches; compacts on a doubling threshold; emits at done |
| `GpuHashJoin` | Join | a session per lane: the build side once, the probe streamed, a finish for five types ([Joins](#joins)) |
| `GpuCrossJoin`, `GpuNestedLoopJoin` | Join | the same session, keyless, both inputs one lane; broadcast variants are [#140](tickets/optimizer.md#t140) |
| `GpuUnion`, `GpuInterleave` | BatchForwarder | lane relabeling only. Union sums its inputs' lane counts and clears the hash; interleave takes output lane p from lane p of each input and so preserves it |
| `GpuLimit` | BatchAccumulator, mid-plan only | an interval over a **one-lane** stream; streams and holds nothing; satisfied once it has emitted `fetch` rows |
| `GpuUnload` | Unload | `GpuBatch` in, `CpuBatch` out, over a row range the driver supplies; carries a root-adjacent limit's interval |
| `GpuHoldBuffer` | HoldBuffer, no backend | one store per lane, kept by the driver: under a hold that lifts, a join's or the cap's on a waiting root, it takes every batch its input emits and emits nothing, and once the hold lifts it emits them in arrival order. A hold stops at it. The planner places none; a fused plan does ([The scheduling rule](#the-scheduling-rule)) |

### The sort decomposition

A `SortExec` becomes a per-batch `GpuSort` plus an accumulator above it, because sorting each
batch leaves the batches individually ordered and collectively not. Which accumulator depends on
what the parent needs: one lane's stream sorted is `GpuAccumulateBatchesAndSort`, a
`SortPreservingMergeExec`'s N-into-1 is `GpuMergeSortedPartitions`, and both merge at done, so
both are pipeline breakers.

**The `fetch` comes from DataFusion alone**, which pushes a `LIMIT` into the sort, so a top-N
usually reaches us with no limit node in the plan at all. It is replicated onto every stage of
the decomposition — `GpuSort(fetch=n)` per batch, then the accumulator, then the merge — which
is sound because top-n distributes over concatenation, and is what makes a top-N
memory-bounded: each stage holds at most n rows per live batch instead of its whole input —
except at n = 0, which the device's per-batch sort reads as no fetch ([#217](archive/archived-tickets.md#t217)).
Skipping it on the accumulator would make a one-lane `ORDER BY … LIMIT 10` sort the entire
stream to return ten rows.

### The aggregate sequence

**An aggregate node carries no phase.** It declares what it computes — aggregators over its own
input, and optionally finalizing expressions over the results — and the planner emits the parts
each position needs. Every aggregate decomposes into three declared parts, each ordinary IR:

- **init** — aggregators over the columns its stage is handed, emitting *state* columns. Raw rows
  ordinarily; the DISTINCT lowering's outer stage is an init over the inner stage's state. One
  aggregate may emit several: `avg` emits sum and count, `stddev` emits Welford's count, mean and m2.
- **merge** — aggregators over state columns, emitting the same state schema. Not the same
  functions as init: a `count` merges by `sum`, and Welford state merges by `merge_m2`.
- **finalize** — one expression per output column over the merged state: `avg` a divide,
  `stddev` a `CASE` over a `sqrt`, the rest a rename.

A node with no finalize list emits state; a node with one emits finalized columns, on both
engines. Nothing else distinguishes the positions, so the single-node shortcut is not a third case
— it is init aggregators and finalize expressions on the same node. A keyless node holding a
`stddev` or `var` runs on the device through the grouped request builder on one constant key,
since cuDF has `M2` and `MERGE_M2` for groupby only; over zero rows it answers `empty_state`'s row.

| Aggregate | init (over rows) | state | merge (over state) | finalize |
|---|---|---|---|---|
| `sum(x)` | `sum(x)` | `o` | `sum(o)` | `o` |
| `avg(x)` | `sum(x)`, `count(x)` | `o$sum`, `o$count` | `sum`, `sum` | `o$sum / o$count` |
| `count(x)`, `count(*)` | `count(x)` non-nulls, or rows | `o` | **`sum(o)`** | `o` |
| `stddev(x)`, `stddev_pop(x)` | `count`, `mean`, `m2` | `o$count`, `o$mean`, `o$m2` | **`merge_m2`** | `CASE WHEN o$count − ddof <= 0 THEN NULL ELSE sqrt(o$m2 / (o$count − ddof)) END` |
| `var(x)`, `var_pop(x)` | as stddev | as stddev | **`merge_m2`** | the same without the `sqrt` |
| `max(x)`, `min(x)` | `max(x)` / `min(x)` | `o` | the same | `o` |

Three rows carry the weight. **`count` merges by `sum`** — the one place where naming the merge
separately is the difference between a right and a wrong answer. **`avg` is two state columns**,
never a mean of means. And **the Welford pair merges by `merge_m2`**, which the IR names because
the combine is not a per-column reduction: it needs the count-weighted mean and the cross term.
`ddof` is 1 for the sample forms and 0 for the population ones. The device names every state
column from its function's `state_names`, and a `count` at `Merge` is refused on both engines: a
count merges by `sum`.

The registry lives in `plan/mod.rs` as two enums — `AggFunc`, what SQL asked
for, and `PlanAgg`, what a node runs. State columns are typed by `PlanAgg::state_type`
(`plan/aggregates.rs`), the aggregator that produces each: a count is `Int64` on both engines,
a decimal sum gains ten digits of precision, capped at 38, the Welford moments are `Float64`. DataFusion's
`state_fields()` supplies only the arity and nullability, since the accumulator it describes is
not the one either engine runs. The one producer that disagrees is DataFusion's variance
accumulator, whose count is `u64`; the cpu casts it to `Int64` at the init. The Welford state is
never NULL on either engine: a group with no valid value is `(0, 0.0, 0.0)`, DataFusion's own,
which the device writes where cuDF answers NULL, at the init and after every `MERGE_M2`. Adding an aggregate
is a row there rather than an arm in C++; an aggregate that cannot be decomposed at all (a true
median) is an absent decomposition and a planner that declines to split the phase.

References render `name@ordinal`. Inside `aggs` the ordinal indexes the node's input; inside the
finalize it indexes the node's own intermediate table, `[group keys…, state columns…]`, so a
finalize can reach a group key or the `__grouping_id`. The name is checked against the declared
schema at that position rather than merely displayed.

Shortcuts: a one-lane single-batch input needs one `GpuAggregate` carrying both lists; a
one-lane input skips the merge and emit; a single-batch-per-lane input skips the first
`GpuAggregateBatches`. The shuffle is skipped for one-lane inputs, for keyless aggregates, and
for a stage already co-located on its keys, which is what the DISTINCT lowering's outer stage is —
skipping on small key cardinality needs a rule that reads the aggregate's estimated rows, which
the cardinality estimate counts and no rule reads yet ([#141](tickets/optimizer.md#t141)).

**DataFusion's partial-aggregation probe must be off**, and structurally so: an `AggregateExec`
in Partial mode stops grouping where the groups are nearly as numerous as the rows, which is
sound only because a Final stage regroups downstream. Here nothing does — the init emits state
and the merge is a Partial too — so duplicate keys reach the finalize as extra rows. Both
backends take a context with the threshold at `usize::MAX`. It is a silent wrong answer rather
than a failure: `GROUP BY ss_customer_sk, ss_item_sk` returns 2,797,913 rows against
DataFusion's 2,764,744.

### Grouping sets

No new node type. The set masks ride on the init aggregate (`grouping_sets`, `null_exprs`,
`null_names`) and everything above sees `__grouping_id` as an ordinary group column, so the
merge groups on keys + gid and the shuffle still hashes the keys alone. The rule that permits
that is `hashKeys ⊆ group columns` — subset, not equality — and equal group keys always carry
equal user keys, so co-location holds.

The gid is a real column: the expansion materializes a constant per set at the width DataFusion
declares — `UInt8` up to 8 keys, `UInt16` to 16, `UInt32` to 32, `UInt64` to 64, refused past 64
on both engines — and appends it after the group
keys and before the aggregate outputs. One exception: an inner DISTINCT stage carries one more
key than DataFusion's aggregate, so at exactly 8, 16 or 32 keys it declares the next width up,
and a project above the outer stage casts the id back to DataFusion's. Not a cast in the
`group_by`: a merge's co-location check reads plain column keys only.

The gid's rendering is asymmetric on purpose — the init that synthesizes it does not list it in
its `group_by`, because there it is a tag being made, while every node above lists it as an
ordinary key, another init included: the DISTINCT lowering's outer stage reads it as a key. A
projection over the final drops it again, without which the query returns a column it never
asked for.

A masked column is a typed NULL rather than an absent one, so every set shares a schema and sits
in one `cudf::table` distinguished by the gid. The id is DataFusion's on both engines: the mask of
**masked** positions folds in key order, the first key highest, so a two-key rollup is 0, 1, 3.
The merge needs only one distinct id per set; `GROUPING()` over every key, which plans as a cast
of the id, is why the value matters too.

Not a Spark-style expand: the C++ runs k groupbys over the same input and concatenates the k
results, so the peak is the input plus the sum of the per-set outputs rather than k times the
input. **It must be one batch rather than k**, and the reason is the driver: no executor may
return more than one batch per call per output lane, which is the queue bound the whole
flow-control argument rests on.

A rollup's last set masks every key, so those rows hash on nothing and land in the single lane
`pmod(seed, N)` — #137's shape, and one row, the grand total.

### DISTINCT lowers to grouping

`DISTINCT` is never a property of an aggregator: no `aggs` entry carries a flag, and the wire's
`distinct` field is `(deprecated)` — its slot stays so the fields after it keep theirs, and
neither generated side has an accessor. The state of a distinct aggregate is *the set of its
distinct values*, and the only way this IR represents a set of values is as the rows of a
grouped table.
So the distinct argument becomes an extra group key on an inner aggregate, and the aggregate
that consumed it becomes an ordinary one over the deduplicated rows.

`SELECT DISTINCT` and the set operations that lower to dedup arrive as an aggregate with group
keys and no aggregators, and take the ordinary sequence with an empty `aggs` list — correct
because dedup is idempotent and associative, so no finalize is needed either. One distinct
argument with `sum`/`min`/`max` companions arrives already rewritten by DataFusion's
`SingleDistinctToGroupBy` as two aggregates, each decomposing as any other.

Any other companion lowers to **two aggregate sequences**
(`planner/translator/aggregate/distinct.rs`). DataFusion refuses the shape, and its reason is a
limitation of its rewrite rather than of the shape: it re-applies *the same function* at the
outer level, which is sound only where `f(f(x))` is `f(x)`. Our decomposition already separates
init from merge — a `count`'s merge aggregator *is* `sum` — so the outer level merges each
companion's state instead.

The node is classified before its input is translated, so the input is translated once. Every
DISTINCT aggregate's argument must strip to the same expression under DataFusion's *widening*
coercion casts — the ones that keep distinct values distinct: integer to a wider integer,
integer to `Float64`, decimal to a wider decimal, a decimal of precision ≤ 15 to `Float64`.
DataFusion casts `sum`'s and `avg`'s argument and not `count`'s, so
`count(DISTINCT c), sum(DISTINCT c)` over an `Int32` column is one argument, not two.

- The **inner stage** groups by `(x, keys)` and runs the companions' inits, emitting state. `x`
  is always its own column, `__distinct_arg`, first and never masked — even where it is also a
  group key, since a grouping set can mask a key to NULL. It is shuffled as DataFusion shuffles
  the aggregate, one column right, and under grouping sets without the id, as every grouping-set
  shuffle is.
- The **outer stage** groups by `keys` and takes no shuffle of its own: the inner's hash is on a
  subset of these keys. Its first node is an init. Each DISTINCT aggregate runs there as its
  non-distinct twin over the deduplicated `x`; each companion's state columns run that
  companion's `Merge::PerColumn` rule as ordinary init aggregators — `sum` over a count or a
  sum, `min`, `max` — paired with the rule **by position**, since our state names
  (`avg(…)$sum`) carry none of DataFusion's `[sum]` tags. The outer stage then merges and
  finalizes to DataFusion's schema, so nothing above the node changes.

Two things the outer stage's finalize must do. A `sum`, `min` or `max` read off state the outer
init widened again (`state_type` widens a decimal sum) is cast back to the type DataFusion
declares. And every `count` there — companion or DISTINCT — finalizes as
`CASE WHEN o IS NULL THEN 0 ELSE o END`: a count merged by `sum` answers NULL over an empty
keyless input, where SQL says 0.

Two shapes stay refused by name, before `decompose`. A `stddev` or `var` *companion*
([#261](tickets/complete-coverage.md#t261)): its state merges as `Merge::Combined(MergeM2)`, a
merge-phase aggregator, and the outer node is an init. A `stddev(DISTINCT x)` is not this and
plans. And DISTINCT over two arguments, or over two different ones
([#144](tickets/complete-coverage.md#t144)). Behind both, `decompose`'s own `is_distinct()`
check refuses anything else still carrying the flag — a net for a shape the classifier does not
recognise, which would otherwise be computed as non-distinct on both engines where the
cpu-vs-device comparison cannot see it. It names no ticket: it is not a known wrong answer.

Nulls fall out correctly in both directions, which is worth checking rather than assuming
because the two cases want opposite things. `SELECT DISTINCT` keeps a null as a value, since the
dedup groups it like any other key under `null_policy::INCLUDE`. `count(DISTINCT x)` must not
count it, and does not: the inner dedup produces one null row and the outer `count(x)` counts
non-nulls. Multiple distinct arguments over *different* expressions need a gid-multiplying
expand this lowering cannot express — [#144](tickets/complete-coverage.md#t144), whose gid is not the ROLLUP one.

### Compaction runs on a doubling threshold

`GpuAggregateBatches` holds pre-aggregated state, and when it folds that state down decides
whether the sequence is memory-bounded. Both obvious policies are wrong in one regime:
compacting on every arrival keeps the state at group cardinality but re-scans it once per batch,
so where the groups are disjoint the work is quadratic in the batch count; never compacting
holds the whole input whenever cardinality is high.

So the node holds arrivals until they cross a byte threshold, compacts once, then sets the
threshold to twice what that compaction left behind. A low-cardinality aggregate leaves a small
state and the threshold never moves. A high-cardinality one leaves a state the size of its
input, so the threshold doubles away: compactions land at geometrically growing sizes and total
re-scan work is linear in the rows that pass through. Residency then grows, which is the honest
answer for that shape, and `ResidentAccountant` is the backstop ([#142](tickets/optimizer.md#t142)).

**The shuffle beneath a final aggregate is coalesced first.** `GpuMergePartitions` forwards its
L lanes' batches without concatenating, so without a `GpuCoalesceAllBatches` between the two the
emit would scatter once per arriving batch and produce L×N of them. The reason is batch *shape*
rather than residency — all L pre-shuffle batches are resident either way. What it buys is N
batches at about G/N rows instead of L×N at G/(L·N), and one scatter per output lane
instead of L; what it costs is a concat over
the smallest data in the plan, this point being post-partial-aggregate. A join's probe-side
shuffle is **not** coalesced: its input is unbounded, and streaming past the build side is the
whole point.

### Every cast is explicit

No executor may change a type the plan did not ask it to. A type appearing at a node's output
that its input and its expressions do not account for is a defect whichever side of the boundary
invented it, and the plan golden prints the declared schema per node, so it is one a reader can
see.

Eight coercions are plan nodes rather than something an executor infers: `avg`'s decimal count
and its finalize divide, the stddev/var operands, union branch types, a decimal divide's
numerator, `round`'s operand, and two the DISTINCT lowering adds — the outer finalize's cast of a
`sum`, `min` or `max` back from the state its own init widened, and the project above the outer
stage that casts a narrowed `__grouping_id` to DataFusion's width. Each is a `CastExprNode` the
planner emits — the aggregate ones inside the finalize expressions, the union ones as per-branch
projects, the expression ones at the point of use.

Six stay in C++ with a reason. The loader's decimal width is the source honouring the output
schema it already declares, since cuDF's parquet reader picks the narrowest fixed_point width
while DataFusion uses Decimal128 throughout. A count is the same shape one node up: cuDF counts
in INT32 and the aggregate casts to the INT64 the state declares; and `date_part` the same at
the expression, cuDF extracting every component in INT16 and the arm casting to the
`return_type` the wire names. A Welford init casts its argument to FLOAT64, the type cuDF's `M2`
and `MEAN` work in. The Welford merge casts the count to the type the linked cuDF's `MERGE_M2`
takes, `kMergeM2CountType` (`plan_executor_internal.h`): `INT32` before 25.06 and `INT64` from
25.06, read from `<cudf/version_config.hpp>` at compile time. The aggregate widens the merged count back to INT64, a no-op
from 25.06. Both are the state the plan already declares. Hash key normalization feeds the hash alone and never reaches a
returned value — a cast that cannot change an answer is not one the plan needs to carry — and it
is the one of the six that is not only C++: the cpu's `hash_keys` does the same widening, because
the two engines must agree on a lane.

The device type is `{type_id, scale}`: a decimal's precision is a label the export is told,
not a fact the device holds. The plan admits `Decimal128` alone, the unload hands the export
each column's declared precision, and the export writes it into the stream's schema; a
fixed_point of any other width at the export is a refusal, never a widening.

### The limit lowering rule

A per-batch `GpuLimit` call cannot be correct: the wire node's skip/fetch are frozen per seq, so
every batch would be truncated to the same bounds and the right bound for the last batch is a
runtime value no frozen node can carry.

**A scan carrying a pushed-down limit plans one lane, over the row groups the cut needs, and
the cut is a node.** DataFusion pushes `skip + fetch` into the scan and, over one partition,
erases the limit node above it, so the scan's limit can be the whole cut. Rows from several
lanes have no order a cut could follow, so the scan is one lane, under the mode's own mapping.
Its survivors are first cut to the shortest prefix whose parquet-metadata row counts reach the
limit, so a small limit reads one row group at every mode. The cut is a `GpuLimit` directly
above the scan. With nothing between the scan and the root, it is the unload's interval instead,
composed with any root limit DataFusion kept for an offset. It slices the batch that straddles
the cut, and its satisfaction holds the scan. No reader applies a limit.

Where DataFusion could not push the cut into the scan — a join or an aggregate between them —
there is no cut to trim and the scan maps every surviving row group, so the hold on the satisfied
limit is the whole of the bound. It bounds calls rather than the first one: measured on the
aggregate shape, at the row-group modes it stops a 49-group scan after one batch, and at the
single-batch modes a lane's one batch is already the whole mapping, so the table is read before
the limit can be satisfied. A filter between them is the third shape and has no hold above one
lane, because it has no plan: the limit feeds only the sink and the validator refuses it
([#284](tickets/complete-coverage.md#t284)).

**Root-adjacent** — feeding only `GpuUnload`, the common case — **there is no limit node**: the
interval becomes the unload's, which is where it belongs, since a limit over a stream about to
leave the device is a statement about which rows are worth moving across the boundary. The
driver then owns three behaviours keyed on that node. A batch entirely outside the interval is
never unloaded, its handle released where it stands — trimming after unload ships an unbounded
`skip` prefix across PCIe to drop it. The two batches straddling the ends are unloaded with a
row range. And once satisfied, its root's region is held and pulls cease there; a shared source
another root still reads keeps running.

**Mid-plan** it is a real `GpuLimit` over a **one-lane** input, since an interval over N lanes
names no rows; the node checks that itself, because a statement about its child's layout belongs
where the node can name the fix. Its input is deliberately not required to be a single batch:
requiring that would put a `GpuCoalesceAllBatches` underneath, and a limited subquery under a
join would read the whole table to answer for a hundred rows. It streams and holds nothing —
outside the interval a batch is released uncalled, inside it is forwarded untouched, and only
the two straddling batches are sliced.

**Intervals nest, and nothing bounds the depth.** Each counts the stream it is handed.
DataFusion's `combine_limit` merges the adjacent form, so an interval reaches this layer only
from a limited subquery under a join or under a root limit, or from a scan's pushed cut under the
limit DataFusion keeps for an offset. One path can carry both: `tpch/nested-limits` runs the
unload's 3..+20 over a `GpuLimit` 5..+23 over the part scan's own 0..+28, three deep. Where a
limited scan sits directly under the root, its cut folds into the unload's interval instead of
becoming a node. No rule caps the count — the validator checks a limit's lane count and its
parent, the driver counts per node — so a reader must not derive one from the corpus.

## Joins

A join is a **session** on both engines: built once from the build side, probed once per probe
batch, finished once. On the device that is the four `peacock_join_*` symbols over a `CudfJoin`
leaf ([Interfaces](#interfaces)). On the cpu it is one DataFusion join stream per lane, fed
through a channel and alive from `set_build` to `finish_and_fetch` (`cpu_backend/join.rs`). The
session keeps the build table, the join object and the build-matched column between calls, so
nothing is copied per batch. One case rebuilds: a RightSemi or RightAnti whose residual the AST
takes whole holds no join object, and each probe's `mixed_left_semi_join` hashes the build again. Every call answers at most one batch: the
`ProbingJoin` trait returns `Option`, which is the driver's one-batch rule in the type.

The build side is DataFusion's left input and one batch per lane (the planner inserts a
`GpuCoalesceAllBatches`); the probe side is its right input and is never coalesced. Translation
never swaps them (`translator/nodes.rs`): which table is left is DataFusion's choice. Its
`JoinSelection` swaps by size where `JoinType::supports_swap` allows, so `big LEFT JOIN small`
can arrive as a Right join with `small` on the left, and it never swaps a `LeftMark`.

Three plan nodes, so plan text reads by shape, and all three write one `CudfJoin`. A cross join
is an Inner join with no key and no condition. A predicate-free nested loop of any other type
stays a `GpuNestedLoopJoin` over the literal `true`, because it owes its preserved side rows a
cross join never emits.

### What each type answers

The capability is two facts per type (`plan/join.rs`): every probe streams, and `needs_finish`
holds for Left, Full, LeftSemi, LeftAnti and LeftMark.

| Type | a probe call answers | the session keeps | the finish answers |
|---|---|---|---|
| Inner | the matched pairs | — | — |
| Left | the matched pairs | which build rows matched | the unmatched build rows, probe columns NULL |
| Right | the pairs, then the unmatched probe rows with build columns NULL | — | — |
| Full | as Right | as Left | as Left |
| LeftSemi, LeftAnti | nothing | as Left | the matched, or the unmatched, build rows |
| LeftMark | nothing | as Left | every build row and its `mark` |
| RightSemi, RightAnti | the matched, or the unmatched, probe rows | — | — |

The build side is complete before the first probe call, so a probe row unmatched in its batch
is unmatched everywhere. Only "which build rows matched" waits for the last batch, which is why
exactly those five finish. A lane that owes rows is finished whether or not a probe batch came.

**The matchers** (`join_session.cpp`) find rows rather than pairs wherever the answer is a
yes or no per row.

- Inner, Left, Right, Full: one `cudf::hash_join` over the build keys. Right and Full probe it
  as cuDF's left side, so each probe row comes back once.
- RightSemi, RightAnti: a `distinct_hash_join` over the build's distinct keys.
- LeftSemi, LeftAnti, LeftMark: the `hash_join`, probed with the batch's distinct keys.
- A residual over both sides: one `mixed_left_semi_join` per batch for a semi type whose
  conjuncts are all AST-able. Otherwise the pairs path — the key matches, only the filter's
  columns gathered over them, the mask, then the type's own answer — chunked so the pairs fit
  `CudfJoin.chunk_bytes`. In the semi family a conjunct over one side alone filters that
  side's rows first.
- No key: a `conditional_*` join over the AST-able conjuncts, the rest masked over its pairs.
  One-side pieces the AST refuses are hoisted into columns first. Only when no conjunct is
  AST-able is it a cross product, of index columns, chunked the same way.

Anti is semi's complement everywhere; no `full_join` and no `*_anti_join` form is called.

**NULL keys.** Every type honours `null_equals_null` on both engines. `false` is SQL's
equality: a NULL key matches nothing. `true` is NULL = NULL, which a set operation lowered to a
join needs, and so does a key made of `IS NOT DISTINCT FROM`: the translator promotes a keyless
nested loop to a hash join under `true` when every key pair would be such a conjunct, since the
flag is one for all keys. `NOT IN` is neither, and is the planner's (below).

**An empty build side.** No build batch is `set_build(None)`, which both engines answer as a
build of no rows. Under Inner, Left, LeftSemi, LeftAnti, LeftMark and RightSemi every output row
comes from a build row, so `owes_nothing()` holds and the driver drops the lane's probe batches
without a call. Right, Full and RightAnti owe their probe rows, padded with the types of the
plan's `build_schema`. `plan::empty_build_owes_nothing` is the one rule both engines read.

**Pricing.** One function, `plan::session_bytes`, prices what a session holds, for the planner's
resident model and the device's accountant alike. It is the build bytes, plus three terms:
- about 16 bytes a build row for a keyed join's hash table;
- for RightSemi and RightAnti, the build's key bytes again, for the distinct keys the table is
  built over;
- for the five finishing types, hash or nested loop, one byte a row for `matched`.

The distinct keys are charged only where no residual conjunct reads both sides
(`GpuHashJoin::distinct_key_width`). Where one does, the session holds no distinct keys. It runs
`mixed_left_semi_join`, which hashes the build per call into about 8 bytes a row, or the pairs
path over a hash table. Either way the 16 bytes a row already charged covers it.

A probe call's scratch is the batch, an output as long, and each pair at 8 bytes plus the
residual's per-row width, chunked at `chunk_bytes`. A LeftSemi, LeftAnti or LeftMark probe
without a crossing conjunct also pays the batch's key bytes, for its distinct keys
(`gpu_backend/join.rs`). At `tp4-sized` the planner writes
`chunk_bytes` as a sixteenth of the budget, capped at 1 GiB, so the accountant and the session
bound one call alike. The unbudgeted modes write the default, 1 GiB. The value is
`gpu_plan.fbs`'s `JoinLimits.DefaultChunkBytes`, which Rust reads as `wire::DEFAULT_CHUNK_BYTES`;
C++ reads the field's own default, and the gtests name it `fb::JoinLimits_DefaultChunkBytes`. The
session refuses 0.

### Where the sides run

**The wiring is `plan`'s** (`plan/wiring.rs`), over sides already built, so the translator and
the optimizer wire a join by the same functions. The translator translates a hash join's two
sides and gathers its `JoinWiring` — the type, the key pairs, the residual and its columns,
`null_equals_null`, the projection — and `plan::wired_join` does the rest. It checks the keys,
the residual's columns and the projection against the sides, so a wiring that does not fit is a
`PlanError` rather than a panic. Then it puts the sides on lanes, drops NULL keys and makes the
build one batch per lane, in that order. It derives the output schema as DataFusion's
`build_join_schema` does (`plan::joined_schema`), and the translator refuses a join whose derived
schema is not DataFusion's. `plan::wired_cross` puts both sides of a cross join on one lane and
the build in one batch. `JoinWiring::swapped` is the same join with its sides exchanged: the type
mirrored, the keys and the residual's columns moved, the projection renumbered so it emits the
same columns in the same order. A `LeftMark` has no mirror and is refused.

**A merge is not something a join asks for; it is what a shuffle needs.** `GpuEmitPartitions`
takes a one-lane input, so any plan that hash-partitions a side puts a `GpuMergePartitions`
under the emitter. A side already co-located on the join keys needs neither node. Cross and
nested-loop joins are the exception, and there it is the join asking: with no key to co-locate
on, both inputs must be one lane.

**Equal lane counts are not co-partitioning.** DataFusion picks `CollectLeft` for two small
tables and emits no repartition, while both loaders still produce N lanes — so lane p of one
side holds nothing that must match lane p of the other, and joining lane-wise would silently
drop matches. The wiring therefore checks the hash and not the count: unless both sides are
scattered on their own join keys, in key order, both merge to one lane. That is the broadcast
shape [#140](tickets/optimizer.md#t140) removes. A session is not tied to a lane, which is the
foundation a broadcast would stand on.

**An interleave needs its branches to agree on lane count**, and they may not: output lane p
comes from lane p of each input, so branches with different lane counts have no such
correspondence and the node becomes a `GpuUnion` instead. tpcds q77 is the case — its store and
web branches stay four lanes hashed on their channel key while the catalog branch is a cross
join, which asks both its inputs onto one lane, so the union declares 4+1+4.

**A NULL key is dropped before a shuffle it cannot match through**
(#137). Under `null_equals_null = false`, a side whose
unmatched rows are never emitted gets `GpuFilter(<key> IS NOT NULL)` below its
`GpuEmitPartitions`, wherever the data can hold a NULL. Otherwise every NULL hashes to one lane
and matches nothing there. The sides: Inner both, Left the probe, Right the build, Full neither,
LeftSemi and RightSemi both, LeftAnti and LeftMark the probe, RightAnti the build. It is decided
on the built side, a side whose top node is an emit, because DataFusion wraps every
`RepartitionExec` in a `CoalesceBatchesExec` that translation drops. Whether the data can hold a
NULL is `can_be_null` (`plan/wiring.rs`), read off the loaders' footer statistics up the tree.

### What the planner rewrites

**`NOT IN`** (`planner/not_in.rs`). DataFusion plans `x NOT IN (S)` as `NOT EXISTS (S AND y =
x)`, which is wrong wherever `x` or `y` is NULL. A logical rule, registered ahead of
`decorrelate_predicate_subquery`, puts each filter's predicate in negation normal form. It then
rewrites a `NOT IN` on the filter's AND/OR spine whose operands can be NULL in the data. On the
spine a NULL and a `false` drop a row alike, so a two-valued form is exact there: three anti
joins when correlated, one anti join and two one-row counts when not. The counts put the outer
side in one lane, and are `count(lit(1i32))` so that `AggregateStatistics` cannot fold them into
a `PlaceholderRowExec` ([#158](tickets/optimizer.md#t158)). At four lanes their aggregate is
refused today ([#267](tickets/complete-coverage.md#t267)). Where neither side can be NULL, `NOT
IN` means `NOT EXISTS` and is left alone.

Off the spine — under `IS NULL`, a comparison, a function — a nullable `IN` or `NOT IN` is
refused ([#250](tickets/joins.md#t250)): SQL reads its NULL answer there, and a mark join yields
none. Nullability is read from the data, not the declared types, since every corpus column is
declared nullable. `planner/nullability.rs` traces a column to its scan and reads the parquet
footers' null counts; a column it cannot trace counts as possibly NULL. So does a chunk whose
footer records no count: parquet 54.2.1 reads a missing count as zero, so `planner/parquet_nulls.rs`
decodes the footer's thrift beside it ([#323](archive/archived-tickets.md#t323)). Every table is
listed through `planner::NullCountParquet` for the same reason: DataFusion's file statistics would
take that zero as exact, and `AggregateStatistics` would answer `count(c)` as the row count.
`stats`' footer cache decodes footers through the same function, so its NULL counts are these
([Table statistics](#table-statistics)).

**A sort stays above a join** (`planner/join_sort_barrier.rs`). DataFusion 45's `EnforceSorting`
pushes a sort below a hash or nested-loop join that keeps its probe order: an `Inner`, `Right`,
`RightSemi` or `RightAnti`. It carries the sort's `fetch` with it, so a top-N cuts the probe before
the join matches it. And a device join keeps no order, so a sort below one leaves the answer
unsorted. A physical rule, registered ahead of `EnforceSorting`, puts an identity projection above
each such join; the pushdown does not cross a projection, and `ProjectionPushdown` removes the
identity one afterwards ([#322](archive/archived-tickets.md#t322)). A subquery's own `ORDER BY …
LIMIT` stays below its join. Where the pushdown was right, the sort now runs over the join's output
instead.

**`__rowmarker__`.** Where DataFusion has a node of no column — `count(*)` over a join, tpcds q9's
pairs of one-row aggregates — the translator plans a project of `Int8 0 AS __rowmarker__`. A scan
that reads no column declares the marker itself, and both engines build it from the row count
(`CudfScan.rows_only`). A keyless join above drops the marker through its projection, or keeps
one where it would otherwise keep no column. Validation refuses a zero-column schema anywhere,
and the device refuses a project of no expression.

**`GpuEmpty`.** A side DataFusion folds to an `EmptyExec` becomes a one-lane leaf that emits no
batch and calls nothing. A join over it meets the empty build or the probe of no batch above.

Two refusals stand, both unreachable from SQL: a join key that is not a bare column, since
DataFusion projects `ON t.k + 1 = b.k` below the join, and a join filter that reads the mark
column.

### Cross join vs nested-loop join

Both are a join with no equality to hash. Which one DataFusion plans is decided by whether there
is a predicate at all; which node the translator makes is decided by that and the join type.

- **No join predicate ⇒ `CrossJoinExec`** for an Inner join, which becomes `GpuCrossJoin`;
  any other type keeps a `GpuNestedLoopJoin` over `true` (tpcds q9's predicate-free Left joins).
  `SELECT * FROM region, nation` — a full cartesian product. In tpch and tpcds every case pairs a one-row aggregate result with another under no
  condition, e.g. tpcds q61 putting `sum(ss_ext_sales_price) as promotions` beside `total` so
  it can divide them; pbench's `cross-projection` is the plain cartesian of two base tables.
- **A predicate that is not an equijoin ⇒ `NestedLoopJoinExec`**, carrying that predicate as
  its `filter`: `… WHERE a.r_regionkey < b.n_regionkey` becomes a `GpuNestedLoopJoin` with
  `filter=n_regionkey@1 > r_regionkey@0`.

The second is worth recognizing as a shape rather than an accident, because a `HAVING` against
a scalar subquery lands there: tpch q11's `having sum(…) > (select sum(…) * 0.000002 …)` is a
1×N join with an inequality, and the planner has nowhere else to put it. (Rewriting that into a
broadcast filter is the optimization #27 was archived for.)

## Execution

The driver runs one tree per query, or a *fused plan*. A fused plan is several queries' trees as
one DAG, with one root per query. A load two of them read alike is one `SharedSource`: it loads
each batch once, and every reader takes it. `run_roots` runs it. It calls `validate_dag` first,
and answers each root separately with the rows that query answers alone; their order matches
where the root reads one source per stream, since a shared source's place in the schedule comes
from the whole plan. The planner builds no fused plan. The query-fuser prototype does
([Prototypes](#prototypes)), and tests build them by hand (`src/tests/share.rs`). The rules follow:
what may be shared ([Traits](#traits)); holds, hold buffers and why nothing deadlocks
([The scheduling rule](#the-scheduling-rule)); limits per reader
([Early exit at a limit](#early-exit-at-a-limit)); one charge per batch
([Memory accounting](#memory-accounting)); and how it crosses ([The wire format](#the-wire-format)).
TPC-DS q95 reads `web_sales` on both sides of a join. Fused with its four loads shared and four
buffers, it answers as q95 alone, on the CPU and on the device (`tests/end_to_end/dag.rs`,
`tests/gpu_tests/dag_cases.rs`).

### Traits

The types are declared in `plan/mod.rs` and `executor/mod.rs` — the node vocabulary in the
first, the batch and executor traits and `KeyReader` in the second — and the code is what they are; what follows
is why they have the shape they do.

**Layout and schema live inside `NodeKind`** rather than as two `Option`s that must be `None`
together: a sink structurally has neither, everything else always has both, and there is nothing
left for a caller to get wrong. `PartitionLayout` carries the lane count, the key distribution
(Spark murmur3, seed 42, or not specified), the sort order and the batch layout. `SortOrder` is
two-valued on purpose — a whole-stream order is `BatchSorted` meeting `SingleBatch`, derived by
`is_stream_sorted()`, so nothing can disagree about it. `Schema` carries column types plus the
annotations a consumer can check: sort column, group key, aggregator, two-phase state.

`GpuNode::validate_schemas_and_partitions` runs **before** the generic structural rules, because
a node knows what it needs of its children and can name the fix: a limit over four lanes should
read "the planner inserts `GpuMergePartitions` below it", not "this category is 1:1 per lane".

**Only a source is shared.** A plan with several roots, one per fused query, is a DAG. The one
node two parents may hold is a `SharedSource`: an `Arc<GpuLoadParquet>`, one clone per parent.
Sharing is that type, so nothing checks at run time what was shared. To every consumer but a
walk it is the load; `as_any` returns the load. A walk knows its clones are one node by
`GpuNode::sharing_key`, and goes through `PlanDag`. It numbers the nodes in first-visit
pre-order across the roots, in the order given, and counts post-order when a first visit ends.
A node's height is its longest path to a root, so every reader is strictly lower than what it
reads. It lists each node's readers, and its *regions*: the nodes all of whose paths to a root
pass through a given node or edge. A region for a hold that lifts decides nothing through a
`GpuHoldBuffer`, so what lies only below one is outside it. On a tree these are the recursive
walk's numbers, and a region is a contiguous subtree. Validation runs over it: no root is given twice, every root is a `GpuUnload`, nothing
reads a `GpuUnload`, and each node is checked once, in post-order. The planner builds no DAG.

**A batch is one table's worth of rows** — `num_rows()` and `byte_size()`, nothing else.
`CpuBatch` wraps an Arrow `RecordBatch`; `GpuBatch` wraps a `u64` handle, the session
reference its `Drop` needs, and the seq of the call that produced it — which is what a slice
or an export of the handle is charged to when timing is on. Ownership is by move: every executor method takes its batch by
value, so reuse after consumption is a compile error rather than a run-time throw, and neither
batch type is `Clone`. A second consumer of one batch takes `Batch::share`, which copies no row:
`CpuBatch` clones its `RecordBatch`, whose arrays are `Arc`s, and `GpuBatch` calls
`peacock_handle_duplicate`, a second handle over the same columns with the same producer. Each
batch is then consumed or dropped on its own. A handle consumed by an
FFI call skips `Drop`, because C++ erased it.

**Executors are fused call interfaces**: every state transition emits in the same call, so there
is no wrong interleaving to construct and output timing is a pure function of the call sequence.
Seven categories — Source, Exec, BatchAccumulator, PartitionAccumulator, PartitionEmitter, Join,
Unload — one associated type each on `Backend`, so the driver is generic over the backend and
the GPU path monomorphizes: a `GpuBatch` is its `u64` with no box and no vtable, and backend
choice is a turbofish at the entry point rather than a selector consulted per node.

**Illegal calls are unrepresentable rather than checked.** Every method that ends a protocol
consumes `self`, so probing before `set_build`, calling `set_build` twice, probing after finish
and accumulating after done are compile errors; the source's consuming step removes the driver's
own `finished` flag, which would otherwise duplicate the executor's exhaustion and could
disagree with it. Two illegal states stay checked at run time on purpose: an `emit` returning
other than the plan's lane count (N is a plan value, so const generics do not apply) and a
second `Done` for one lane, which would need per-lane state in the type for no gain.

`GpuUnload` needs its own category because it is the one operator whose output type is not
`B::Batch`, and the one whose call signature the limit rule reaches into: the row range is a
call argument, since the count it derives from is cross-lane while an unload instance is per
lane.

**A call can fail, and failing ends the query.** Every executor method returns a `Result`, and
the error carries a message and no kind, because there is one response to all of them: stop. The
driver adds the node and the lane and fails the query — no retry with a smaller batch, which is
[#142](tickets/optimizer.md#t142)'s adaptive future.

The C ABI is what that rests on. `execute_node` resets the session on any exception, dropping
the plan and every resident intermediate, so after a failure no handle is usable, while
`handle_release` is null-guarded and releasing into a reset session is a no-op. The driver
therefore needs no teardown: it stops scheduling, and the failure site releases the batch it
was handed, exactly where the successful path would have.

`resident_bytes` and `scratch_bytes` stay infallible, the line being between a method that does
work and one that reports a number the executor already holds. An accountant handed a failure
instead of a figure has nothing to do with it: zero stops the check enforcing anything, unbounded
kills a query over a reporting hiccup, and skipping the check disables the guard silently.

**Executor construction is the backend's**, as `Backend::executors_for(ctx, node, post_order,
lane, groups)`. It cannot be a generic method on `GpuNode`, which is a trait object, and it is the
better placement anyway, since a node describes what it computes and stops knowing backends
exist. It returns a `Result` because this match is where "does this backend implement this
node" is answered, and that question has a no. `post_order` is how a GPU executor finds its
node's recipe, keyed that way because the FFI addresses nodes that way. `groups` is a load's
lane mapping, `&[Vec<u32>]`: the lane's batches, each a list of row groups. It is empty for
every other node. The driver hands it in; the backend does not read the node's
`partition_groups`. A prune at a join's `BuildDone` replaces the mapping before the load runs.
The driver refuses a load lane that its mapping does not have, as `RunError::Backend`.

Lane-scoped categories get one instance per (node, lane); `PartitionAccumulator` and
`PartitionEmitter` get one per node, since they are the cross-lane points. A `BatchForwarder` is
neither — it has no backend and no executor, so the driver owns its rotation directly, and one
arm serves merge, union and interleave: a visit to output lane p cycles its source list in
order, forwarding one batch per visit, skipping empty sources and retiring finished ones. A
`GpuHoldBuffer` has no backend and no executor either: the driver keeps its per-lane store.

### The scheduling rule

Two drivers, both single-threaded, push-based and deterministic. In `executor/driver/`,
`partitioned.rs` owns the plan (one tree or a fused DAG), its reader queues (`driver/queue.rs`),
the hold buffers' stores and the three cross-lane categories;
`single_partition.rs` owns one lane of one lane-scoped node as a state machine; and
`scheduler.rs` decides what runs next from plain numbers, with no backend, batch or executor in
sight. The driver also takes an optional output hook, `OutputHook`, through `run_with_hook`
beside `run`. It is called with the node, the lane and the batch wherever a node queues its
own device output — never at a forwarder, never for the unload's host batches. A refusal ends
the query as a failed call does, the refused batch released where it was refused. Production
passes `None`; the device corpus installs
`test_support`'s schema validator through it.

`run_observed` takes an optional `RunObserver` beside the hook. The driver calls its
`build_done` once per join, when the join's build gate opens (*A join in build*), with a
`BuildDone`:
- the join, and each lane's batch in its build slot with that batch's rows;
- every load of the join's probe region;
- `StopPoint`, from the driver's record of calls: the joins that have called only `SetBuild`, their
  build subtrees, and whether another node has made a call.

The observer answers with its decisions and the ABI calls it made: no entry, or one per lane of
the event.
The driver numbers those calls with every other call. It reports them in `RunReport.observer_calls`
with the event's join, per lane, apart from the plan's nodes. `join_regions` puts their regions in
`Measurements::observer`, a total apart from every node's. A region has no symbol, so this
slot alone keeps an observer's call apart from its batch's producer. Calls for another lane count are
refused as `RunError::Protocol`.
An `Err` fails the run as a failed call does, and names the join. The one decision is
`ObserverDecision::Prune { load, row_groups }`. The load then reads the planned row groups that every
decision on it keeps, cut by `plan::batch_shape` (*The row-group mapping*). No load of the probe
region has started at `BuildDone`, and a device scan takes its row groups as call arguments. Thus
a prune needs no device call. The driver refuses a prune as `RunError::Protocol` where:
- the node is not a load, or more than one node reads the load;
- the load is not in the join's probe region;
- the join is `Right`, `Full` or `RightAnti`, which keep unmatched probe rows;
- the join is a nested loop join or a cross join, which has no build key;
- the join's keys are NULL-equal;
- a row group is not in the load's planned mapping.

`RunReport.observed` counts the events, the prunes and the row groups dropped. Production passes
no observer. A corpus cell passes one where its knobs turn `filters` or `order` on, as every
`opt` cell's do. With `order` alone the observer has no candidate: it writes the `build` facts,
each with the estimate's `estimated=`, and the `scan` facts, and prunes nothing. Every written
cell asserts that the counts are zero.

Every node carries a **height**, its longest path to a root, and an **order**, its index in the
plan's pre-order: `PlanDag`'s first visit, the roots walked in order, so a node several parents
read is numbered once. A node is **runnable** when any of its lanes can make progress: a source
always can, another node once that lane's inputs hold a batch or are known finished. A join lane
in build is the exception: it is not runnable while its build gate is closed. Among runnable nodes the driver
takes the smallest height, breaks ties leftmost, and runs **every lane** of that node.

The push behaviour falls out rather than being programmed. The moment a node produces a batch
its parent is runnable at a strictly lower height (every reader of a node is lower than it,
since a height is the longest path), so the batch is carried up before anything below produces
again; it stops only at an accumulator, the sink, or a join whose build gate is closed. With N
lanes the unit that
moves is one batch per lane — running every lane of the chosen node is what keeps lanes
progressing together.

**Queues need no cap.** A producer's out-queue is drained by its readers before the producer
runs again, so queues are self-bounding at one batch per lane. A build edge under a closed gate
keeps its batch queued. It still holds at most one batch per lane, because the build side
declares `SingleBatch`. A queue has a cursor per edge
into its producer, `driver/queue.rs`'s `OutQueue`: each reader takes every batch once, in
order, and an entry leaves when the last live reader has taken it. A reader that is not the
last takes a `Batch::share`; the last takes the original. Still one batch per lane per reader,
since every reader is lower than the producer and drains first. One shape breaks that on its
own: **a join in its build phase holds back its probe region**, since without the hold the
probe side piles into a queue nothing will drain. A **region** is the set of nodes all of whose
paths to a root pass through a node or an edge; the probe region is the probe edge's, and on a
tree it is the whole probe subtree. A node also read from outside the region is not in it. A
hold is answered by a buffer, never by a growing queue: a reader's cursor never blocks its
producer, so an unbuffered edge into a hold would not deadlock, its queue would grow, and that
is what validation refuses.

**A join in build** sets no lane's build until every lane has its build. The **build gate** stays
closed while a lane that has not set its build has an empty build slot and an unfinished build
side. While the gate is closed, no lane of the join takes a step. When the gate
opens, the driver delivers `BuildDone` to the observer, if there is one, and then each lane calls
`SetBuild`. The build side declares `SingleBatch`, so the gate holds at most one batch per lane.
The hold on the probe region stays until the builds are set, so no load in it has started when
`BuildDone` fires.

**No deadlock across roots.** A hold that lifts covers only a region, the nodes all of whose
paths to a root pass through the held edge, and it stops at a hold buffer, which is held while
its subtree is not. Validation guarantees that every edge entering a held region from outside
ends at a buffer, and a held buffer takes every batch it is offered, so no producer outside a
hold ever waits on it: it drains as if the hold were not there. A join's build side is never in
its own hold, and a shared node is held only when every reader is. If join J′ holds a node of
J's build side, J′'s probe edge lies on every path from it, so J′ is either inside J's build
side (it resolves first, by induction) or above J, holding J itself. Holding is acyclic because
the plan is, so the lowest join no other unfinished join holds can always finish its build. No
queue grows to make this true: what waits sits in a buffer, which the plan shows and the
estimator charges. The two shapes: two roots whose builds wait on each other's probe source run
because each probe edge ends at a buffer, and a join reading one source on both sides runs
because the source feeds the build directly and the probe through a buffer. On a tree the
argument is shorter: the build subtree is disjoint from the probe subtree, completing the build
lifts the hold, and nested joins resolve outermost-first.

Several roots run as one plan through `run_roots`, which calls `validate_dag` first and answers
one batch list per root, each with the rows that root alone answers. A single tree goes through `run`,
which needs no such proof: a tree never needs a buffer.

**The concurrency cap.** `run_roots` takes an optional cap: at most that many roots run at
once, which bounds the executor state alive together. Roots are admitted in root order, the
first `cap` at the start and the next whenever an admitted root finishes, all its lanes done or
its limit satisfied. A root waiting for admission is held by the cap over its region, stopping
at buffers as a join's hold does, since the cap lifts. So "the only unbounded storage is a node you can see" (below) applies to
every root that can wait, the roots of ordinal `cap` and above: an edge into its region from outside ends at a
buffer, or `validate_cap` refuses the plan as `UnbufferedHold` naming the root. Between that
buffer and the source only stateless nodes may run, or the plan is refused as
`UncappedAccumulator`: state below the buffer would escape the cap. A shared source
is in no root's region, so it never waits on an unadmitted root: it runs on into that root's
buffer. In `validate_dag`'s wait-for graph a waiting root waits only on the roots before it
finishing, never on its own region, and a join inside it never waits on its cap, which lifted
before any of its steps.

Livelock has the same answer. Only a join can block a batch, in two ways. It can wait on its
other side: orienting the tree so the build side is the left child removes that wait, because at
equal heights the leftmost node wins and the build subtree drains first. At its build gate, it
waits on the other lanes of its own build side. That wait ends, because each build lane fills or
ends, and no build waits on its own join.

**A hold that lifts stops at a `GpuHoldBuffer`.** The buffer is held and nothing below it is, so
its subtree runs during the build, and what waits is the buffer's input, after the filters and
projections below it. A held buffer stays in the schedule: it takes each batch it is offered
into its lane's store and emits nothing, and a lane offered nothing is not ready. Unheld, it
emits its store in arrival order, then forwards as batches arrive, one batch per lane per step,
so the queue above it stays at one. A limit's hold never lifts, so it does not stop at a buffer
and takes it out of the schedule. When a join's hold or the cap lifts, the driver re-checks each
buffer it covered, since a buffer's readiness reads the hold.

> **The only unbounded storage is a node you can see.** A queue between two ordinary nodes
> stays self-bounding at one batch per lane, as "Queues need no cap" says. Validation
> refuses any plan where an edge into a held region carries batches from a producer outside
> it and nothing on that edge or below it, inside the region, is a hold buffer. That
> includes a shared source read from inside a hold. Unbounded storage exists only in
> accumulators and hold buffers, which the plan shows and the estimator charges.

The check is `validate_roots`, per join: an edge out of a member of the probe region, or the
probe edge itself, to a producer outside the region is refused as `PlanError::UnbufferedHold`
unless a buffer reads it. On a tree nothing enters a region but through a buffer, so no
single-query plan is refused. `validate_dag` adds the cap's rule and the wait-for graph: a join
in its build phase waits on each hold whose region holds a node its build side reads, a root
waiting for the cap on each hold whose region holds a node of the roots before it, and a cycle
is refused as `PlanError::HoldCycle`. Under the rule above none forms; the graph is that argument made
mechanical.

Hash skew needs one decision and no mechanism. Empty scatter outputs are dropped at the
emitter, so nothing empty traverses a chain, and a lane that receives nothing runs only to learn
its inputs are finished and make its `MarkDone`, where only an aggregate's init answers anything:
its identity row, keyless. A join
whose build lane got nothing still answers it, through `set_build(None)` ([Joins](#joins)). Its
build gate counts that lane as ready when the lane's build side is done.

The schedule is maintained incrementally: a rank order from (height, order) computed once, a
ready bitset over it, per-node ready-lane counters, and hold counters — counters rather than
flags, since one node can sit in two joins' probe regions. Holds are regions, lists of nodes
the index computes once (`PlanShape.regions`, `JoinShape.probe`, `PlanShape.cap_regions`): a
building join holds its probe edge's, a satisfied limit its own node's, the cap a waiting root's. A pick is the lowest set bit. A step re-checks the node
that ran and every node that reads it; a join's hold lifting or a root's admission under the cap
also re-checks the hold buffers it covered (`hold_lifted`, `report_root`). Nothing else can have
changed. A join lane's readiness reads the build gate, which reads every lane's build slot. The
re-check of a reader covers all its lanes, so the gate needs no counter. A naive rescan survives
as a test-only oracle compared pick by pick, since an incremental schedule that disagrees with it is wrong by definition. A Python model of the
single-tree rules (no shared source, reader queue, region, hold buffer, cap or retirement) — the scheduler, both drivers, the accountant, operators over pandas — is
`scripts/exec_model/`, which is where a rule is cheapest to argue with; build-test.md says what
it runs. By default two things differ at the empty case. Its driver answers nothing where the
sink received nothing (`partitioned_driver.py`, `results`); the engine's answers one zero-row batch
under the sink's input columns (`Driver::answers`, one answer per root). Its accumulators emit one
empty batch even over no arrival (`operators/accumulators.py`); the engine's lane that received
nothing answers nothing, but for a keyless init, which answers its identity row. Behind
`Fidelity.ENGINE` (`scripts/exec_model/fidelity.py`), which the reference's stages run under, both
halves are the engine's. The driver answers the sink's zero-row batch, recorded as no node's
emission. An accumulator over no arrival emits nothing; a lane whose arrivals were zero-row
batches emits one zero-row batch. The init (`AggregateInit`) drops zero-row batches uncalled, and
runs once over an empty input at done where nothing went out. A join whose build lane got nothing
calls `set_build(None)`; where its type owes nothing over an empty build, it drains its probe
uncalled. The scatter lanes rows by the engine's hash. By default the model runs the init as an
`Exec` instead, per batch, a zero-row one included, and its join sets each lane's build when that
lane's batch arrives (`single_partition_driver.py`), where the engine's waits for the build gate.
Behind `Fidelity.ENGINE` the join waits for the same gate: its lanes take their build only once
every build lane has a batch or is done (`PartitionedDriver.build_gate_open`). One rule differs
either way: the model still judges a mid-plan limit by its input (`partitioned_driver.py`), where
the driver now reads what the limit emitted (#234).

The unit that becomes ready is not always an output lane: a `PartitionAccumulator` has one
output lane and becomes ready one *input* lane at a time, and an emitter reads a single input
lane whatever it emits. Counting output lanes there gives a driver that never schedules a
merge's later lanes.

### Early exit at a limit

The driver holds the region of every satisfied interval (on a tree, its subtree), through any hold buffer. It keeps the count itself for one
carrier, a `GpuUnload` with a root-adjacent interval. Its
executor is per lane and the count is across lanes, so the count cannot live in the executor;
and nothing can signal "done" from below, because satisfaction is a fact about rows that have
already passed rather than about the next call.

The driver keeps one row count per such node, summed over every lane, and the node is satisfied
once it reaches `skip + fetch`; a pure offset has no such point and is never satisfied. A
satisfied node holds its **region**, the nodes all of whose paths to a root pass through it, so
the scan stops being scheduled and pulls cease through merges and emits alike. On a tree that is
the whole subtree. The hold goes through a `GpuHoldBuffer`, since it never lifts, and a buffer
inside it gives back what it keeps rather than emit it.

Under several roots a region can end at a shared source another root still reads. The edge from
inside the region to that source **retires**: its reader takes nothing more, what only it still
wanted goes back at once, and every row it will never take counts as abandoned. The other roots
read on, so a satisfied root never stops a source they need, and nothing waits in a queue for a
reader that is gone. A source whose every reader has retired is satisfied in turn and stops.
`Scheduler::satisfy` returns the retired readers, and the driver releases what they left.

A mid-plan `GpuLimit` is held the same way, but its input is one lane, so its executor keeps the
only count of it and makes every cut. The driver counts the rows the limit emitted and holds it
once they reach `fetch`. A second count of its input would be a second computation of one
decision, free to drift from the first.

That is a join's hold with the direction reversed — a join's lifts when the build completes, a
limit's never lifts — so the two share a release path that drops every in-flight batch, which is
why a run can legitimately end with lanes not done and queues non-empty. A satisfied node is
marked done as it is held, so the hold cannot strand its parent; `LIMIT 0` is the case that
forces it.

### Memory accounting

Prevention at plan time, detection at run time.

**Plan time** is the estimator above, rendered per node in each plan golden's `--- memory ---`
section. Because `GpuMergePartitions` polls round-robin, all N lanes are live at once, so the
estimator charges the full multi-lane section — N × (per-lane executor state + one in-flight
batch) between the loader and the merge point. A `GpuHoldBuffer` is charged everything its input
emits, counted with the accumulators, and passes its input's batch size on unchanged.
`estimate_roots` prices several roots as one plan, numbered by `PlanDag`'s post-order. A shared
source is one node: it is charged one batch per lane once, takes one share of the budget, and
its amplification is the largest along any reader's path. Nothing holds it back longer, since a
valid plan has no reader that waits on a hold without a buffer, and what a held reader keeps is
charged at its buffer.

**Run time** the driver keeps a running total incrementally — `resident` is Σ `byte_size` over
the driver-held in-flight batches plus Σ cached `resident_bytes()` over live executors. A batch is
held once, however many read it: its `Charge` is refcounted over its holders — the queue entry,
each share a reader took, a buffer's store — and its bytes leave, and the release is counted,
when the last holder lets go. That may be a buffer keeping a share after every reader has taken
the batch. A batch a hold buffer keeps is still in flight: it moves into the store with its
charge, and stays held until the buffer emits it or the run releases it.

Per call: pre-check `resident + scratch_bytes(rows, bytes)` against the budget; execute; remove
consumed inputs, add outputs at actual `byte_size()`, refresh that one executor's figure, and
post-check. The three calls that consume their executor skip the post-call read and forget the
slot instead, a consumed executor holding nothing. `CallStats.scratch_bytes` is measured on the
CPU backend, so model quality is observable there and under-estimates are recorded with their
magnitude. No device executor measures it (`None`), so a device under-estimate goes unrecorded.

Four things in `executor/driver/accounting.rs` are load-bearing.

- **The executor total is a cache refreshed one slot at a time**, never a sum over live
  executors — which would force the accountant to hold references to executors the driver owns
  mutably.
- **A batch's size is read once, when it is held, and the same figure is released.** An Arrow
  batch recomputes its size by walking every array, so a second read is a second chance to
  disagree, and the total would drift with nothing going red.
- **Holds and releases are counted, not netted.** A total back at zero is also what releasing
  something never held would leave behind. This is the invariant on the early-exit path, where
  a satisfied limit ends the run with queues full and every one of those batches released.
- **The peak is an observation and the checks are the enforcement**, and they do not see the
  same total: the peak is raised where a batch enters a queue, while the post-check runs after
  the emitting executor's slot has been refreshed or forgotten. A buffering node holds its state
  and its output alive together for the length of one call — exactly what `cudf::concatenate`
  does — so its transient raises the peak and no check sees it. A budget below a reported peak
  can therefore complete: after the call, the state really is gone.

**What prices a transient is the pre-check, so pricing it is an obligation.** An accumulator's
`scratch_bytes` on its emitting call must include the output it is about to build; the model may
consult `&self`, which is what that permission is for. A model that returns zero there is not a
cheap call, it is a guard switched off, and it fails open. One exception stands: an init's done
call, where nothing went out, is priced at zero on both backends, for an identity row of one.

**Model ≥ measured is not an invariant.** `scratch_bytes` rests on a cardinality figure for a
join and assumed selectivity for a filter, so it will sometimes come in low. The accountant's
contract is "fail cleanly when an accounted total at a check point exceeds budget", not "the
budget is never exceeded" and not "the peak stays under it".

Three rules were measured rather than designed, over the whole corpus under a 2 GiB accountant;
the cases are in [`archive/designs.md`](archive/designs.md).

- **`resident_bytes()` is a total for the accountant to check, never a numerator for a per-row
  cost** — only the executor knows which part scales with build rows. Dividing it mispriced one
  call at 2.0 TB and declined a query whose whole run peaked at 11.5 MB.
- **A memory bound asserted at one partitioning asserts about one shape of arrival**: two
  corpus queries passed at one layout and failed at two.
- **Zero rows is not zero bytes, and a zero peak is a defect.** A batch of no rows still costs
  its schema; an empty lane emits no batch at all, which is a different thing — except a keyless
  init's, which emits its identity row.

### Determinism rules

Batch boundaries are a pure function of the plan and the observer's decisions: the loader's come
from the committed mapping, or from `plan::batch_shape` over it after a prune,
Exec ops are 1:1, accumulators emit at defined points. The remaining scheduling freedoms are
pinned.

- **Every `BatchForwarder` lane cycles its source list in order** — for `GpuMergePartitions`,
  round-robin over lanes by index, skipping the empty and retiring the finished. Chosen over
  draining lane by lane deliberately: it keeps "a lane makes progress alongside the others"
  true, at the cost of N live lanes, which the estimator charges and a parallel driver would
  cost anyway.
- **`cudf::merge` tie order**: input tables are passed lane-major, lane 0's batches in stream
  order, then lane 1's, regardless of arrival order.
- **No sort here preserves tie order.** DataFusion's `lexsort_to_indices` and cuDF's
  `sorted_order` are both unstable, so which of two tied rows an ordered `LIMIT` returns is
  decided by neither engine's contract. The accumulating sort still orders and slices rather
  than taking a top-N, because a heap's selection moves with arrival and a slice's does not.
- Order pinning is part of *result* determinism, not just golden stability: float aggregation
  sums in stream order, so an unpinned order changes low bits.
- **A root-adjacent limit counts across lanes**, so which rows an unordered `LIMIT` returns
  depends on the order batches reach the sink. Inserting a merge would not change that — it is
  round-robin, so it interleaves lanes too — and an ordered limit is unaffected, since a sort
  delivers one lane and one batch before the sink sees anything.

**These rules pin execution for a given plan, not across plans.** Two plans for one query may
legitimately return different rows where the SQL does not determine them, which is what an
unordered `LIMIT` is. Results are compared row-sorted, so emission order is not part of the
contract — except where a line says `no_sort` (build-test.md's Notes say which compares that
reaches). There the **answer rule** holds it, the one an `opt` answer meets the written one by:
the sequence of `ORDER BY` key tuples row by row, the rows tied on them as a multiset, and the
run at a sort's `fetch` cut by its keys and count only, since the cut may take other tied rows. A
key outside the output compares the rows in sequence; an unordered `LIMIT` is held by its count.
The keys come from DataFusion's plan of the query at one partition
(`test_support/order_hazard.rs`), since neither engine's sort keeps tied rows in place. What must hold is that one plan run twice gives the same rows in the same batches.
Not in the same order: a device hash or nested-loop join writes its pairs through an atomic
cursor, so its row order varies run to run. A float reduction above one, or any on the device,
can then move in its low bits, which is what `golden(…, approx_std)` and `duckdb(…, approx)`
exist for.
A selection by position above such a join — a limit with no sort between, or a sorted cut
between tied rows that differ — would keep different rows per run, so no device cell is enabled
over one (`test_support/order_hazard.rs`). A cross join emits build-row-major on both engines and
is not such a join.

### Zero-row batches change no answer

**Requirement: a node's output rows do not change when zero-row batches are added to or removed
from any of its inputs, anywhere and in any number.** "No batch" and "a zero-row batch" are then
the same arrival as far as rows go. Only the batch count and boundaries may differ.

Every node meets the rule but a keyless merge, which answers one row over zero-row arrivals and
nothing over none; no plan feeds it either, since every keyless init answers a row per lane. A
keyless init answers its identity row at done where nothing went out, so a lane that got no
batch answers as one that got only empty ones. The limit
([#214](archive/archived-tickets.md#t214), stale) drops a zero-row batch on both engines, which changes
the batch count and no row.

A new node meets the rule by construction: what it owes over an empty input, it owes over no
input.

A query's answer is the same rule one level up: a root that received nothing answers one zero-row
batch under the sink's input schema, made by the driver (`Driver::answers`) and recorded as no
node's emission, so an answer's schema never depends on how its rows ran out.

## Prototypes

Prototype code measures an idea; it does not ship. It lives in
`peacockdb-core/src/prototypes/<name>/`. The component is compiled only under `test-support`, as
`test_support/` is, so `cargo build` cannot name it. Its facade, `prototypes/mod.rs`, follows
`test_support`'s rules. Each prototype's module doc says what it is and the scale it runs at.

**No file outside `prototypes/` and the tests names `prototypes`**, `lib.rs`'s declaration
aside: not as a path, an alias or a brace-list item. The engine never depends on a prototype.
`cost-report`'s `test_source_formatting/prototypes.rs` enforces it.

- **`fuser`** (query-fuser). It fuses N tp1_single plans into one DAG on the driver's fused
  plans ([Execution](#execution)). Only sources are merged: the scans of one file become one
  `SharedSource` over the union of their columns and row groups. Each reader selects its own
  columns through a column-ref `GpuProject`, or reads the source itself. Three shapes stay
  unshared, with the reason recorded: a scan a limit cut to a prefix (`limit-cut`), a scan whose
  columns would gain NULLs (`nulls:<col>`), and a rows-only scan beside column scans, or a lone
  column scan beside rows-only ones (`rows-only`). Every reader of a shared scan inside a hold is buffered or re-reads the table,
  as a chooser decides. The benchmark's chooser and its concurrency cap are plain functions of
  the sf40 baseline's numbers and the rmm pool, written down in `designs/query-fuser.md`. It reports, without executing, the identical subtrees above the shared
  sources and what merging them would save (the merge hint), and what overlapping loads with
  execution would save (the pipelining hint). It runs at sf40 only. A batch runs on the device
  through the benchmark harness's parts in `test_support` (its pool, cache, protocol and trailer)
  and the `prototype_fused_benchmarks` target, by hand on the H100 (build-test.md, "Fused
  batches"). Its rules and format: `designs/query-fuser.md`.

## The wire format

**The flat buffers** are the serialized plan (`flatbuffers/gpu_plan.fbs`) — the only thing
the C++ side ever sees of a query. Wherever this page says "the flat buffers", "the wire
format" or "serialized", that is what it means.

What crosses is not the plan tree. It is a menu of parameterized kernels whose nodes exist
to be addressed: the recipe writer (`wire/`) emits one node per call a driver will make, and
each node's recipe publishes the post-order sequence numbers its calls name. The vocabulary
is frozen: a kernel takes a whole input and answers with a whole table, and a driver that
wants less asks for it by calling more often rather than by changing the node. A join is the
exception: one `CudfJoin` node read by a session that lives across calls ([Joins](#joins)).
[What the frozen surface costs](#what-the-frozen-surface-costs) is the bill.

Two spellings, and the prefix is the tell: `Cudf*` is a flat-buffer node table, the thing
the C++ dispatches on, with `GpuPlan` as the root table wrapping them. A `Gpu` name with no
`Cudf` is one of the engine's own plan nodes and never crosses.

Three of the thirteen wire kinds have no writer: `CudfCoalesceBatches` (batching is the engine's
own and needs no node), `CudfLimit` (a limit is a row range on the export) and `CudfWindow` (no
window function here yet, #143). They stay because the kernels behind them do.

**Statement order is the wire format**: FlatBufferBuilder is a no-interning bump arena, so
reordering writes changes bytes even with identical values, and
[`goldens/recipe-payloads.txt`](../testdata/goldens/recipe-payloads.txt) pins each
payload's bytes with a digest beside it. Regenerating it to silence a red defeats its purpose.

### From node to seqs

The mapping from a plan node to the seqs it addresses, and to the calls a driver makes:

| Node | seqs emitted | driven as |
|---|---|---|
| `GpuLoadParquet` | `CudfScan` | `execute_scan_rowgroups(seq, row_groups…)` once per batch, overriding the node's own list |
| `GpuEmpty` | a `CudfScan` stub, never called | none: a source that answers no batch, so no FFI call |
| `GpuFilter`, `GpuProject` | the same-kind node | generic map arm, one call per batch |
| `GpuAggregate` | `CudfAggregate{Partial}`, plus a `CudfProject{finalize}` for the single-node shortcut | per batch with rows; at done, if nothing went out (`AtDoneIfNothingOut`), the same seqs, the first handed no input |
| `GpuSort` | `CudfSort` | map arm per batch; per-batch `fetch` for a top-N |
| `GpuAccumulateBatchesAndSort` | `CudfSort` + `CudfSortPreservingMerge` | per-batch sorts, then one merge call at done |
| `GpuMergeSortedPartitions` | `CudfSortPreservingMerge` | one merge call over all sorted handles, lane-major |
| `GpuCoalesceAllBatches` | `CudfCoalescePartitions` | one collapse call over the lane's batch handles |
| `GpuAggregateBatches` | `CudfCoalescePartitions` + `CudfAggregate{Merge}`, plus a `CudfProject` where it finalizes | one concat and one aggregate per compaction and again at done; the project runs once, at done |
| `GpuEmitPartitions` | `CudfRepartition(Hash, 1→N)` | repartition arm, one call per batch → N handles |
| `GpuHashJoin`, `GpuCrossJoin`, `GpuNestedLoopJoin` | `CudfJoin`, a leaf | `join_build(seq, build)` once per lane, `join_probe` per probe batch, and `join_finish` at done for the five finishing types |
| `GpuLimit` | none | `slice_handle` on the two straddling batches, nothing on the rest — the bounds are runtime values |
| `GpuMergePartitions`, `GpuUnion`, `GpuInterleave` | none, beyond the union's branch projects | routing in the driver, zero FFI calls |
| `GpuHoldBuffer` | none; its recipe is `None` and its child's seq passes to its parent | a driver-owned per-lane store, zero FFI calls |
| `GpuUnload` | none | `result_from_handle` per handle over the driver's row range; batches outside an interval are released without a call |

Three facts about the C++ side are what make this drivable. `execute_node` is stateless per seq
— its state is the handle registry (and, under timing, a count of calls per seq that names
a region and changes nothing), inputs are consumed per call, outputs get fresh handles — so
calling one seq once per batch is legal. A join session is the one thing addressed by seq that
outlives a call, and it is reached by the four `peacock_join_*` symbols rather than by
`execute_node`. The collapse arm concatenates whatever k handles
it is passed, the merge arm merges any k>1 sorted handles, and the repartition arm takes exactly
one handle and scatters it into the plan-declared N; none of them cross-checks handle counts
against the plan tree. And stats
come back per output handle per call, so a per-node figure is this side's fold over its calls.

**A fused plan crosses as one buffer.** Several roots share one seq space: `GpuPlan.roots`
holds them in order, and a single query's plan still sets `root` alone, so its bytes do not
change. A plan setting both is refused. A node several parents read, a shared source, is
written once: every later parent holds the same offset (`Writer::reuse`). Both sides number by
first visit. The Rust walk is `PlanDag`'s, and `NodeSession::index_post_order` keeps a visited
set, so the node takes one seq, at its first visit, on both sides. The recipes are indexed by
`PlanDag`'s post-order, one per node (`attach_recipes_for_roots`). A `GpuHoldBuffer` is not on
the wire: its reader takes its child's offset, which for a buffered shared source is the
source's own.

**Every aggregate merges as state and finalizes in a project**, so both engines evaluate the
same expression and agree by construction rather than by two implementations happening to
match. Two appended fbs values buy that: `UnaryOp.Sqrt`, so a finalize can be written, and `AggregateMode.Merge`, so a merge can be only a merge: these plans
stack two merges, per lane and then across lanes.

Four additive ABI symbols exist for what a frozen node cannot carry. An fb node's fields are
plan constants: three of the symbols carry what is decided per call, and the fourth gives one
batch a second owner:

- `peacock_executor_execute_scan_rowgroups` — the scan arm otherwise emits every map entry in
  one call, so incremental loading is impossible.
- a row interval on `peacock_result_from_handle` — a root-adjacent limit would otherwise export
  whole batches and drop rows on the CPU, shipping an unbounded `skip` prefix over PCIe.
- `peacock_executor_slice_handle` — a mid-plan limit would otherwise hold every row ahead of the
  ones it wants, because frozen bounds are only correct against a table starting at row 0 of the
  stream. `OFFSET 1000000 LIMIT 10` would hold a million rows to return ten.
- `peacock_handle_duplicate` — every call consumes its input handle, so a batch two consumers
  read needs a second handle. The duplicate shares the original's columns and allocates nothing;
  it does not consume the original, and its producer is the original's.

The two limit symbols are not interchangeable: one produces a result, the other a handle.

`peacock_key_summary` is no node's call. An observer calls it on a resident build batch. It
returns the range, the NULL count and at most 50 distinct values of one key column, and it does
not consume the handle.

### From flat buffer to cuDF call

One row per wire node kind: what the plan hands the C++ side, and the cuDF it turns into.

The middle column is the fields that change what the call does — `input` / `inputs` are the
tree and are not repeated, and a field nothing reads is called out, because a wire
field with no consumer reads as a knob (#132).

| Node | What steers it | The cuDF it becomes |
|---|---|---|
| [`CudfScan`](../flatbuffers/gpu_plan.fbs) | `file_paths`, `projection`, `rows_only`, and the row groups — which every load supplies per call (`execute_scan_rowgroups`, how one node loads a batch at a time) rather than in the node, leaving `row_groups` and `batches[p]` read but unwritten; `batch_size` **is read by nobody** (#132) | [`scan.cpp`](../cpp/src/operators/scan.cpp) — `read_scan_table(opts)`, a one-chunk `cudf::io::chunked_parquet_reader` ([cuDF options](#cudf-options)), over the file's bytes in the process's pinned host cache when it holds them, else over the path, with `set_row_groups(...)` and `set_columns(projected)` set on `opts` first. Columns are read by their declared names; `survivor_metadata` refuses at plan time a declared schema that renames or reorders a column the scan reads. `limit` is deprecated, its slot kept: a scan's limit is a `GpuLimit` above it or the unload's interval. Under `rows_only` it decodes nothing: it reads the counts of the call's row groups (all of them if the call names none) from the footer and builds `__rowmarker__` |
| [`CudfFilter`](../flatbuffers/gpu_plan.fbs) | `predicate`, `projection` | [`filter.cpp`](../cpp/src/operators/filter.cpp) — the mask from `cudf::compute_column(tv, predicate)`, or from `build_column` when the AST cannot take the predicate (LIKE, CASE, a scalar function), then `cudf::apply_boolean_mask(tv, mask->view())` |
| [`CudfProject`](../flatbuffers/gpu_plan.fbs) | `exprs`, `aliases` | [`project.cpp`](../cpp/src/operators/project.cpp) — `cudf::compute_column(tv, ast)` per AST-able expr; a bare `ColumnRef` is the input's own column, shared, and what `cudf_ast_can_evaluate` refuses takes `build_column` instead — among others LIKE, CASE, a scalar function, a binary with a decimal operand or a string literal, and a decimal literal not directly under a cast to `Float64` or `Int64`. No expression at all is refused |
| [`CudfAggregate`](../flatbuffers/gpu_plan.fbs) | `mode` (Partial or Merge; any other mode is refused, naming it), `group_exprs`, `aggr_funcs` (each with `args` and `state_names`; its `ddof` is read by nobody, since the finalize is a project), `grouping_sets`, `aggr_input_schema` | [`aggregate.cpp`](../cpp/src/operators/aggregate.cpp) — one request builder, `add_requests`, turns each function into cuDF requests over the columns its `args` name, once per node; `grouped_aggregate` runs `gb.aggregate(requests)` over `groupby{keys, null_policy::INCLUDE}`, and `grouping_set_aggregate` runs the same requests once per set. Every state column is named from `state_names`. With no group keys and no `stddev` or `var` it is `cudf::reduce` to one row; a keyless node holding one runs the groupby on one constant key, dropped after; handed no input — an init's done call — it aggregates a zero-row table of `aggr_input_schema`'s types |
| [`CudfJoin`](../flatbuffers/gpu_plan.fbs) | `join_type` (the nine), `keys`, `filter` + `filter_columns` (residual), `null_equals_null`, `build_schema` / `probe_schema` (an absent side's types, and a pad's), `projection`, `chunk_bytes` (the pair scratch budget per call; default `JoinLimits.DefaultChunkBytes`, 1 GiB; 0 refused) | [`join_session.cpp`](../cpp/src/operators/join_session.cpp) — a leaf `execute_node` refuses: the tables arrive through `peacock_join_build` and `_probe`, which hold one `cudf::hash_join` or `distinct_hash_join` across every batch where the join has keys and its residual does not take the `mixed_*` path. Pairs come from `hash_join::inner_join` / `left_join` sized by their `*_size` twins, rows from `distinct_hash_join::left_join`, `mixed_left_semi_join` or `conditional_left_semi_join`, and the keyless arms from `conditional_inner_join` / `conditional_left_join`, `cross_join` where there is no condition either, or a chunked cross of index columns. Anti is semi's complement everywhere; no `full_join` and no `*_anti_join` form is called |
| [`CudfSort`](../flatbuffers/gpu_plan.fbs) | `exprs` (`asc`, `nulls_first` per key), `fetch`, `preserve_partitioning` | [`sort.cpp`](../cpp/src/operators/sort.cpp) — `cudf::sorted_order(keys, orders, null_orders)` then `cudf::gather`, and [`cudf::slice`](../cpp/src/operators/sort.cpp) when `fetch` makes it a top-N — read as none at 0 ([#217](archive/archived-tickets.md#t217)) |
| [`CudfCoalesceBatches`](../flatbuffers/gpu_plan.fbs) | `target_batch_size` — **read by nobody** (#132) | [`dispatch.cpp`](../cpp/src/operators/dispatch.cpp) — `execute_passthrough`: the child's table, untouched. A GPU node is one materialized table, so there is no batching to do |
| [`CudfCoalescePartitions`](../flatbuffers/gpu_plan.fbs) | nothing | [`node_session.cpp`](../cpp/src/node_session.cpp) — `cudf::concatenate(views)` over the input partitions; a single input has nothing to collapse and passes through |
| [`CudfRepartition`](../flatbuffers/gpu_plan.fbs) | `kind`, `num_partitions`, `hash_exprs` (key ordinals) | [`node_session.cpp`](../cpp/src/node_session.cpp) — `spark_hash_partition(tv, key_cols, n)`, ours rather than cuDF's murmur3, then [`cudf::slice`](../cpp/src/node_session.cpp) per partition into a view sharing the partitioned table's column owners, no copy |
| [`CudfSortPreservingMerge`](../flatbuffers/gpu_plan.fbs) | `exprs`, `fetch` | [`node_session.cpp`](../cpp/src/node_session.cpp) — `cudf::merge(views, key_cols, orders, null_orders)`, k-way and order-preserving; a concat fallback with no keys or one input, which drops the fetch ([#204](tickets/system-hardening.md#t204)) |
| [`CudfUnion`](../flatbuffers/gpu_plan.fbs) | `inputs`, `interleave` | [`union.cpp`](../cpp/src/operators/union.cpp) — `cudf::concatenate(views)`. Branches are planned independently, so one column can land a different cuDF type per branch; the planner's per-branch projects — a cast where a type differs, a rename where a name differs — align them before the concatenate, which refuses mixed types |
| [`CudfLimit`](../flatbuffers/gpu_plan.fbs) | `skip`, `fetch` | [`limit.cpp`](../cpp/src/operators/limit.cpp) — `cudf::slice(tv, {skip, end})`, and the whole table returned untouched when the range covers it |
| [`CudfWindow`](../flatbuffers/gpu_plan.fbs) | `window_exprs` (partition keys, order keys, frame bounds, out decimal scale) | [`window.cpp`](../cpp/src/operators/window.cpp) — `cudf::grouped_rolling_window(keys, arg, preceding, following, min_periods, agg)`, which preserves input row order |

Two things recur. **A node handed one input reaches no kernel** where all it does is change
the layout rows sit in — one table has no layout to change — and **two nodes need more than
one call**, because cuDF has no fused form for filter's mask-then-apply or sort's
order-gather-slice.

The nested loop is the join to read separately. With a condition the AST takes it is one
conditional join. With none it can — a decimal operand, a string literal — it crosses index
columns rather than rows, in chunks the session's budget bounds, and evaluates the condition
over each chunk on the column path. The work is still the cartesian product, which is why
broadcast joins ([#140](tickets/optimizer.md#t140)) would change the shape rather than the
constant.

### What the frozen surface costs

The wire vocabulary and the C++ operator set are kept as they are, which has a price.

**A new symbol per runtime-varying parameter.** An fb node's fields are plan constants, so
anything decided per call cannot ride the node, and each such field has cost a symbol of its
own. The unfreeze is per-call overrides: one `execute_node` variant taking an override struct,
one symbol instead of three, after which the next such field costs nothing.

**Nothing on the surface makes a table out of nothing**, bar one: an aggregate handed no input
aggregates the zero-row table its declared input describes. `PlaceholderRowExec` is a table of
literals with no input at all, and is refused ([#158](tickets/optimizer.md#t158)). The unfreeze
is one call — a table of a schema and a literal row count — and the CPU answers the shape, so
it is one where the oracle disagrees with the engine it checks. A join over an absent side
needs no such call: the session answers it from the plan's side schemas.

**The ABI is already more general than the node semantics.** `execute_node` writes into
`out_handles` with an `out_cap` and an `out_count`, so k outputs are expressible today and the
repartition arm uses that. What forbids a node from emitting two things is the fbs vocabulary,
where every node kind means one output — so "return the input beside the output" is an fbs
semantics change with no ABI change at all.

**Operators hand their columns over.** An engine running a node once per query would pay a
deep copy once per node; this one pays it once per node per *batch*. So no operator copies
where a move would do, bar the Welford merge's copies in `aggregate.cpp`: `merge_m2_input` copies
the mean and m2 into the struct cuDF reads, and each merged column is copied back out of it.
Elsewhere, project and window share their input's owners through `TableResult`, a filter's fused
projection selects from the table it just filtered, the aggregate releases groupby's key tables,
a join session moves its gathered columns into its output, and a bare `ColumnRef` evaluates to a
view of the input's own column rather than a copy of it.

## Interfaces

The **public C++ surface is two headers**: [`peacock_gpu.h`](../cpp/include/peacock_gpu.h)
and [`partitioning.hpp`](../cpp/include/peacock/partitioning.hpp). Everything under
`cpp/src/peacock/` is private to the library, with `plan_executor_internal.h` alongside for
what the tests reach into. Items called *de facto* below have no trait or abstract base, yet
other code is written against them, so changing one breaks a caller that never named it. The
Rust side's own traits — `Backend`, the executor families, `GpuNode` — are in
[Execution](#traits) above, beside the reasons for their shape.

The ABI is thirty-one symbols in seven groups: lifecycle (`peacock_gpu_version`,
`peacock_executor_create` / `_destroy`, `peacock_last_error`, `peacock_result_free`); the
node-by-node session (`begin_plan`, `execute_node`, `handle_release`, `handle_duplicate`, a second
handle over one table for a second consumer, `end_plan`); the per-call
entry points (`execute_scan_rowgroups`, `slice_handle`, `result_from_handle`,
`handle_schema`, a handle's schema without its rows, read by the test harness alone, and
`key_summary`, what one key column of a handle holds); the join
session (`peacock_join_build`, `_probe`, `_finish`, `_release`, below);
instrumentation (`install_rmm_pool`, `set_node_timing`, `set_nvtx_ranges`, `nvtx_push_range`,
`nvtx_pop_range`, `executor_collect_node_regions`, and `device_info`, the card's name and CUDA
runtime a benchmark's provenance names); the pinned host file cache, which is the process's and
not an executor's (`set_pinned_host_cache_bytes`, how the session option `pinned_host_cache_bytes`
reaches it; `pinned_host_cache_stats`; and `pinned_cache_prefill`); and two test hooks:
`peacock_spark_partition_ids`, which runs the murmur3 kernel over one Arrow C-data batch so the
Rust side can compare it against the production lane rule, and `peacock_handle_from_arrow`, which adopts one such
batch into the live session as a handle so the operator harness can hand an executor a table it
wrote.

**A join is a session, not a node.** A `CudfJoin` is a plan leaf: `execute_node` refuses it by
name, because its two tables arrive by call instead. `peacock_join_build(seq, build)` makes the
session over one build side — `build = 0` is a lane with no build batch, which is an empty build
side — and answers a join id from its own map in `NodeSession::Impl`, freed by
`peacock_join_release` or by `end_plan` with the plan. The session owns the build table, the
distinct-key table a `distinct_hash_join` views, the cuDF join object and the build-matched
column; it is not tied to a lane, so any lane may probe it. `peacock_join_probe` consumes one
batch and answers exactly one table, possibly of zero rows — or handle 0 for LeftSemi, LeftAnti
and LeftMark, which answer only at `peacock_join_finish`. The executor calls `finish` once,
after the last probe, and only for the five finishing types, as the recipe names it. Called for
any other type, it answers handle 0. Two refusals leave the session
standing, an unknown join id and a probe after finish; anything else ends the query, as
`execute_node` does. Each call opens one region, `(seq, partition 0, call_index)`.

Three conventions the signatures do not carry:

- **A row range is `[offset, offset+length)`**, `UINT64_MAX` meaning to the end, an offset
  past the end empty, an overrun clamped. It is the same convention on `slice_handle` and
  `result_from_handle`, which are otherwise the two halves of the limit rule — one produces
  a handle, the other a result.
- **Instrumentation is process-global and off by default; the benchmark harness and the
  timing tests are what turn it on** — `peacock_gpu_benchmarks`, `prototype_fused_benchmarks`,
  `test_node_timing`, two `gpu_tests` cases in the GPU backend, and the gtest fixtures on both C++ tiers. Without
  the pool every cuDF intermediate is a `cudaMalloc`/`cudaFree` round trip
  ([#148](tickets/performance.md#t148)); the gtest binaries install it from their own `main()`, and this
  symbol exists for a Rust caller that cannot include the C++ header. Under `set_node_timing` every per-call entry point a node calls opens one region per output
  partition: a CUDA event recorded on the default stream at open and at close, the host clock
  around the whole call, and no sync inside — so a measured run is not a serialized one,
  which is what lets its numbers stand for the unmeasured run. A node's call pays one sync in
  either mode: the string case of `varlen_content_bytes`, which reads an offset back from
  the device. `key_summary` returns its answer to the host, so it waits for the stream. It
  copies the answer in one copy. `cudf::distinct_count` waits inside cuDF for the count, and
  `cudf::distinct` waits inside cuDF for its output size. Its one region is filed in
  `Measurements::observer`, so its waits reach no node's time. Device times do not exist when a node returns and are drained afterwards by
  `peacock_executor_collect_node_regions`. NVTX ranges are a separate switch, so a capture
  can name what it traced without timing it.
- **`peacock_executor_create` takes a byte limit it does not enforce.** Residency is the
  Rust driver's accounting; see [Memory accounting](#memory-accounting).

**[`NodeSession`](../cpp/src/plan_executor.h)** — *de facto*, and what the node-by-node FFI
entry points are thin wrappers over. Nodes are addressed by canonical post-order sequence,
the same order the recipe writer numbers in, so child handles align across the boundary;
input handles are consumed and `out_stats` is filled per output partition. PIMPL, so the
header exposes no cuDF internals; the handle registry lives in that `Impl` and is not a type
of its own (below).

**[`TableResult` / `NodeStats`](../cpp/src/plan_executor.h)** — the two value types every C++
path returns. A `TableResult` is one `shared_ptr` owner and one `column_view` per column, plus
the names: two handles may view one column, so a scatter's N partitions are row slices of one
partitioned table and copy nothing. A column is freed when the last handle viewing it goes, and a
slice pins its parent column rather than the whole table. Five constructors build every one of
them — `owning` from a fresh `cudf::table`, `slice`, `select`, `with`, and `of` from shared parts,
which a project and a join's two sides use ([`table_result.cpp`](../cpp/src/table_result.cpp)). The
default constructor is private. `owning` and `of` refuse a table of no columns and one whose names
or owners do not number its columns; the fields stay public, so `register_handle` checks again. Consumers read `view()`; four fetch sites
copy on purpose and say why — the session's `slice_handle` and sorted-merge fetch, and the limit
and sort operators' own fetch slices — because a view there would pin the whole batch, which is
the memory those copies exist to give back. `NodeStats` carries only what C++ alone can measure —
rows and var-length content bytes, the latter read from a column's own first and last offsets so
that a slice counts its own rows and not its parent's. The byte formula itself lives in Rust
(`src/common.rs`) so the two engines cannot drift, and C++ prices nothing.

**What sharing costs.** A lane that does not drain keeps all of the partitioned table alive, not
just its own rows, which is worse under skew than N copies were. And the driver prices each lane's
batch alone, so a released lane's bytes leave the model while the device still holds them behind
a sibling ([#265](tickets/memory.md#t265)). The per-partition device times of p1..N−1 also
collapse, to the cost of a CUDA event pair: between a `p > 0` region's two events there is now
only a `slice`, which is host-side bookkeeping. p0 still carries the scatter itself.

**[`NodeInputs` and the operator dispatch](../cpp/src/peacock/operators.h)** — the contract
every operator translation unit shares: one `execute_*` per wire node kind `execute_node` runs, plus `take_input`
to resolve a child and `execute_one` to run a node over inputs given by value. `NodeInputs`
is a parameter rather than a thread-local, and that is deliberate: an anonymous-namespace
thread-local forks when the file is split, so one half would read the other's inputs
(coding-style.md carries the case).

**[`peacock::partitioning`](../cpp/include/peacock/partitioning.hpp)** — the second public
header: `spark_partition_ids` and `spark_hash_partition`, our own murmur3 at seed 42, bit-exact
with the cpu's lane rule rather than with Spark — the three departures are above — because cuDF
ships only standard murmur3. Both take the stream and memory resource
as trailing defaults, which is what makes them usable off device 0.

**[`ExprContext`](../cpp/src/peacock/expr.h)** — *de facto*. cuDF AST nodes hold references,
so something must own every sub-expression for the lifetime of the call; that ownership IS
the interface. `build_expr` takes an optional column map, which is how a mixed join's filter
ordinals are remapped onto its LEFT and RIGHT tables.

**[`GpuWorker` / `WorkerPool`](../cpp/tests/gpu/multi_gpu.hpp)** — *de facto*, test-only, and
the one place the multi-GPU rules are encoded as a type: a cuDF or cuVS object must be
destroyed on its owning device's thread, so every device gets a worker thread and a
persistent stream, and work reaches a device only by `submit`.

### The handle registry has no type

The C++ side keeps intermediates alive behind opaque `u64` handles, and that is not a class.
It is two fields inside the private [`NodeSession::Impl`](../cpp/src/node_session.cpp) — an
`unordered_map<uint64_t, TableResult>` and a monotonic `next_handle` — with allocation,
lookup, consume-on-read and erase written inline at every site that touches them. Erasing drops
a reference rather than freeing a table: what the last handle over a column drops is freed. Timing adds
a third map keyed by the same handles, `RegionSink`'s producer of each, written at every
allocation site beside `next_handle++` and never erased; an adopted handle is filed there as
produced by no node, so a slice or export of it under timing is refused rather than charged.

So the consume-once rule the FFI documents ("input handles are CONSUMED") holds by convention
at each site rather than by construction, and only at run time: reading an already-consumed
handle throws `unknown input handle`, and `execute_one` throws when a node consumes a different
number of inputs than it was given.

A `HandleRegistry` with `insert` / `take` / `borrow` would put the rule in one place and make
double-consumption unrepresentable rather than merely detected. Nothing needs it yet, but no
type is holding this together.

## Rehash and the comet hash

A shuffle is `GpuEmitPartitions`, and both backends run it, so which lane a row lands in has to
be the same number on each. The hash is **Spark's murmur3 as implemented by comet**, seed 42,
on both. Neither available implementation would do: DataFusion's repartition uses ahash, and
cuDF exposes standard murmur3, which differs from Spark's spec in multi-column combine and null
handling.

So placement is identical by construction rather than by agreement. The CPU side calls comet's
`create_murmur3_hashes` (`executor/cpu_backend/spark_partitioning.rs`), the GPU side owns a
bit-exact kernel (`spark_hash_partition.cu`) and reuses cuDF only for the scatter, and a live
gate (`peacock_spark_partition_ids`, `cpu_backend/gpu_tests/murmur_conformance.rs`) proves the two
agree over the same bytes. **The gate calls production `rows_per_lane`**, and that is the whole of
its value: a gate that compares the kernel against a second copy of the rule stays green when the
seed, the `pmod` or the lane arithmetic moves under it, and proves only that the two copies agree
([#201](archive/archived-tickets.md#t201)).

**The rule is comet's with three departures**, and which counterparty each departs from is the
thing to get right before changing either side. Comet is the shared implementation of Spark's
murmur3, not a promise of Spark's placement, and nothing outside this engine reads our lane numbers.

- A **decimal** key is cast to `Decimal128(38, s)` before comet sees it, so both sides hash 16
  little-endian bytes of the unscaled value. This one departs from **Spark**, which hashes 8 bytes
  at precision ≤ 18. cuDF's `data_type` carries no precision and the loader widens every decimal to
  Decimal128, so the kernel cannot pick Spark's width itself.
- Every **NaN** is canonicalized to one bit pattern before hashing. This departs from **comet**, not
  from Spark: comet hashes a float's raw `to_le_bytes()`, while Spark's `Murmur3Hash` goes through
  `doubleToLongBits`, which already collapses every NaN. So canonicalizing restores Spark's
  placement, and leaving it out would put `NaN` and `-NaN` in different lanes at tp4 while tp1
  equates them. `-0.0` folding to `+0.0` is Spark's rule and comet's both, and is not a departure.
- An **unsigned** key has no Spark type to match and no comet arm at all, so the rule is ours: cast
  by value to the next wider signed type (`UInt8`/`UInt16` to `Int32`, `UInt32` to `Int64`), and for
  `UInt64` reinterpret its bits as `Int64`.

Each is implemented twice, once per engine, and the gate above is the only thing holding the two
copies together.

## C++ executor layout

`cpp/src/`: `gpu_executor.cpp` (the C FFI), `node_session.cpp` (the post-order index, the
handle registry, the multi-partition dispatch — scan-map emission, collapse, k-way merge,
hash repartition, 1:1 map — the join-session map and its four entry points, and the timed
regions, the NVTX domain and the harness range),
`expr.cpp` (expression and AST building), `pinned_host_cache.cpp` (the process's pinned
host file cache: leases, eviction, reload on a changed file, the prefill, its size), `interval.cpp` (a date or timestamp ± an interval
literal, the column path's one interval arm), `key_summary.cpp` (the summary of a key column
that `peacock_key_summary` returns),
`table_result.cpp` (the handle's five constructors), `column_refs.cpp` (`column_ordinal` and
`column_at`),
`spark_hash_partition.cu` (the murmur3 kernel), and `operators/` (one `execute_*` per wire
node kind that `execute_node` runs, plus `dispatch.cpp` with the `run_kind` switch that `run_op` wraps, and the
join session in `join_session`, `join_columns` and `join_residual`, which no `execute_*`
reaches — `CudfJoin` is a leaf).

`execute_one` enforces **consumed == provided**: a node handed inputs must consume all of
them, or it ran against inputs the caller did not give it. That check is what makes the
positional `NodeInputs` contract safe, since nothing else names which child a `take_input`
resolves.

## Column indexing

Every reference is an ordinal into the child's output table, and a `ColumnRef` also carries the
column's name. The C++ reads the ordinal and checks the name, so a child that produced its
columns in another order is refused rather than read.

Where the ordinals come from and where they land:

| Reference | Written by | Read by |
|---|---|---|
| `ColumnRef.index` in any expression | [`expr_writer.rs`](../peacockdb-core/src/wire/expr_writer.rs), off the ordinal `planner/translator/expr.rs` read from DataFusion's `Column::index()` | `column_ordinal` / `column_at` ([`column_refs.cpp`](../cpp/src/column_refs.cpp)), through [`evaluate_column`](../cpp/src/expr.cpp), `build_column` and `cudf_ast_can_evaluate` (after which `build_expr`'s AST arm reads the index alone); the column path borrows the input's column rather than copying it |
| `projection` index lists on filter and join | [`node_writer.rs`](../peacockdb-core/src/wire/node_writer.rs), [`join.rs`](../peacockdb-core/src/wire/join.rs) | [`filter.cpp`](../cpp/src/operators/filter.cpp), [`join_columns.cpp`](../cpp/src/operators/join_columns.cpp) — gather by ordinal, and the name list is indexed with the same ordinal |
| join key pairs, `on=[(l@0, r@0)]` | [`join.rs`](../peacockdb-core/src/wire/join.rs) | [`join_session.cpp`](../cpp/src/operators/join_session.cpp) — ColumnRef only, anything else throws |
| `JoinFilterColumn{side, index}` | [`join.rs`](../peacockdb-core/src/wire/join.rs) | [`expr.cpp`](../cpp/src/expr.cpp), [`join_residual.cpp`](../cpp/src/operators/join_residual.cpp) — remaps a filter-schema ordinal onto the mixed join's LEFT/RIGHT tables |
| sort keys, hash keys, group keys | [`node_writer.rs`](../peacockdb-core/src/wire/node_writer.rs), [`aggregate_writer.rs`](../peacockdb-core/src/wire/aggregate_writer.rs) | [`sort.cpp`](../cpp/src/operators/sort.cpp), [`node_session.cpp`](../cpp/src/node_session.cpp), [`aggregate.cpp`](../cpp/src/operators/aggregate.cpp), all through `column_ordinal` |

Every `ColumnRef` read in `cpp/src/` goes through `column_ordinal`, bar `build_expr`'s AST arm and
the join-filter arms, which read an ordinal into the filter map.

### What guards it, and what does not

A `ColumnRef` is checked for its index and its name: `column_ordinal` refuses an index past the
width (naming both), a reference with no name, and a name other than the column's (naming both),
as the planner does in `expr_physical.rs`. A `TableResult` is built only through its
constructors, which refuse a table whose names or owners do not number its columns;
`register_handle` checks again because the fields are public. A union branch named otherwise is
projected to the union's names (`cast_branch`). A scan's declared names are checked against the
file at plan time (`survivor_metadata`). Under all of it cuDF bounds-checks column access:
`table_view::column(i)` is `_columns.at(i)`. The FlatBuffers verifier checks only that offsets
and vectors are well formed.

**A child's column order is checked through its names alone.** The per-node golden records the
node line, its lane and batch lists, rows and bytes — not the column list and not the types, and
the bytes cannot help because both engines compute them from the plan's schema precisely so they
cannot drift. So a node that put a column under another column's name would give identical
per-node numbers on both engines, and the divergence would surface only at the root, for a query
whose corpus line names a result golden or an oracle.

## cuDF options

cuDF's defaults are not SQL's, and they are not DataFusion's. Every option below is a place
where taking the default would produce a plausible wrong answer rather than an error, so each
one is either set explicitly or carried in the flat buffers — and the ones carried in the flat buffers are carried
precisely so cuDF cannot infer something the CPU side did not. Two rows are the exception: the parquet reader and
the parquet source are set for speed, and every reader and source gives the same answer.

| Option | Set at | Value | What the default would do |
|---|---|---|---|
| `parquet_reader_options` | [`scan.cpp`](../cpp/src/operators/scan.cpp), passed to `read_scan_table` | `.columns(projected)`, `set_row_groups(map ∥ pruned)` | read every column and every row group; the row-group list is also how a partition reads only its own slice |
| the parquet reader | [`scan.cpp`](../cpp/src/operators/scan.cpp), `read_scan_table` | `chunked_parquet_reader` with `chunk_read_limit` 0 (`kScanChunkReadLimit`), which is one chunk per call. If several chunks come back, they are concatenated. `PEACOCK_SCAN_READER=read_parquet` switches to `cudf::io::read_parquet`, for a measurement. Unset or `chunked` is the default; any other value is refused by name. The variable is read once per process. `PEACOCK_LOG_SCAN_ROWS` prints `reader=` and `chunks=` | the same, on cuDF 25.02 and the H100: one chunk and `read_parquet` load sf40 `lineitem` within 0.2 % of each other, from the path or from pinned memory ([#232](archive/archived-tickets.md#t232)). It was chosen for a GB10 on 26.02, where `read_parquet` loaded q6 in 340 ms against about 60 ms. A limit above 0 splits the batch the plan already sized, and pays a concatenate. The answer is the same either way |
| the parquet source | [`scan.cpp`](../cpp/src/operators/scan.cpp), [`pinned_host_cache.cpp`](../cpp/src/pinned_host_cache.cpp) | the file's bytes in the process's pinned host file cache when the scan's lease holds them, else the path. The cache keeps whole files, least recently used out, and reloads one whose size or mtime moved. Its size is the session option `pinned_host_cache_bytes`, under `PEACOCK_PINNED_HOST_CACHE_BYTES`; unset is `min(host RAM, the cgroup memory limit) × 3/4`; `0` is off. **The cache and its option are process-wide:** one cache per process, and the last value applied wins (the human's decision, 2026-11-03). Only the benchmark harness applies the option (`apply_pinned_host_cache`), so any other run gets the default or the environment's. `peacock_pinned_cache_prefill` pins named files whole, or refuses before pinning any when they exceed the limit; the benchmark prefills its cases' files once per process, so no measured round reads the disk | each load `pread`s the page cache into kvikio's pinned bounce buffers before every copy, most of a large load's time ([#149](archive/archived-tickets.md#t149)). **The cost:** up to the capacity is pinned until eviction or exit, never swappable. A lease, not timing, keeps a buffer alive: eviction may run during another query but never takes a leased entry. Off with no CUDA device (`off no-device`) or on an integrated one. The cgroup limit is read from the root cgroup files, so it is seen inside a container's namespace and not outside one (`--cgroupns=host`) |
| `cudf::order`, `cudf::null_order` | [`sort.cpp`](../cpp/src/operators/sort.cpp), [`node_session.cpp`](../cpp/src/node_session.cpp) | per key from the flat buffers's `asc` / `nulls_first`, through `null_order_of` (`sort.cpp`), which both sites call: `BEFORE` when `nulls_first == asc`, since cuDF applies the null order before it flips a descending key | cuDF has no notion of the query's ORDER BY; the two sites must agree or a k-way merge would order differently from a sort |
| `cudf::null_equality` | [`join_session.cpp`](../cpp/src/operators/join_session.cpp), [`join_columns.cpp`](../cpp/src/operators/join_columns.cpp) | `CudfJoin.null_equals_null`, for every type ([Joins](#joins)) | `EQUAL` — NULL keys match, inventing rows SQL excludes |
| `cudf::out_of_bounds_policy` | [`join_session.cpp`](../cpp/src/operators/join_session.cpp), [`join_columns.cpp`](../cpp/src/operators/join_columns.cpp) | `NULLIFY` on the side that can be unmatched, `DONT_CHECK` otherwise | `DONT_CHECK` reads the `JoinNoneValue` sentinel (`INT32_MIN`) as an index and faults with `cudaErrorIllegalAddress` |
| `cudf::null_policy` (groupby) | [`aggregate.cpp`](../cpp/src/operators/aggregate.cpp), [grouping sets](../cpp/src/operators/aggregate.cpp) | `INCLUDE` | `EXCLUDE` silently drops the NULL group — tpcds q15's NULL `ca_zip` row disappears |
| `cudf::null_policy` (key summary) | [`key_summary.cpp`](../cpp/src/key_summary.cpp) | `EXCLUDE` for `distinct_count`. `cudf::distinct` keeps the NULLs as one row, and the null mask skips it | `INCLUDE` counts NULL as a value, so 50 values and a NULL lose their list |
| `cudf::null_policy` (rolling count) | [`window.cpp`](../cpp/src/operators/window.cpp) | `EXCLUDE` for `COUNT(col)`, `INCLUDE` for `COUNT(*)` | one of the two is always wrong: `COUNT(*)` counts rows, `COUNT(col)` counts non-nulls |
| decimal scale | [`window.cpp`](../cpp/src/operators/window.cpp) | `data_type{id, -out_decimal_scale}` from the flat buffers | cuDF would re-derive a scale per operation and drift from DataFusion's |
| binary-op output type | [`expr.cpp`](../cpp/src/expr.cpp) | boolean for predicates; a decimal operand gives `DECIMAL128` at the scale cuDF computes (min for add and subtract, the sum for multiply, the difference for divide); otherwise the left operand's type; division pre-scales the numerator to hit the flat buffers's `out_decimal_precision/scale` | cuDF promotes by its own rule, which is not SQL's decimal arithmetic |
| hash seed / algorithm | [`spark_hash_partition.cu`](../cpp/src/spark_hash_partition.cu) | our own Spark-murmur3, seed 42, cuDF only for the scatter | cuDF ships standard murmur3, whose partition numbers differ from comet's — see [Rehash and the comet hash](#rehash-and-the-comet-hash) |
| IPC export | [`gpu_executor.cpp`](../cpp/src/gpu_executor.cpp) | column names as `column_metadata`; each declared decimal precision set on the imported Arrow schema; a fixed_point that is not DECIMAL128 refused | unnamed columns, and every decimal labelled `decimal128(38, s)`, which the sink refuses against the narrower declaration (#187) |
| stream + memory resource | everywhere in the single-GPU path | `cudf::get_default_stream()`, current device resource | fine on device 0 and wrong anywhere else — the multi-GPU rules are in [Multi-GPU notes](#multi-gpu-notes-cudf-2602) |

### What the Rust side puts in the flat buffers

Several rows of the table above are not a choice the C++ side makes — it reads a value the planner
already computed and the recipe writer wrote down. That is deliberate: an option carried in
the flat buffers cannot be re-derived differently by the two engines, so anything where
cuDF's own inference could drift from DataFusion's is serialized rather than inferred. The
writers are all under [`wire/`](../peacockdb-core/src/wire/), so the paths below are relative
to it.

| Flat-buffer field | Written by | Taken from | Becomes |
|---|---|---|---|
| `CudfJoin.null_equals_null` | `join.rs` | the node's own flag: `HashJoinExec::null_equals_null()`, or `true` for keys the planner made of `IS NOT DISTINCT FROM` | `cudf::null_equality`, for every type |
| `JoinFilterColumn{side, index}` | `join.rs` | the join filter's `ColumnIndex` list | `cudf::ast::`<br>`table_reference::LEFT` / `RIGHT`,<br>plus an ordinal |
| `SortExpr.asc`, `.nulls_first` | `node_writer.rs` | the node's sort keys, from `PhysicalSortExpr::options` | `cudf::order`,<br>`cudf::null_order` |
| `CudfSort.fetch`,<br>`CudfSortPreservingMerge.fetch` | `node_writer.rs` | the node's `fetch`, `-1` where there is none | a post-sort / post-merge slice; the sort skips it at 0 ([#217](archive/archived-tickets.md#t217)) |
| `BinaryExpr`<br>`.out_decimal_precision/scale` | `expr_writer.rs` | the expression's declared output type | the binop output type, and division pre-scales to hit it |
| `ScalarValue.interval_months`,<br>`.interval_days`, `.interval_nanos` | `serialize.rs` | any of DataFusion's three interval literals, as one `IntervalMonthDayNano`; `expr_writer.rs` refuses it anywhere but a date or naive timestamp ± it (#249) | arrow's `add_month_day_nano` in [`interval.cpp`](../cpp/src/interval.cpp): months by `add_calendrical_months`, clamped to the month's end, then days, then nanoseconds — floored to a timestamp's unit, whole days toward zero on a date |
| `CudfAggregate.mode` | `aggregate_writer.rs` | the phase: `Partial` builds state from the columns it reads, `Merge` merges state into state. A `Partial` over state columns is how the DISTINCT lowering's outer init merges a companion — the merge rule rides in the aggregator, not in the mode. Never `Final`, which would also finalize, and a finalize here is a project both engines evaluate | which requests the builder makes: state from values at Partial, merged state at Merge; any other mode is refused by name |
| `AggregateFuncNode.state_names` | `aggregate_writer.rs` | `state_funcs`: each function's calls' outputs, three for a Welford | the name of every column the device emits |
| `AggregateFuncNode.ddof` | `aggregate_writer.rs` | `AggStateColumns.ddof` | carried for the plan; no device code reads it, since the finalize is a project |
| `CudfRepartition.hash_exprs`,<br>`num_partitions` | `node_writer.rs` | the emit node's keys and lane count | key ordinals and N for<br>`spark_hash_partition` |
| `CudfJoin.chunk_bytes` | `join.rs` | the planner's scratch budget for one call | how many pairs the session materializes at once |
| `AggregateFuncNode`<br>`.out_decimal_precision/scale` | `aggregate_writer.rs`, at zero | nothing: decomposition means no `avg` reaches a device, so the scale rides the finalize divide's own pair | **nothing** here, deliberately, and the writer says why |
| `CudfScan.batch_size`,<br>`CudfCoalesceBatches`<br>`.target_batch_size` | nobody | — | **nothing** — no C++ code reads either (#132) |
| `CudfScan.row_groups`,<br>`.batches` | nobody | — | `set_row_groups`, but no plan reaches it: every load names its own groups per call |
| `CudfScan.projection` | nobody | — | every column of `file_schema`, which is the node's projected schema; a scan of no column sets `rows_only` and never reads it |
| `AggregateFuncNode.alias`,<br>`CudfAggregate.mergeable_agg_state` | nobody: deprecated | — | **nothing** |

Three shapes are worth separating here. Most rows carry a value the GPU must not recompute —
decimal scales above all, since cuDF derives its own per operation and DataFusion's is what
the result is compared against. The last five rows are different: a field left at its
default on purpose; a pair no writer sets and no reader reads, which is the wire-format
surface #132 is about; two rows the C++ still reads that no plan fills — the row groups a batch
loads are a per-call value and ride the call instead, and an empty `projection` means the whole
declared schema; and a deprecated pair, kept only so no slot moves.

## Node display

**There are three node lines, and the difference is which file it is in.** A plan line is
`<Name>: <node fields>, lanes=N, batches=single|multiple[, hashed_on=…][, sorted_on=…],
schema=[name:type, …]`. An execution line drops the schema, adds `output_rows` and
`output_bytes`, and carries a second line beneath it — `in_rows` nested by child then by that
child's lane, `batch_rows` and `batch_bytes` by this node's lane then by batch, plus
`abandoned` where a run left something behind. A benchmark line is the plan line without its
schema, with `time_us=[[…]] total_us=N batch_rows=[[…]] batch_bytes=[[…]]` beneath it. `time_us`
is device microseconds by lane and by call. The last two are by lane and by batch, as in the
execution line and written by the same renderer, from the run the times come from. Its file is
not a golden: nothing asserts against it. Indentation draws the tree in all
three. The files themselves are in [build-test.md](build-test.md).

**Every column reference renders `name@ordinal`.** The ordinal is authoritative and the name
comes from the declared schema at that position, so a reader can follow a reference without
holding the child's column order in their head, and a name that disagrees with its ordinal is a
visible defect rather than an invisible one.

**Layout replaces the lane count.** `lanes=N, batches=…` on every node, plus `hashed_on=[…]` and
`sorted_on=[…]` where the layout carries them — those two print only when specified, so their
absence reads as the fact it is. What a parent may assume is exactly this, so the line says it.

**Every node carrying a `fetch` prints it.** A merge that turns 80 rows into 10 says so on its
own line rather than leaving the number to be inferred from the sort beneath it. Same for the
aggregate's `aggs` and `final` lists, the loader's `partition_groups`, and a limit's interval
wherever it lives. A source renders its whole mapping as one nested structure —
`partition_groups=[[[0,1],[2,3]],[[4],[5,6,7]]]`, lanes outermost, batches within them, row
groups innermost — verbatim what the loader stored, because which batch sits in which
lane is the property worth reading and a lane count beside a batch count does not carry it.
Run and benchmark text add `executed_groups=[…]`, in the same shape, to a load's figure line
where a prune made the executed mapping differ from the plan. The node line keeps
`partition_groups`, so it still matches the plan golden.

**Types are a plan fact.** The declared schema per node is what makes the explicit casts
legible: a `Decimal128(38, 6)` in a finalize means nothing without the state column's declared
scale beside it. It checks nothing — a golden records what the planner declared, and the
declaration is exactly what a wrong type would move. An aggregate's state is the one declared
type derived from its producer (`PlanAgg::state_type`); a project's expression is compared
against nothing at plan time — what the device produces for it is held to the declaration per
batch by the test harness and the corpus's validator — and the C++ reader checks each reference's
name (`column_at`).

**Several roots print as one text, and a shared node prints once.** With several roots each
tree is preceded by `root <i>:`, counted from 0, and indented one level; one root prints no
header, so a single query prints as a plain tree. A node two or more parents read prints its line
prefixed `@<k> ` where the walk first reaches it, `k` counting such nodes from 1 in walk order.
Every later visit prints `@<k>` alone and does not descend. The walk is `PlanDag`'s,
`plan_text/dag_walk.rs`, and all four renderers draw through it: the plan, the memory section,
the execution text and the benchmark tree. A `GpuHoldBuffer` prints its own line in each, so a
buffered reader of a shared source reads as the buffer with `@<k>` beneath it.

**Estimates go in a `--- memory ---` section per query, not on the node line.** They churn where
plan shapes do not — an estimator change, then #19's statistics, then #147's refinement — so on
the node line every such change would rewrite every line and a reader could not tell a shape
change from a number. In their own section the tree stays byte-identical and the diff says which
it was.

## Multi-GPU notes (cuDF ≥26.02)

Hard-won constraints for the multi-GPU C++ path, which lives entirely in
`cpp/tests/gpu/test_multi_gpu_*` — no engine path reaches a second device today.

- Every cudf op on a worker pinned to GPU≠0 needs a **device-local stream**;
  `cudf::get_default_stream()` is device-0-bound ("invalid device ordinal" otherwise).
- A cudf/cuVS device object must be **destroyed on its owning device's worker thread** — hence
  the worker-per-GPU pool; release partitions and results on-worker before teardown.
- Per-device **RMM pools** with persistent per-worker streams are what make cheap queries
  scale. Pool dealloc is stream-ordered, so an object outliving a transient stream frees on a
  dead stream and crashes; and `set_per_device_resource(g, nullptr)` resets the pointer map but
  not the ref map, so teardown must also call `reset_per_device_resource_ref(g)`.
- Benchmarking several queries in one process is flaky at G≥2 (process-global cudf stream state
  across WorkerPool teardowns) — one query per process (see build-test.md).

## Cost model and DuckDB's cost oracle

Both numbers the widget compares are bytes, and the point of the pairing is that they are the
same bytes: how much data the query had to move. build-test.md has how each file is produced.

**Peacock cost** is a re-reading of the execution golden rather than a second measurement: each
node's `output_bytes` is binned into a category and multiplied by that category's weight from
`testdata/cost_model.conf`. So **a cost total is lane-split dependent**: `output_bytes` carries each
batch's validity and offset padding, and any change to the lane rule moves it even where no row,
node or lane count changes. Any growth shows as a regression, and the gate fails past 10 %
(`REGRESSION_FAIL_PCT`); changing how a key hashes is expected to show some. The gate reads the
written plan's costs alone: a variant's `.cost.txt`, which a task enabling a rule moves whole, is
held instead to at most 1.10 of the written section beside it, with no exception list. Every real category is
1.0 but one. The forwarders (`GpuMergePartitions`, `GpuUnion`, `GpuInterleave`) relabel lanes and
hand batches on without a copy, so they sit at 0.0, as does `GpuHoldBuffer`, which only keeps them. The scatter (`GpuEmitPartitions`) is charged its
bytes. The weights exist so a phase can be priced without moving the goldens that record it. Three
placeholder phases sit at 0.0 and one category names no node at all — kept because dropping a
category rewrites the line list of every committed cost golden.

**DuckDB's cost oracle** runs each tpch and tpcds query twice — pbench has none — a deterministic
profile with join-filter pushdown off, then a pass reading only the dynamic-filter bounds — and
combines them with parquet row-group statistics. `storage_read_total` is deliberately in the same
units as a source node's `output_bytes`, decoded Arrow bytes of the surviving row groups' referenced
columns, which is what makes the ratio apples-to-apples rather than a scan count against a byte
count.

**The widget** takes the query's section at the last mode its cpu run is enabled at, and
renders green at a ratio ≤ 1.4. Directional signal, not a benchmark: nothing here is timed.
