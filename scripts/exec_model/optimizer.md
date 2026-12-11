# exec_model — the optimizer's rules

Every rule the join-order optimizer applies, when it applies, and the function that applies it.
Why each rule has its shape is [`design.md`](design.md); how to run it is [`README.md`](README.md).
Paths are under `scripts/exec_model/`; a constant's value is in [Constants](#constants).

## The pipeline

`optimizer/pipeline.py`: `filtered` is everything before the run, `run_optimized` adds the run.

1. **Plan text.** `plans/engine_plan` reads the engine's `<mode>.plans.txt` into `EngineNode`s.
2. **Names.** `names.aliased` numbers a table the plan reads twice (`date_dim#2`); `multijoin.named`
   gives each cluster its id, `MJ<n>`. Both feed the report alone: no rule reads them.
3. **Dynamic filters, first pass** on the written plan (`dynamic_filters.apply`, `Builds.FILTERED`).
4. **Join order.** `join_order.ordered`, with the first pass's builds measured
   (`replan.kept_estimates`): DPhyp on C_out per cluster, `orient`, `disassembly.reassembled`.
5. **Dynamic filters, second pass**, on the ordered plan (`Builds.FILTERED_OR_JOINED`). Nothing is
   ordered again before the run; only a replan orders again (step 6).
6. **The adaptive run.** `replan.run_adaptive`; the plan reads both passes' builds from memory.
   Where a build misses its estimate, the run replans: step 4 again, never steps 3 or 5.

## When a dynamic filter fires

`optimizer/dynamic_filters.py`. A dynamic filter runs a join's build side first, as a plan of its
own, and drops the probe-side scan's row groups whose footer range can hold none of its keys.

`candidates` takes a `(join, key pair, scan)`, each key pair and each scan the key reaches on its
own, when all of these hold (`_join_candidates`):

- **The join.** A `GpuHashJoin` whose type emits no unmatched probe row (`PRUNES_PROBE`). A
  `Left…` type keeps the build side, so `Left`, `LeftSemi`, `LeftAnti` and `LeftMark` qualify, as
  do `Inner` and `RightSemi`. `Right`, `Full` and `RightAnti` never do, nor nested-loop or cross.
- **The build side** (`_admitted`). First pass: it holds a `GpuFilter` and no join (hash,
  nested-loop or cross). Second pass: it holds a `GpuFilter`, a join, or both. A bare scan never
  qualifies, and the planner's null-key filter below the build's shuffle is not a filter here, as
  the cluster reads it (`multijoin.null_key_filter`). That is a choice, not a correctness fact: on a
  join of several keys a filter on one key can still narrow another's range. A union's branches are
  not read through, as the cluster does not; no corpus case meets either. No estimate gates a build.
  A build probed once is a memory source, neither filter nor join, so it is not probed again.
- **The scan.** The probe key lifts ([below](#where-a-key-lifts)) to a `GpuLoadParquet` column,
  the scan reads at least 2 row groups, and it is ordered on the column: `Σ(max_g − min_g) / (MAX −
  MIN)` over its groups' footer ranges is below `ORDERED_BELOW` (`_clustering`). The score is 1 on
  an ordered column and about the group count on an unordered one; a group without statistics is
  left out. No score, so no candidate, where no group has statistics, `MAX = MIN`, or a range is
  not on a number line (`as_number`: integers, floats, decimals, dates; strings have none).

### Values or a range

`summarize` reduces the probe plan's build keys to their min, their max, whether one is NULL, and
the distinct values where they are at most `IN_LIMIT`. `row_group_survives` keeps a group whose
footer range meets [min, max] and, where the values are known, holds one of them. A group without
statistics, or with non-numeric ones, stays. A build with no non-NULL key drops every group, save
under the NULL rule below. Several candidates on one scan keep the intersection of their survivors.

### NULL keys

A join matches a NULL key to a NULL key where the plan says `null_equals_null`, whatever its
type. A join that equates NULLs stays a candidate; where its build holds a NULL key, that candidate
keeps every row group (`_round`), since the NULL matches the NULL probe keys any group may hold.

## Where a key lifts

`lift` follows the probe key's output ordinal down to a scan column:

| node | the key passes |
|---|---|
| `GpuEmitPartitions`, `GpuMergePartitions`, `GpuCoalesceAllBatches` (`_PASS`) | unchanged |
| `GpuFilter` | through its `projection`, where it has one |
| `GpuProject` | where its output at that position is a plain column reference; a computed one stops it |
| `GpuHashJoin`, any type | through its `projection`, then `joins.own_output`, into the side the column comes from; a mark column stops it |
| `GpuUnion`, `GpuInterleave` (`_BRANCHES`) | into every branch at the same ordinal |
| `GpuLoadParquet` | the end: this scan, this column |
| anything else | stops: aggregates, sorts, limits, nested-loop and cross joins, memory sources |

A semi or anti join outputs one side, so the key lifts only into that side. A branch that cannot
lift stays whole and the others are pruned; the branches share one probe, each scan pruned on its
own footers. Why this keeps every answer: `design.md`, "Why a non-inner join passes the key".

## What a probe does and costs

- **The probe plan** is the candidate join's whole build side (`probe_plan`). `filtered` runs it
  through `replan.run_adaptive`, as the main plan: a build inside it that misses its estimate
  replans there ([When a run replans](#when-a-run-replans)), and its memory sources take names no
  other run of the query has given (`taken`). Candidates that share a build share one probe.
- **Its output** replaces the build side as a `GpuMemorySource` named `p<n>` (`names.sourced`,
  `engine_plan.memory_source`): the side's lanes, hash and schema, one batch per lane. The main
  plan reads it and does not run the side again.
- **Its size is measured** (`cardinality.measured`): true rows and NULL shares, each NDV clamped
  into the bounds its per-lane counts give. DPhyp and the replan trigger read that.
- **Its cost.** `run.py` prices the optimized run as the final run, plus each probe plan's last
  run, plus every run a replan stopped, in a probe or in the main run (`OptimizedRun`). Reading a
  memory source costs nothing (`plans/cost_model.FREE`).
- **Its limit.** A probe that prunes nothing still materialises its build, which the main run then
  reads exactly and never misses: the cluster around it is ordered again only where another build
  misses. tpcds q84 is the corpus case (`design.md`, "Probe plans run adaptively").
- **Pruned scans are re-mapped** onto their own lanes (`remap`, after the engine's
  `scan_mapping/partition.rs`): survivors in contiguous chunks balanced by rows, then one batch per
  lane or per row group; the sized mode keeps its batches less the pruned groups (`Batching`).

### Rounds

`apply` runs in rounds until no candidate is left. `_ready` takes the candidates whose build holds
neither another candidate's join nor a scan another ready candidate prunes. The rest wait, so
their probe reads the inner build from memory and the scan already pruned. The topmost ready join
waits for nothing, so a round is never empty; each round turns builds into sources, which no
longer qualify, so a pass ends. Names `p<n>` continue across rounds and passes.

## Clusters

`optimizer/multijoin.py`. A cluster is a maximal tree of joins inside which the order may change.
It holds one hash join at least: one-row cross joins alone form none (tpcds q28, q61, q88, q90).

- **Joins that enter** (`is_reorderable`): a `GpuHashJoin` of any type but mark, residual or not, as
  the engine runs every one, and a `GpuCrossJoin` with a one-row side. The cluster grows through
  `_WIRING`, through projects that compute nothing (`_picks_columns`), and through the planner's
  null-key filter (`_is_null_key_shuffle`): `IS NOT NULL` alone on columns a `GpuEmitPartitions`
  hashes and the join keys on, on a side `NULL_KEY_DROPPABLE` names, of a join not holding NULL
  equal. So tp1 and tp4 hold the same clusters; a query's own `IS NOT NULL` is a filter.
- **One row** (`at_most_one_row`), by shape, never by estimate: on `lanes=1`, `batches=single`, a
  final aggregate with no group-by (a partial one emits a row per input batch) or a `fetch` of 0 or
  1 (a sort keeps it per lane and batch); `GpuEmpty`; a filter, project or `_WIRING` node over one;
  a cross join of two. Never a memory source: a replan keeping a one-row side walls its cross join.
  One-row sides are relations (`MultiJoin.one_row_relations`); `_crossed` reads the other side.
- **Walls.** Anything else roots a relation, a leaf of DPhyp's hypergraph: a mark join (its mark
  column is no relation's); any other `GpuFilter`, even between joins (an `IS NULL` there makes a
  left join an anti join); a computing project, nested-loop and other cross joins, scans,
  aggregates, unions, sorts, limits and memory sources; a one-row cross join in a cluster with a
  non-inner join (its row would fill a kept side's unmatched NULLs) or whose one-row relation a key
  or a residual reads (`assemble`). `clusters` finds clusters inside relations too, outermost first.
- **Columns** are `(relation, ordinal)` identities (`RelColumn`), never positions.
- **Edges, inner joins only** (`_Assembly._edges`): one per relation pair a join's keys connect,
  one hyperedge per residual, over the relations it reads on each side, and a one-row edge (no
  keys, no residual: `Edge.one_row`) per one-row relation and every other one (`_one_row_edges`).
- **Edges with a non-inner join** (`_Assembly.multijoin`): one per join, its whole predicate, keys
  and residual together. Its sides are the join's TES (`conflicts.eligibility`), the kept side on
  the left; `conflicts.logical` reads a `Right…` join as its `Left…` mirror. The TES is CD-A
  (Moerkotte, Fender, Eich, SIGMOD 2013, §5): the relations the predicate reads, plus, for each
  join below that may not swap past this one by `_assoc`, `_l_asscom` or `_r_asscom`, that join's
  side which would be left behind. A predicate is strong when it has no residual and no
  `null_equals_null`: a residual's rejection of NULLs is not read.
- **Ids** (`named`): `MJ<n>` per query in `clusters`' order, on every join of the cluster
  (`EngineNode.mj`); disassembly gives it to the joins it makes, and a replan's plan keeps its ids.

## The cost DPhyp is given

`join_order.ordered` calls `dphyp.solve`, the `peacockdb-dphyp` crate over its C ABI, once per
cluster. DPhyp gets the relations `0..n−1`, the edges that carry keys and the one-row edges: a set
joined only by a residual would need a nested loop. Its callback is `cost(mask)` in `ordered`,
which returns `SetEstimates.cost(mask)` and records the set for the report. DPhyp asks it once per
connected set, never for one relation (which costs 0), and a tree costs the sum over its joins:

    cost(S)  = rows(S) × width(needed(S))        bytes
    C_out(T) = Σ cost(S) over the joins S of tree T

- **`rows(S)`** is a cardinality estimate, below, and the cost's only estimate: the width comes
  from the types, the sidecar's string lengths and the NULL shares.
- **`needed(S)`** (`SetEstimates.needed`): the cluster's output columns from S's relations, plus
  each key or residual column of S read by an edge reaching both into and out of S.
- **`width`** (`cost.row_width`): per column, 1/8 byte of validity plus the Arrow type's size
  (`_FIXED`; a string counts its offset), plus, for a string, its sidecar mean length × (1 − NULL
  share). A string the plan computed has no known length and counts its offset alone.
- **Units** are bytes, with no calibration: every term is a join's output, so per-kind weights
  would cancel between two orders.
- **No cross product of larger relations**: `cost(S)` is infinite where S's key edges do not connect
  its relations but the one-row ones (`_connected(…, keyed=True)`). No key reads a one-row relation
  (`assemble`), so the plan's own order is finite: DPhyp picks no infinite one.

**Behind `Fidelity.ENGINE`** (`ordered(…, fidelity=)`) two things are the engine's. The default
pipeline passes no fidelity, and the reference's written stage orders nothing; a stage that
reorders reaches them:

- **Rounding.** `cost(S)` is whole bytes of whole rows, `whole(whole(rows) × width)`, a half away
  from zero as Rust's `f64::round` (`cost.whole`), and orientation compares whole bytes. An
  infinite cost passes unrounded. So a libm's last bit cannot pick a different order.
- **Numbering.** DPhyp numbers a cluster's relations by their loaders' ordinals
  (`join_order.numbering`): a loader's ordinal is its place among the seed tree's loaders as its
  plan text prints them (`multijoin.numbered`, kept on `EngineNode.ordinal` through every rebuild),
  a relation takes its loaders' lowest, and one reading no loader goes last. Each edge goes to DPhyp
  lower relation first, the edges in their relations' order, and DPhyp's tree is read back into the
  cluster's numbering. DPhyp's tie rule reads the numbering, so a tree flipped by a replan is
  ordered as its seed would be.

### Where rows come from

- **A relation** takes the plan's own estimate of its root (`cardinality.estimator`), made in two
  passes so two keys of one equivalence class count once. Rows, min/max and NULLs are the footers'
  over the row groups a scan reads, so a pruned scan counts only its survivors; NDV is the
  sidecar's (`stats.py`). A filter multiplies rows by its selectivity, pins the NDV of each column
  it restricts and thins the rest by Cardenas (`Estimator._filter`). An aggregate's rows are the
  product of its key NDVs, capped at its input. A memory source is its measured estimate.
- **A set** is estimated over one canonical split, so it has one estimate however DPhyp reached it.
  Inner joins only: the highest relation that leaves the rest connected, a one-row one first
  (`_join`). With a non-inner join: the highest relation an edge joins to a set the edges make, else
  the first two such sets (`_split`), joined as the edge's type has it (`_applied`).
- **Two parts are joined** by `Estimator.equi_join`; `cardinality.typed` applies the join type.

## Which selectivities enter it

The cost is cardinality × width, and the cardinality reads these selectivities. A filter below a
relation enters by its predicate; a join's own residual inside the cluster enters only as a flat
`DEFAULT` (0.2), its predicate not read. The plan's estimate prices a residual by its predicate
(`Estimator._joined_selectivity`): that is what a wall join inside a relation gets, and what the
replan trigger compares a build against.

L is the side estimated first, R the other: the build in the plan's estimate, a non-inner edge's
kept side in a set's. `spread = max(NDV_L, NDV_R, domain, 1)`.

| factor | rule | where |
|---|---|---|
| filter below a relation | DuckDB's model: an equality is 1/NDV of the non-NULL rows, 0 outside [min, max]; an OR of equalities on one column its literals over NDV; a range its share of NDV evenly spaced values; AND multiplies, OR is a + b − ab, NOT 1 − s; `IS NULL` the NULL share; `DEFAULT` where statistics are silent (LIKE, column against column, a computed operand, a string range) | `estimator.marked` |
| join containment | `inner = rows_L × rows_R / spread × residual` | `Estimator.equi_join` |
| key NDV | keys of one class count once; several classes, the sidecar's composite NDV where all are one table's, else the product; capped at the side's rows | `Estimator._key_ndv` |
| domain | per class, each base NDV thinned to the share of its own range the other's covers, the larger of the two; several classes, the larger whole-table key NDV where the keys are a table key, else the product; 0 where a key has no base column | `Estimator._domain` |
| matched shares | over the key domain: `m_L = NDV_R / spread × residual`, `m_R = NDV_L / spread × residual` | `Estimator.equi_join` |
| non-inner types | semi keeps `rows × m` of its side, anti `rows × (1 − m)`; `Left` adds `rows_L × (1 − m_L)`, `Right` `rows_R × (1 − m_R)`, `Full` both; mark keeps every row | `cardinality.typed` |
| residual of a join in the cluster | `DEFAULT` per residual edge the join applies, its predicate not read | `SetEstimates._join`, `_applied` |
| one-row edge | 1: `rows(S ∪ {r}) = rows(S) × rows(r)` | `SetEstimates._join` |

### The budget

DPhyp may enumerate `MAX_PAIRS` connected pairs, DuckDB's budget. Past it `dphyp.Unsolved` is
raised with reason `budget`, and the cluster keeps the plan's order (`disassembly.baseline`),
oriented again. There is no greedy fallback. Any other refusal raises.

## Orientation

`join_order.orient`, bottom up over DPhyp's tree after it returns.

- **An inner join** builds the side with the lower `bytes(build) × (1 + copies × batches(probe))`,
  `copies` = 1 (why: `design.md`, "Orientation after DPhyp"; #294). `bytes` is a relation's rows ×
  its whole row width, or a joined subtree's `cost(S)`. `batches(probe)` (`_fed`) is what the probe
  emits (`batches`, off its layout) where the join runs on one lane or the probe is a relation
  already on the join's lanes hashed exactly on its keys (`_hashed_on_keys`); otherwise it is
  shuffled first, `min(batches × lanes, max(rows, 1))`. A join's output always counts as shuffled,
  and a join emits one batch per probe batch. A join runs on the lanes the plan's hash join over its
  relations but the one-row ones had (`disassembly.planned_lanes`), else on the mode's
  (`pipeline.MODES`). On a tie DPhyp's left side builds.
- **A cross join**, a join only one-row edges cross (`_one_row_builder`), builds its one-row side,
  DPhyp's left where both are, and is priced on one lane, its probe merged.
- **A non-inner join** builds the TES side the plan built, so its type stays (`_plan_builder`).

## Disassembly

`optimizer/disassembly.py`: `disassemble` turns an oriented tree back into hash and cross joins.

- **Type** (`join_type_of`): inner, or the edge's non-inner type, mirrored (`conflicts.MIRRORED`)
  where the kept side probes; orientation keeps the plan's build side, so its type comes back.
- **Keys** from every edge between the two sides (`_predicates`), one-row edges ignored; they must
  agree on `null_equals_null`. A join with no key is refused unless only one-row edges cross it. A
  residual goes on the first join whose sides hold all it reads.
- **Cross join** (`_cross`), wired as the translator wires one: the build merged onto one lane and
  made one batch, the probe merged, the output on one lane, `batches=multiple`, hashed on nothing.
  Both sides holding a relation of more than one row raises.
- **Projection**: what the joins above and the cluster's output need (`_joined`), either kind.
- **Wiring** as the translator derives it (`_wired`): each side onto the join's lanes (a hash
  join's from `planned_lanes`, by mask less the one-row relations) and, past one lane, shuffled
  onto its keys (`GpuMergePartitions`, then `GpuEmitPartitions`) unless hashed on them already; the
  build one batch per lane (`GpuCoalesceAllBatches`). A shuffle on keys the plan's null-key filters
  tested (`MultiJoin.nullable_keys`) goes through that filter again, on the sides
  `NULL_KEY_DROPPABLE` names for the join type. Past one lane the output is hashed per
  `_HASHED_BY`, each only where those keys are output: `Inner` on its build keys, else its probe
  keys; `Left…` on the build keys, `Right…` on the probe keys; `Full` on neither.
- **The root** keeps the plan root's schema, names included, and one lane where the plan root had
  one (a `GpuMergePartitions`; tpcds q23 at tp4). Else, where a node above reads its hash before the
  next exchange (`_EXCHANGES`) — a hash join, a final aggregate, an enclosing cluster's join whose
  keys cover the hash the relation declares, or what consumes a probe plan (`multijoin.clusters`,
  `_reads_hash`, `_hash_joined_on`, `MultiJoin.hash_read_above`) — a new root on another hash or
  lane count is shuffled back onto the plan root's. Limit, in no corpus plan: a cross join ending at
  the top, no hash read above, leaves the root on fewer lanes than a multi-lane plan root.

## When a run replans

`optimizer/replan.py` over `engine/adaptive.py`, in the main run and in every probe plan.

- **The event.** `AdaptiveDriver._new_events` raises `BuildDone` once a join's build side has
  emitted on every lane, before the join sets its build: true rows, bytes, key NDV. Under
  `Fidelity.ENGINE` it is the build gate opening (`PartitionedDriver.build_gate_open`): every
  build lane has its batch or is done, so a lane that got nothing does not hold it back. Every join with
  a build raises it: hash, nested-loop, cross. `run_adaptive` sets no byte cap, so `BuildExceeds`
  never fires.
- **The trigger** (`run_adaptive`'s `stops`, `BuildMiss.q_error`): `q = max(t / e, e / t)`, `t` the
  build's true rows and `e` the estimate of the join's build child under the current plan, every
  memory source so far known, both floored at 1. The run stops where `q > DEFAULT_THRESHOLD`.
- **Refusal** (`AdaptiveDriver.extraction`). The run stops only where every node that has made a
  call (prefetches aside) lies in a build being taken or is its join. Taken are the builds done
  whose join has made no call, and those set whose join has probed nothing. Otherwise the miss is
  recorded in `refused` and the run goes on: a replan would run started work again.
- **What is re-optimized** (`run_adaptive`, `_with_memory_sources`). Each build taken becomes a
  measured `GpuMemorySource` named `m<n>`; FULL's `Planner` runs `join_order.ordered` again over
  the whole plan — every cluster, every source known, DPhyp, orientation, disassembly — and a new
  driver runs it. Dynamic filters do not run again; cluster ids are kept. Stage stop orders again
  through its own planner (`stages.StagePlanner`, "The stop").
- **It ends.** A run replans at most once per scan or join no memory source covers when it starts
  (`design.md`, "The adaptive run and replan").

## The reference's stages

Behind `Fidelity.ENGINE` the reference's stages F, O, OF, OPF and stop (`optimizer/stages.py`)
compose the rules as the engine's port has them, in place of the pipeline above: no probe plan
picked by its share (OPF's pre-runs, paid on `probes`, are its own), no second pass, and but for
stop no replan (`run_adaptive` at `threshold=math.inf`).

- **Filters in flight** (F, OF): `in_flight.InFlight` at each `BuildDone`, builds admitted as
  `Builds.FILTERED_OR_JOINED`, one pass (`design.md`, "Filters in flight").
- **The order** (O, OF): `rule_r.ordering`. Per cluster, outermost first, DPhyp and `orient` as
  `join_order.solved` gives them in the engine's numbering and rounding; then rule R:

| rule | what the order needs | lacking it |
|---|---|---|
| 1 | a base key column's NDV in the sidecar | walled, `table.column` |
| 2 | nothing, for a key of no base column | — |
| 3 | a set of one table's keys: counted; else a key of the rows less the most NULLs, where a column's NDV is at least `SLACK` of its rows less NULLs or a counted subset's is; else the product of the single NDVs, where it is at most those rows | walled, `table(c, …)` |
| 4 | nothing, for keys of several tables: the product, capped by the side's rows | — |
| 5 | nothing for a width: a string without a mean length counts its offset | — |
| 6 | a filter column's NDV; a predicate no statistic speaks to is `DEFAULT` and no lack | walled, `table.column` |
| 7 | the guard: `cost.plan_cost(…, rounded=True)`, each join's whole rows times its width, both plans; the written one stays where the ordered one is dearer | — |
| 8 | every set asked and not counted (a key, bounded or unknown) is recorded | — |

  A walled cluster keeps its plan subtree, order and orientation, as does one whose oriented tree
  is the plan's: only a cluster whose order moved is disassembled.
- **The default mark.** `Estimate.defaults` holds the predicates at and below a node held at
  `DEFAULT` (`estimator.marked`), carried up by `Estimator.node`; a measured estimate holds none.
- **q20's condition** (`rule_r.Condition`, the stages' `CONDITION`). `SAMPLED`: a `LIKE` on a base
  column is its share of the column's sample (`optimizer/samples.py`, written by
  `peacockdb analyze`), at least `FLOOR`, times one less the NULL share; `NOT LIKE` one less
  the share; no default. `WALL`: a cluster keeps its plan's order where its oriented tree moves when
  the defaults of one marked relation, together, are scaled by each of `FACTORS`, capped at 1.
  The stages apply `SAMPLED`, in every stage's estimates: it brings tpch q20 to its written cost
  and gives up less of the other queries' saving than `WALL`
  (`llm-wiki/artifacts/prototype-stages/conditions.md`).

### Lost builds first (OPF)

Stage OPF (`optimizer/probe_first.py`) runs, between O and the run, the builds O's order lost.

- **Candidates** are the written plan's builds admitted as `Builds.FILTERED`, by their lowest loader
  ordinal. Each reaches (scan, key column) pairs on the written plan; on O's plan a pair is reached
  where a `Builds.FILTERED_OR_JOINED` build reaches it, the first in pre-order named. One candidate
  with a pair unreached is lost, and then every candidate runs first.
- **A pre-run** is the build side below its wiring, picks and null-key filter — the cluster's
  relation — projected to the columns the cluster reads of it (`SetEstimates.needed`), the join's
  keys and the columns a null-key filter above tests, merged to one lane and unloaded: its own
  plan, run once with no replan and priced into the query's cost on the `probes` line. The build
  runs again in the main plan.
- **The bound** (`BOUND`). `cost.estimated_cost` prices a plan at its estimates: per node, whole
  rows times its row's width, to whole bytes, weighted by its kind's `cost_model.conf` category.
  A pre-run whose estimated cost passes `BOUND` of the written plan's is not run, and then none
  is: the query keeps OF's run, reused from OF's sections. So does a query whose pre-runs leave
  O's plan, the order made again being O's, its pre-runs paid on the `probes` line. `BOUND` is
  tpcds q85's share at `tp1-single`, the corpus's share that makes OPF's summed cost least
  (`llm-wiki/artifacts/prototype-probe/bound.md`).
- **Its pruning** narrows, at plan time, each scan its candidate reaches on the written plan to
  the row groups its keys can meet (`dynamic_filters.surviving`, several candidates' intersected),
  laid out by the mode's batch rule (`remap`); filters in flight narrow them further.
- **Its figures** overlay the estimates (`estimator(…, overlay=)`, by `id` of the node) from the
  build side's top down to the relation: the rows less those a null-key filter above dropped, each
  projected column's NULL share and NDV, at most the rows, and each key set's NDV the cluster's
  edges read (`Estimate.key_sets`, which `_key_ndv` reads). A measured estimate carries no default.
  A deliberate departure from `optimizer-port-design.md`, section 4.2, item 5, which clamps the NDV
  per lane at tp4: the estimator holds one estimate per node and none per lane, so the NDV is
  capped by the node's rows.
  O is made again over the pruned plan with them: rule R, the guard and q20's condition.

### The stop

Stage stop is OPF run at `DEFAULT_THRESHOLD`: at a `BuildDone` the observer, then the stop test.
Where a build is more than twice off while only builds have started, the builds made become memory
sources and the plan is ordered again as O orders it (`StagePlanner.ordered`, the overlay and the
sources measured), the mappings filters in flight swapped carried over, and run with filters in
flight. Each run a stop cut short is priced on the `stopped` line. A query that ran nothing first
(OPF's `fired` line at `probes=0`) and none of whose OPF builds (`.survivors.txt`) would stop keeps
OPF's run. After pre-runs it runs again, for OPF's survivors may then be OF's, estimated without
the pre-runs' figures. A deliberate departure from resuming OPF's run at the first `BuildDone` that
stops: a query that stops runs again from its start, the run being the same up to that point, so
its priced bytes are what a resume would price; the prototype keeps no run mid-flight to resume.

## Constants

| name | value | file | read by |
|---|---|---|---|
| `PRUNES_PROBE` | Inner, Left, LeftSemi, LeftAnti, LeftMark, RightSemi | `optimizer/dynamic_filters.py` | `candidates` |
| `_PASS` | Emit, Merge, CoalesceAllBatches | `optimizer/dynamic_filters.py` | `lift` |
| `_BRANCHES` | `GpuUnion`, `GpuInterleave` | `optimizer/dynamic_filters.py` | `lift` |
| `ORDERED_BELOW` | 1.5 | `optimizer/dynamic_filters.py` | `_join_candidates` |
| fewest row groups | 2 | `optimizer/dynamic_filters.py` | `_join_candidates` |
| `IN_LIMIT` | 50, DuckDB's `dynamic_or_filter_threshold` | `optimizer/dynamic_filters.py` | `summarize` |
| `_WIRING` | Coalesce, Emit, Merge | `optimizer/multijoin.py` | `_Assembly._collect`, `at_most_one_row` |
| `_EXCHANGES` | Emit, Merge, MergeSortedPartitions, Unload | `optimizer/multijoin.py` | `_reads_hash` |
| `MIRRORED` | Inner, Full; Left↔Right, the semi and anti pairs | `optimizer/conflicts.py` | `logical`, `multijoin.is_reorderable`, `disassembly.join_type_of` |
| `DEFAULT` | 0.2 | `optimizer/estimator.py` | `_Estimate`, `join_order.SetEstimates` |
| `_FIXED`, validity | Arrow bytes per value; 1/8 byte | `optimizer/cost.py` | `row_width` |
| `MAX_PAIRS` | 10,000 | `optimizer/join_order.py` | `ordered` |
| `copies` | 1 | `optimizer/join_order.py` | `orient`, `ordered` |
| `MODES` | 1 lane at tp1-*, 4 at tp4-* | `optimizer/pipeline.py` | `mode_shape` |
| `_HASHED_BY` | per join type, above | `optimizer/disassembly.py` | `_Disassembly._join` |
| `NULL_KEY_DROPPABLE` | (build, probe) per join type, as `plan::null_key_droppable` | `operators/join_types.py` | `multijoin._Assembly._collect`, `disassembly._Disassembly.part` |
| `DEFAULT_THRESHOLD` | 2.0 | `optimizer/replan.py` | `run_adaptive` |
| `BOUND` | 1192944 / 175402194, 0.6801 % of the written plan's estimated cost | `optimizer/probe_first.py` | `probe_first` |
| q-error floor | 1 row | `optimizer/report.py` | `BuildMiss.q_error` |
| `FREE` | `GpuMemorySource` | `plans/cost_model.py` | `CostModel.price` |
| `SLACK` | 0.98 | `optimizer/rule_r.py` | `RuledStatistics.resolved` |
| `FACTORS` | 0.1, 10 | `optimizer/rule_r.py` | `_rests_on_default` |
| `SIZE`, `FLOOR` | 1,024 values; 1/2,048 | `optimizer/samples.py` | `stats::samples` (`peacockdb analyze`), `Samples.share` |
