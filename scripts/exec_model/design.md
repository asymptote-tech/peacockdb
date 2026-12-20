# exec_model — design

A Python model of the engine's execution model (`llm-wiki/architecture.md`) and, on top of it,
a join-order optimizer for the engine's own plans. The runtime settles scheduling and accounting
rules where they are cheapest to argue with; the optimizer reads the planner's plan goldens,
rewrites them and runs them on pandas over the sf1 tables. It is judged on CPU, by the costs of
its own runs. How to run it is [`README.md`](README.md); the DPhyp crate it calls is
[`peacockdb-dphyp/design.md`](../../peacockdb-dphyp/design.md).

Where the Rust engine and this model disagree and the model is the one that is wrong, the Rust
is right: the synthetic scan's chunking (`source.partition_row_groups`) overshoots a lane's
share by a whole group, where `plan/partition.rs::balanced_chunks` stops where stopping
is closer. That class is not a defect against the engine, and the engine is not changed to match
a model it has outgrown.

## Folders, and the imports that run against them

    optimizer/ ──► plans/ ──► operators/ ──► engine/     a folder imports those to its right

    against it:  engine/adaptive     ──► plans/, optimizer/observed
                 plans/engine_nodes  ──► optimizer/cardinality, optimizer/stats

`engine/` is the runtime: the plan structure, the traits, both drivers, the scheduler, the
accountant. `operators/` implements its traits over pandas. `plans/` turns an engine plan's text
into a prototype tree and runs it; it is neither runtime nor optimizer. `optimizer/` reads
statistics, estimates and rewrites plans. `errors.py` sits at the root, since every folder raises
from it.

Two modules import upward, and both stay:

- `engine/adaptive.py` imports `plans` (`engine_ir`, `engine_expr`, `engine_plan.EngineNode`)
  and `optimizer.observed`. Its events name the engine join they are about, because the replan
  rewrites the engine plan, and it reads a build's keys off that join's `on=`. The key NDV it
  reports is `observed_ndv`, the per-lane count the engine's executor would make at
  `build_done`. Moving the driver into `optimizer/` would put a driver outside the runtime;
  keeping the events in prototype terms would need a second key description on every join node.
  `observed.py` imports pandas only, so no cycle forms.
- `plans/engine_nodes.py` imports `optimizer.cardinality.estimate` and `optimizer.stats` for
  `estimated_fanouts`, a hash join's output rows per probe row, which sizes its scratch: an
  estimate attached at build time reaches the executor through its node, and the trait stays as
  it is. Its one caller today is `tests/optimizer/test_cost.py`; `run.py` builds every join at
  the constant fanout 1, as the engine's estimator has it. The helper could move into
  `optimizer/` with nothing else changing, which is the natural time to do it once a
  production caller appears.

Every other cross-folder import points the way the diagram does.

## From plan text to the optimized run

    <bench>.sf1/<mode>.plans.txt
      │ plans/engine_plan       the tree, field values verbatim
      ▼
    EngineNode tree ──► optimizer/cardinality   every node's estimate
      │ multijoin.named     each cluster's id, MJ<n>
      │
      │ optimizer/dynamic_filters, pass 1: builds with a filter and no join;
      │                             probe plans run first; scans re-mapped;
      │                             each probed build kept as a GpuMemorySource
      ▼
    multijoin.clusters ──► dphyp (C_out) ──► join_order.orient ──► disassembly
                                                                      │
      ┌───────────────────────────────────────────────────────────────┘
      │ optimizer/dynamic_filters, pass 2: builds with a filter or a join,
      ▼                             on the ordered tree
    replan.run_adaptive ◄── the rewritten tree, both passes' builds kept
      │ engine/adaptive: BuildDone per join, before its build is set
      ├── within the replan threshold ──► run on to the answer
      └── further off, nothing else started ──► stop; every build made so far
                                               becomes a GpuMemorySource; back to
                                               clusters with those sizes known

`optimizer/pipeline.run_optimized` composes the steps in that order — `pipeline.filtered` is
everything before the run, the order `run_adaptive`'s `kept` parameter is shaped for — and returns
what each did as an `OptimizerReport` (`optimizer/report.py`, rendered by `report_text.py` as the
log and by `report_md.py` as the page). Each step also has a corpus suite of its own. Every rule
and constant, with the function that applies it, is in [`optimizer.md`](optimizer.md); what follows
is why each step has its shape.

- **The planner's own plans** (`plans/`), not a lowering of the SQL written for the prototype: a
  second lowering is a second reading of the planner, and the optimizer would then be tuned to a
  plan the engine never makes. Reading the golden back and printing a rewritten tree in the same
  text (`engine_plan.plan_text`, `engine_expr`) also makes the plan diff in `.plandiff.txt` the
  engine's own format.
- **Estimates** (`cardinality.py`, `estimator.py`) follow DuckDB's model — uniform values over
  [min, max], independence, containment over the domain two keys share, 0.2 where statistics are
  silent — because DuckDB is the reference the costs are compared with, and because the
  statistics here (footers and the sidecar) hold nothing richer: no histograms, no samples. Two
  passes, so two keys of one equivalence class are counted once.
- **Dynamic filters** (`dynamic_filters.py`) run the build side first as a plan of its own and
  prune the fact scan's row groups by the keys it made. DuckDB pushes the keys into the probe scan
  at run time, and the engine prunes a load not yet started in the run
  ([#16](../../llm-wiki/archive/archived-tickets.md#t16)). "Filters in flight" below gives the
  prototype's form of that way. Here a scan's lanes and batches are fixed when the plan is made,
  from its row groups, so pruning means mapping the survivors again before the run, and every plan
  here is a tree, which a build feeding both its join and a scan's mapping is not. The
  join hold already finishes the build before any probe batch moves, so running it first costs
  nothing, and its output is kept as a `GpuMemorySource` the main plan reads, so
  the side is read once. Only a scan ordered on the key qualifies (its score: `optimizer.md`,
  "When a dynamic filter fires"): on an unordered column every row group's range spans the keys
  and nothing prunes.
  Survivors are re-mapped by the planner's own policy, so the pruned plan is one the planner
  would have made.
- **Two passes of dynamic filters.** The first runs on the engine's plan and takes a build that
  holds a filter and no join: a join there is a cluster DPhyp has not ordered yet. The second runs
  on the plan DPhyp ordered and takes a build that holds a filter, a join or both, so a restriction
  a reorder brought down reaches the fact scan: tpcds q58's week, a semi join over a date dimension,
  is the fact join's build only after the reorder. A bare scan never qualifies: its keys span the
  domain. Nor does a scan under the planner's null-key filter alone, which drops only NULLs the join
  matches to nothing (tpcds q25's and q29's store_returns at tp4 pruned nothing by it). No estimate
  gates a joined build: the keys it makes are what the estimator misses most. tpcds q6's month of
  dates is estimated at 916 keys and truly 31, which prune store_sales from 24 row groups to 2;
  q16's order numbers are estimated at 174 and truly 607, spread over both of catalog_returns' row
  groups. A source keeps its side's schema, lanes and hash, so the plan stays valid, and pruning
  keeps any correct order correct. Nothing is ordered again after the second pass; a build of the
  main run off its estimate still replans. A candidate whose build holds another candidate's join,
  or a scan another candidate prunes in the same round, waits a round, so its probe reads the inner
  build from memory and the scan pruned. Clusters are named before the first pass, so a cluster a
  second-pass build holds keeps its id, and `.optimizer.txt` names it on that build's line.
- **Probe plans run adaptively.** A probe plan is the build side, run first by
  `replan.run_adaptive` as the main plan is: where a build inside it misses its estimate past the
  replan threshold, the probe stops, keeps what it made, and orders the rest again. A second-pass
  build holds clusters DPhyp ordered on estimates, and run whole it would keep an order the main
  run would have replanned: tpcds q16's probe joined customer_address first, 70 thousand rows where
  dates first make 50 thousand, and cost 0.8 % more than the plan without it. Its last run is
  priced as a probe plan, each run it stopped as a stopped run, and the main plan reads its
  build from memory for nothing; what a probe cannot replan is the rest of the cluster outside
  its build. That is the limit: a probe that prunes nothing still materialises its build, and
  the main run reads it exactly, so the build gives the main run no miss of its own, and the
  cluster around it is reordered only where another build misses (q64's replans take its pass-2
  builds as relations); where the main run would have replanned at that build, the probe can
  cost more than not probing. tpcds q84 is the corpus case, +0.2–0.5 % at every mode: its
  candidate's build {customer_address, customer} is estimated at 139.5 rows and is 947, all of
  customer_demographics' row groups stay, and the plan without the probe replans at
  customer_address and joins income_band ⋈ household_demographics first, narrowing the customers
  before customer_demographics and store_returns; at tp1 the probed plan costs 136,584 bytes
  more. The probe's root keeps the hash it declares through a replan, since the join its build
  feeds reads it (`multijoin.clusters`), and the memory sources its replans make take names no
  other run of the query has given.
- **Where a key lifts.** From the join's probe key down to a scan column, through wiring, filters,
  a project's plain column, hash joins of any type into the side the column is from, and every
  branch of a union or interleave; `optimizer.md`, "Where a key lifts", has the table and what
  stops it. A union's or an interleave's output column k is each branch's column k, and each scan
  reached is a candidate of its own, pruned on its own footers, the branches sharing one probe. A
  branch where the column is computed — a cast the planner put on a union branch included — adds
  nothing, and the others still prune: a pruned row of one branch reaches the join and is dropped
  there, whatever the other branch does.
- **Why a non-inner join passes the key.** The candidate join C matches no probe row whose key
  is outside its build's keys, as every type in `PRUNES_PROBE` does, and no NULL probe key:
  either it does not equate NULLs, or its build holds no NULL key. A join equates NULLs where
  the plan marks it `null_equals_null`, whatever its type; where such a join's build holds a
  NULL, that key prunes nothing. Remove a scan row r whose key
  k is outside C's keys, under a join J the key lifts through. Every row J or a node above makes
  from r carries k, through filters, plain projects and joins, and C drops it. A row of J's
  other side that matched only r is now padded where J pads (`Left`, `Right`, `Full`), with k
  NULL since k is on r's side, and C drops it; no other type outputs that side's rows alone. A
  semi, anti or mark join outputs one side, and the key lifts only into that side, so the side
  that decides its matches is never pruned; a mark column stops the lift. A filter between, the
  anti join's `IS NULL` included, passes or drops a changed row but cannot give it a key C
  matches. J equating NULLs changes none of this: what it matches differently carries k NULL or
  outside C's keys. So C's output is unchanged. `test_dynamic_filters.py` holds it to the
  unpruned answer over every type, either side, NULL keys on both, J equating NULLs or not.
- **Clusters** (`multijoin.py`) are maximal trees of hash joins of every type but mark, a residual
  or not (read as rejecting no NULL), which conflict detection places (below), and of cross joins
  with a one-row side (next). Only hash joins carry the key edges DPhyp takes, and a cluster holds
  one at least. A mark join stays a wall, its mark column being no relation's. A filter roots a
  relation even between joins, because an `IS NULL` there is what turns a left join into an anti
  join — but not the planner's `<key> IS NOT NULL` below a shuffle, which drops a NULL that can
  match nothing: a filter on columns alone that the shuffle hashes and the join keys on, on a side
  the engine's `null_key_droppable` names, of a join not holding NULL equal. A query's own `IS NOT
  NULL` can sit below a shuffle over a one-lane input, and stays a filter.
  The planner's is wiring: tp1 and tp4 hold the same clusters, and reassembly puts it back below
  each shuffle on a key the plan's filters tested, on those sides. Columns are `(relation,
  ordinal)` identities rather than positions, since a reordered tree renumbers every position.
- **One-row relations.** A relation of at most one row reorders freely among inner joins: crossed
  in anywhere, it adds its columns to every row, or empties the result wherever it sits. So a
  `GpuCrossJoin` with such a side joins the cluster of inner joins beside it, above or below; the
  side becomes a relation, and DPhyp places it. tpcds q23 is the case. `best_ss_customer` crosses
  the one-row `max_store_sales` in below its group-by, and the plan crossed it onto the 2.75M rows
  of `store_sales ⋈ customer`, in each of the CTE's two inlined copies. DPhyp crosses it onto
  `customer`, 100,000 rows, before the hash join with store_sales, as DuckDB does. Each copy costs
  129.6 MB less at tp1 and 128.8 MB at tp4: the 88 MB cross join becomes 1.6 MB, and the 66 MB
  project that only reordered the hash join's columns for it folds into the hash join's
  projection, against 22.8 MB more of hash join output and build. q23's final ratio goes from 2.73
  to 2.37. Which relations count is the plan's shape, never an estimate (`at_most_one_row`;
  `optimizer.md`, "Clusters"). The answer is right either way, as inner joins and cross products
  reorder freely at any row count; the risk is cost. A relation wrongly taken for one row lets
  DPhyp cross it into a larger relation, on one lane, which the infinite cost of a cross product
  exists to prevent; a missed one is only a missed reorder. A partial aggregate with no group-by
  emits a row per input batch, even on one lane (tpch q22 at tp1), and a sort keeps its `fetch` per
  lane and per batch; a memory source is never one by shape, so a replan that keeps a one-row side
  walls its cross join again. In a cluster with a non-inner join the cross join stays a wall: moved
  into a side that join pads, the padded rows would read NULL for its columns, and an empty one-row
  relation would no longer empty the result. So does one whose one-row relation a key or a residual
  reads. A `GpuCrossJoin` carries no residual, and a relation keyed to the rest only through the
  one-row one would leave every order crossing two larger relations; the nested-loop join that would
  carry a residual is #321's. Cross joins of one-row relations alone (tpcds q28, q61, q88, q90) hold
  no hash join and form no cluster.
- **Cluster ids.** Each cluster is `MJ<n>`, numbered per query in plan order, outermost first
  (`multijoin.named`, which the pipeline does right after `names.aliased` numbers the tables read
  twice, and `join_order.ordered` does for a plan given unnamed), and every join it holds carries
  the id. It lives on the join node
  (`EngineNode.mj`), not in the plan text and not in a table keyed by node identity: every
  rewrite copies nodes and the copy carries it, and disassembly gives the joins it makes their
  cluster's. A replan's plan is named already and keeps its ids; a cluster read from memory
  since leaves its number unused. `.cpu.txt` shows the id as `mj=MJ<n>` on each clustered join,
  and `.optimizer.txt` heads each DPhyp call with it.
- **Disassembly** (`disassembly.py`) derives each new join's wiring as the translator would rather
  than carrying the old plan's exchanges, which were placed for keys the new join may not use. A
  join over the same relations as one the plan had keeps that join's lanes — DataFusion's choice to
  collect a small build. A one-row relation changes no join's lanes, so a hash join's are looked up
  by its relations less the one-row ones. A join that only one-row edges cross is a `GpuCrossJoin`,
  wired as the translator wires one, with no key to co-locate its sides on
  (`planner/translator/nodes.rs`): both sides merged onto one lane, the build one batch, the output
  on one lane and hashed on nothing, which a hash join above shuffles onto its keys. A cross join of
  two sides of more than one row raises. The cost never chooses one: `assemble` walls a cross join
  whose one-row relation a key reads, so each hash join's keys join larger relations on both sides,
  the plan's own order prices finite, and an infinite order never wins. In q23 at tp4 the cross
  join's output is the hash join's build, shuffled onto its four lanes. A new root joining on other
  keys is shuffled back onto the plan root's hash where something reads that hash before the next
  exchange: a hash join, a final aggregate, or an enclosing cluster whose join may take the relation
  as hashed on its keys, since the relation declares that hash. Per-lane nodes — sorts, partial
  aggregates, projects, a union — read none, and get no shuffle. A root the plan had on one lane
  comes back onto one, a `GpuMergePartitions` above the new root: q23's at tp4 was its cross join.
  The limit: a cross join rebuilt at the top of a cluster whose plan root has several lanes, its
  hash read by nothing above, comes back on one lane; no corpus plan has it.
  `test_disassembly_corpus` holds every cluster of every golden, rebuilt in its own order, to the
  layout the engine printed, `test_ordered_corpus` every golden ordered to a plan that builds, no
  final aggregate's groups split across lanes, and `test_engine_reassembled` to the answers.

### DPhyp on C_out

Each cluster goes to DPhyp (`optimizer/dphyp.py`, the `peacockdb-dphyp` crate over its C ABI) with
its key edges and one-row edges only: a hash join needs a key, a cross join a one-row side, and two
sets only a residual connects would be a nested loop. The residual goes on the first join that has
all its relations below it. DPhyp asks the cost of each connected set it reaches, once;
`join_order.SetEstimates` answers with `cardinality`'s formulas over one canonical order, so a set
has one estimate however DPhyp reached it.

- **Non-inner joins: TES.** Where a cluster holds a non-inner join, each join is one hyperedge:
  its whole predicate, on its total eligibility set (`optimizer/conflicts.py`). The TES is CD-A's
  (Moerkotte, Fender, Eich, SIGMOD 2013, §5): the relations the predicate reads, plus, for each
  join below that the two may not swap past by the paper's `assoc`, `l-asscom` and `r-asscom`
  tables, that join's side which would be left behind. CD-A keeps no conflict rules: it is
  correct and not complete, and as hyperedges it needs no crate change. CD-B and CD-C keep the
  conflicts as rules tested per (left, right) pair and admit more orders; the crate prices sets,
  not pairs, so they would need a pair callback. One edge per join means a set S holds at most
  |S| − 1 edges, so each pair DPhyp joins has exactly one edge across it, its sides unsplit: a
  non-inner join never takes another join's predicate as a residual. An inner join is one
  edge too in such a cluster, its conjuncts together; a cluster of inner joins only keeps an
  edge per relation pair. `test_conflicts` runs every order the TES admits, over every
  three-relation plan of the eight join types with NULLs in every table and NULL held equal or
  not, and a sample of four-relation plans, against the plan's answer.
- **Why DPhyp.** It is exact and enumerates each connected csg–cmp pair once, so its work is the
  number of connected pairs, never a pair no edge joins (a one-row edge joins every relation:
  below). On the prototype's key edges, which are all between two relations, it enumerates exactly
  what DPccp would; it also takes hyperedges, which is what predicates over three or more relations
  need. A greedy order is not optimal, and the clusters here are small enough not to need one: of
  the 555 runs in the committed corpus that called DPhyp, 5 hit the budget — tpcds q64's 18-relation
  clusters, at every mode.
- **One-row edges.** A one-row relation r has an edge to every other relation: no keys, no
  residual, selectivity 1, so DPhyp may cross it in anywhere. `rows(S ∪ {r}) = rows(S) × rows(r)`,
  and C_out, which counts r's columns on every join above it, crosses r in where the rows carrying
  them are fewest. The edge also connects any two relations through r, so a set holding r and
  two larger relations no key edge inside the set joins is connected: such a set costs infinity.
  The plan's own order is finite, since no key reads r (`assemble` walls r's cross join
  otherwise), so DPhyp never makes a cross product of two relations of more than one row. A set's
  estimate takes a one-row relation off first (`SetEstimates._join`): a larger one taken off first
  can leave the rest a product of two relations that its keys, of one class, join back as one key,
  and the product would be estimated as a join. The edge type has room for a residual and carries
  none here; #321 is the nested-loop join that would fill it. The limit: every set holding r is
  connected, so a cluster's pairs grow with 2^n where its keys are a chain, 3^n where they are a
  star. A chain of 11 relations has 220 pairs and a star of 10 has 2,304; with one one-row relation
  20,701 and 26,595, past `MAX_PAIRS` (10,000), where the cluster keeps the plan's order; a walled
  cross join would have let DPhyp order the rest. One relation fewer fits in each. q23's one-row
  clusters have 3 relations, 6 pairs.
- **The budget.** `MAX_PAIRS` is 10,000 connected pairs, DuckDB's. Past it the cluster keeps the
  plan's order and is only oriented again; the greedy fallback DuckDB has is not built.
- **Why C_out in bytes.** A set's cost is its rows times the width of what the joins above and
  the cluster's output need of it (`join_order.SetEstimates.cost`, over `cost.row_width`). Every
  term is a join's output, so per-kind weights would cancel between two orders: the cost needs
  estimates and no calibration.
  Bytes rather than rows, because a reorder changes what each join carries, and bytes are what
  the engine's cost counts.
- **What is reported.** Every set DPhyp priced is kept in the report (`JoinOrder.priced`) and not
  printed: printed, they would be 97 % of q64's section, most from calls the budget stopped, and
  they move by thousands of lines on any estimator change. Relations are named as well as
  numbered (`names.py`): a relation's index `rN` shifts from call to call as a replan turns builds
  into memory sources, while its name stays until the relation itself is one (tpch q18's customer
  becomes `m0`), so the page's columns of one cluster compare. A table the plan reads twice is
  numbered on its scan node (`EngineNode.alias`), as the cluster id is on its joins, because every
  rewrite copies nodes and the copy carries it; a memory source keeps which of its columns are an
  aggregate's (`EngineNode.aggregate_columns`) for the same reason.

### Orientation after DPhyp

The crate decides no sides; `join_order.orient` does, bottom up, after DPhyp returns. For an
inner join both orientations emit the same rows, so C_out is a function of the set and DPhyp can
price sets alone. Which side builds is not: it depends on how many batches the probe arrives in
— a function of the subtree's shape and lanes — and a probe not hashed onto the join's lanes is
shuffled first, cut once per lane. Folding that into DPhyp would give one set several costs. So
each inner join builds its cheaper side: build bytes × (1 + copies × probe batches). The term no
longer prices a copy: the session builds once. It stays because pricing the build as the session
holds it, bytes and its hash table, measured worse (tpch q9 at every mode); what it should price
is #294's question.

A non-inner join keeps the plan's type and build side: it builds the side holding the relations its
TES has on the side the plan's join built. A `Left` join whose preserved side built still does, as
one set or as a larger one after a reorder. Nothing prices a semi or anti join's flip as the session
would run it (#294), and the reorders gain from order, not flips. Disassembly reads the type off the
tree it is given — `Left` where the preserved side builds, `Right` where it probes, the semi and
anti pairs alike — and `orient`'s tree gives back the plan's.

A cross join, a join only one-row edges cross, builds its one-row side, the least any build can
hold; between two one-row sides DPhyp's left builds, as on any tie. It is priced on one lane, its
probe merged, because the translator wires it there; priced on the mode's lanes, a probe on four
lanes would count as shuffled.

### The adaptive run and replan

`engine/adaptive.AdaptiveDriver` reports `BuildDone` when a join's build side has emitted on
every lane and before the join sets it: true rows, bytes and the key NDV. `optimizer/replan.py`
stops the run where the build is more than `DEFAULT_THRESHOLD` times off its estimate, turns
every build made so far into a `GpuMemorySource`, optimizes again with their sizes known, and runs
a new driver. The trigger and the refusal, exactly: `optimizer.md`, "When a run replans".

- **Why only on builds.** A build is the one point where a true size is known while nothing
  above has consumed it: it is materialized one batch per lane, its key NDV countable exactly
  per lane, and its join has probed nothing. A stream's size is known only when it ends.
  The driver also has `BuildExceeds`, a build passing a byte cap; `run_adaptive` sets no caps.
- **Nothing runs twice.** A stopped run's `extraction` is the build just done and those set but
  not probed. Where any other node has made a call, the replan is refused and the run goes on,
  recorded as a refusal: cutting below a started accumulator would run its input again.
- **It ends.** A memory source is estimated at its true size, so a build that misses holds a scan
  or a join no source covers. The replan puts it under one, and a reorder adds no join, so those
  fall with every replan: a run replans at most once per scan or join that no memory source covers
  when it starts.

### Filters in flight: the gate, the observer and the swap

Behind `Fidelity.ENGINE` the driver runs dynamic filters as the engine's port does, in one pass
inside the run (`optimizer/in_flight.py`); the FULL pipeline's probe plans and its two passes are
untouched.

- **The build gate** (`PartitionedDriver.build_gate_open`). A join's lanes take their build only
  once every lane of the build side has a batch queued or is done; until then no lane of the join
  is ready. The build is held as one entry per lane, None for an empty one, so a scatter that drops
  empty outputs (tpch q2 at `tp4-sized`) and a `GpuInterleave` whose lane 0 finishes first both
  reach `BuildDone`. It moves step order only: the written stage, made again with the gate, is
  byte for byte (`test_reference_corpus.py`).
- **The observer.** `AdaptiveDriver` hands each `BuildDone` and the build's per-lane frames to an
  observer before any stop is tested; `InFlight` reduces the keys of each candidate the join makes
  (`Builds.FILTERED_OR_JOINED`) to a `KeySummary`, keeps the row groups they can meet and swaps.
- **The swap** (`AdaptiveDriver.swap`, `PartitionedDriver.remap`) rebuilds a scan's executors
  over the new mapping on every lane. It is refused for a scan outside the join's probe subtree
  and for one that has started; a plan here is a tree, so no source is shared. A scan several
  builds reach keeps the intersection of their survivors. The mapping is laid out by the mode's
  batch rule (`dynamic_filters.remap`); no survivors leaves empty lanes.
- **Exact row groups.** A pruned batch may hold groups that are not adjacent (`[10, 11, 23]`);
  FULL's reader slices from the first to the last, reading the groups between, and its goldens
  keep that. Under the switch the reader takes the named groups only (`TableSource.exact_groups`).

**The schedule against the engine's.** Both pick the runnable node of smallest height, ties
leftmost, and run every lane of it; a join holds its probe subtree from the start until every
lane has left build, so every scan of a probe region is unstarted at its `BuildDone` unless it is
also read from outside it. The differences:
- the prototype runs trees only: no DAG, no hold buffer, no concurrency cap, no shared source;
- the gate is the prototype's under the switch; the engine's driver sets a lane's build as its
  batch arrives until its own gate lands;
- a scan has started here once any lane of it has run (`AdaptiveDriver.started`); in the engine
  once its reader has an executor, which it gets on its first call, the same step;
- read-ahead (`prefetch`) is off in the reference's runs.

## run.py and the cost

`run.py` runs one task per (query, mode) in a process pool: the plan as planned, then the
pipeline, the optimized answer held to the planned one (`plans/answers.same_answer`). The
planned answer is DuckDB's (`test_engine_answers`), and no rule touches what sorts the rows, so
the planned run is the oracle and no DuckDB is needed. The parent alone writes, after every task:
one writer, no lock. Sections merge as the engine's goldens do (`corpus_golden.rs`): a run without
`--query` owns its files, a filtered run changes only its sections.

Cost is the engine's own function, `plans/cost_model.py`: `test_support/cost_model.rs` read from
`testdata/cost_model.conf`, summed and rounded as the Rust is, and pinned by deriving every
committed `-mini.cost.txt` again from its `cpu.txt`. It is applied to two prototype runs:

- **Only two prototype runs compare.** The prototype's rows match the engine's where no rule
  changed the plan, but its bytes are pandas' `memory_usage(deep=True)`: decimals are float64,
  dates datetime64, integers holding NULLs float64, and another pandas version moves every
  cost line. Its planned cost over the engine's figure has median 0.84 (tpch) and 0.85 (tpcds).
- **Optimized is all the work.** The final plan's run, every dynamic filter's probe plan and
  every run a replan stopped. A stopped run's scans are read again by the run after it: q64's
  stopped runs read 272–548 MB, and its optimized `storage_read_bytes` is still below the planned
  run's 806 MB at every mode, 393–664 MB.
- **Memory sources are free.** A memory source hands back a build a probe or a stopped run made
  and was priced for; reading it again costs nothing by nature, not by a multiplier
  (`cost_model.FREE`), and the ram-to-vram transfer it would cost on the device is a 0.0
  placeholder in the conf. Any other kind the conf lacks raises, as the engine panics.
- **Forwarders are free on both sides.** The engine's side charges each node's output bytes by
  its category's multiplier: a scatter (`GpuEmitPartitions`, `cuda_scatter_bytes`) copies every
  row and is charged its bytes; a forwarder (`GpuMergePartitions`, `GpuUnion`, `GpuInterleave`,
  `cuda_forward_bytes`) relabels lanes and hands batches on without a copy, and is charged 0.0.
  DuckDB's side (`testdata/duckdb_cost.py`, `node_materialized`) charges what a pipeline breaker
  materialises and its streaming operators (`STREAMING_OPS`, `UNION` among them) nothing. The
  engine still charges a projection and a filter, which DuckDB streams.
- **The final ratio is projected.** `cost_report.html` takes, per query, the min over modes of
  E × (O / P) / D: E the engine's `-mini.cost.txt` figure, O / P the prototype's optimized over
  planned at that mode, D DuckDB's `duckdb_cost=`. O / D would carry the prototype's byte scale
  into the comparison, pandas' rather than the engine's (#301), so the prototype contributes only
  its own ratio.
  A query the planner refuses at every mode has no final ratio.
- **The report reads its rules from the log it links to.** Rules fired counts the multi-joins a
  call reordered or flipped, the filters applied per pass and the replans, and links each to its
  lines of `<mode>.optimizer.txt`; `cost_report.py` reads both from that file when it renders, not
  from `.costs.txt`. A line number stored with the costs goes stale when a `--query` run rewrites a
  section above it, and `Fired` counts calls rather than multi-joins, and no filter that narrowed
  nothing.

The committed run: 620 (query, mode) runs, none failed. Optimized is cheaper in 80 tpch runs and 388
tpcds runs, dearer in 8, and equal in the rest; the median ratio is 1.00 for tpch and 0.52 for
tpcds. The dearer eight are tpcds q16 at every mode, by 0.02 %: its probe after order narrows
nothing, and the optimized runs pay 19,088 B more than the plan at tp1, 19,024 B of passthrough and
64 B of hash join, and 56,976 B at tp4 (also 56,752 B more scatter and 18,864 B less filter); and
q24 at the three tp4 modes, by 0.9 %, where the null-key filter reassembly puts on the store_sales
shuffle costs 187.7 MB more than the plan's and the order saves 181.3 MB of hash join, scatter and
passthrough (#297). The final ratio is within the published report's 1.4 for 37 of 43 tpch rows (20
of the 22 numbered queries, 17 of the 21 named) and 72 of 81 tpcds rows. Over the 620 runs dynamic
filters run 740 probes on the plan as written, narrowing 735 scans, and 165 on the order DPhyp made,
narrowing 55. DPhyp is called 3,122 times, 771 of the calls reorder and 10 stop at the budget, all
tpcds q64's; orientation flips 556 joins, and 689 replans run, probes' included, 120 more refused.
Bytes do not see the prototype's own time: q64 replans 8 times at every mode and is cheaper at each
(0.43–0.69), yet slower in wall time, which is Python estimation and DPhyp over 19 calls rather than
anything in the plan.

## The runtime

`engine/` models the rules `architecture.md` states under "The scheduling rule", "Early exit at
a limit" and "Memory accounting"; `partitioned_driver.py` and `scheduler.py` are the Python of
`executor/driver/`. Min-height-first with ties leftmost makes it a push model; queues stay at one
batch per lane once a join in its build phase holds its whole probe subtree. The naive rescan
survives as a test oracle, `tests/rescan.py`, checked pick by pick in five suites. Traits are
declarations only: the driver tests drive mocks (`tests/engine/mocks.py`), since what they test
is which node runs when, and the operator tests drive the real thing, both through
`BackendSelector`. Every plan in `test_end_to_end.py` runs under a real resident budget, so the
accountant is engaged rather than dormant.

What the model established, each pinned by the test named:

- The push behaviour falls out of the height rule alone —
  `test_a_batch_is_carried_to_the_root_before_the_next_one_is_produced`.
- The queue bound needs one rule, the transitive join hold: without it a two-sided shuffle join
  put its whole probe input (32 batches) in queues before the first `set_build`; with it, 4.
  `test_the_hold_is_transitive_over_the_whole_probe_subtree` and its neighbours in
  `test_scheduling.py`; each goes red with the hold dropped, restricted to the direct child, or
  weakened from any lane to all lanes.
- With the hold the scheduling half of the bound cannot go red; what the bound still guards is
  emission discipline, at most one batch per call per output lane —
  `test_the_queue_bound_assertion_is_live`.
- Multi-child forwarders drain left first: a source with nothing is skipped, and under
  min-height the leftmost child is the one holding a batch. Only `GpuMergePartitions` rotates —
  `test_a_multi_child_forwarder_skips_a_pending_source_instead_of_waiting`.
- There is no `Pending`: runnability is decided before any call, so a node with nothing to do is
  not chosen. `Exhausted` is the per-lane `finished` flag.
- Executor constructors take their lane (`ExecutorBackends` holds `Callable[[lane], Executor]`):
  a loader finds its row groups by lane. Cross-lane categories are built once and get `None`.
- A join's build lane delivers exactly one batch, an empty one included, so
  `GpuCoalesceAllBatches` emits one even from nothing.
- Whole-tree facts are validated in `plan.py`; what a node needs of its children is its
  `_validator`, composed from `operators/validation.py`, where the message can name the fix.
- A join's scratch is sized by its output, which `scratch_bytes(n_rows, n_bytes)` cannot derive;
  the executor is built from the node, so a fanout attached at plan time reaches it and the trait
  is unchanged. Model ≥ measured is therefore not an invariant: the accountant's contract is to
  fail cleanly when the accounted peak passes the budget. LeftSemi, LeftAnti and LeftMark also
  take each probe batch's keys distinct, at the device width the plan's schema gives them
  (`engine_ir.distinct_key_width`), as the engine's `call_bytes` prices them.
- The executor total is cached and refreshed per call, not summed: summing forces the accountant
  to hold every executor, which the Rust driver cannot.

### The step cap

`run()` raises `DriverError` once the steps or the calls pass `step_cap()`, the calls the run
owes so far: a source lane's batches (`max_batches`), one call per batch queued below the root,
and the closing call each readiness index ends with. Each is owed before or in the step that
makes its call, so a run that progresses ends with calls at most the cap, equal when every source
returns all it declares. Both counts are needed: a driver that picks nodes and calls nothing
makes steps and no calls; a source producing past its count makes calls nothing owed, which
steps alone miss over several lanes, since one step runs every lane. Prefetches are not calls:
counting them false-trips honest runs.

The cap grows with the batches queued because the plan's shape cannot bound them. Each
`GpuEmitPartitions` turns a batch into one per lane and nothing compacts them (#139), so stacked
shuffles multiply batches in the row-group modes. tpch q8 at `tp4-rowgroup` stacks six on its
probe path: (62 source batches + 192 lanes summed over its 63 nodes) × 63 nodes is 16,002, and it
takes 137,760 steps and 169,049 calls — the cap at its end. The same fragmentation is the full
corpus run's tail: tpch q9's planned run at `tp4-rowgroup` takes 1,200 s, its optimized run 28 s.
That time is the driver's Python per batch — per-row hash digests and `memory_usage(deep=True)`
— not pandas' own operations, which is why pandas stays.

### The limit

Both lowerings exist. Feeding only the sink, `skip`/`fetch` are `GpuUnload`'s and the driver
counts rows across lanes, per batch releasing the handle, narrowing the call to a row range, or
passing it whole; once satisfied the subtree is held for good. Anywhere else the limit is a node
over the one-partition input the planner guarantees, slicing only the two batches that straddle
the interval, and marked done as it is held. `test_limit.py` asserts on the unload calls, since
only they tell a limit from a filter applied after the transfer.

### Layout injection

An answer is a function of the rows, not of how they were divided.
`operators/injection.LayoutInjector` rebuilds a plan at a named preset — lanes, row groups, batch
sizes, hash placement from well spread to everything in one lane, zero-row batches injected at a
seeded probability. It rebuilds rather than edits, because a node's partitioning is baked into a
closure: every builder in `nodes.py` records its call (`Recipe`). A join is re-partitioned only
when both sides are hashed on its keys, and every placement is a pure function of the key
columns, so a plan that works only under a well-spread hash is broken, not unlucky.

## The operators

`operators/` keeps what the engine's plans need, and the name-addressed forms that two kinds of
test still drive.

- **Columns by position.** `engine_ir` resolves ordinals to frame names (`name@ordinal` where a
  schema repeats a name). A join renames its inputs to `Positional.joined` and picks its
  projection by ordinal from the join type's own output; it declares its hash where every row
  keeps its keys unpadded (`nodes._join_distribution`); a one-to-one node carries its child's hash
  to where `sources` puts it (`_copied_layout`, `_kept_hash`).
- **Each join type's own output** (`joins.own_output`): build alone for left semi and anti, build
  and the mark for left mark, probe alone for right semi and anti, both otherwise. The hash join
  and the nested loop cover all nine types, and every type streams its probe: one answer per probe
  batch, then a finish over `matched` for the five that emit build rows by what matched across
  every batch — Left, Full, LeftSemi, LeftAnti, LeftMark. A nested loop's `predicate=None` is the
  literal `true`. Null keys are held out unless `null_equals_null`, one rule for every type.
  `probe_schema` pads an outer finish that saw no probe batch. The cross join streams, Inner only.
- **A residual is part of each pair's match**, never a filter after it: a pair it rejects is no
  match, so an outer type pads that row and a semi or anti type counts it unmatched. Each pair is
  decided by the whole build and this batch, so a residual never stops a probe streaming —
  `test_a_residual_filter_rides_the_join`.
- **The planner's aggregate forms** (`aggregates.PlanAggregate`, `PlanCall`): init calls
  sum/count/min/max/mean/m2, merge calls sum/min/max/merge_m2 (Welford, Chan's merge); grouping
  sets with DataFusion's id, first key in the high bit; `final` expressions. A global aggregate
  over no rows is one row, an aggregate with no calls is a DISTINCT, the null group is kept, a sum
  over nulls is NULL. `PlanAggregateBatches` compacts on a doubling threshold and emits one typed
  batch even from no input.
- **Real row groups.** `parquet_scan` reads a file's own row groups as the planner mapped lanes
  to batches (`source.row_group_ranges`, `TableSource`, with fetch-ahead). `MemorySource` is a
  materialized build, one batch per lane, or none for a lane held as None, which got nothing
  under `Fidelity.ENGINE`.
- **Expression and hash details.** Comparisons are three-valued, a Float32 column against its
  literal in float32; LIKE becomes a regex over its two metacharacters, a pattern per distinct
  value where the pattern is a column (which the device refuses, #246); literals broadcast;
  cast, round, substring and date_part follow the C++, and a cast between timestamp units floors
  as cuDF's does (the engine's cpu truncates, #292). A shuffle key hashes as its SQL value — 5.0
  in an integer column holding a NULL lands where 5 does, a float32 -0.0 where 0.0 does — and
  NULL key columns are skipped, so all-NULL keys share one lane, as comet's hash does.
  By default crc32 stands in for murmur3: co-location needs a deterministic hash, not comet's
  bits. The reference's stages need the bits — empty lanes, per-lane NDV and every tp4 figure hang
  on where a row lands — so behind `Fidelity.ENGINE` an engine plan's scatter hashes as the engine
  does (`operators/murmur3.py`, `architecture.md`'s three departures from comet): each key encoded
  by the type the plan declares, since the frames have lost it — a decimal's unscaled value
  rebuilt at its scale as the 16 bytes of a `Decimal128(38, s)`, an integer column holding a NULL
  hashed at its declared width, a date as its days, NaN canonical and -0.0 as 0 — vectorised over
  numpy's uint32, strings by their Arrow buffers. Its vectors are comet's published ones and ones
  the Rust function gave for each key type (`test_murmur3.py`).

**pandas inside cuDF's vocabulary.** The operators are written against what pandas and cuDF
share, and `operators/frame.py` names the five rules: no index, no `apply` or callables,
explicit null placement on every sort, explicit null equality on every join, concatenation of
identical columns only. Each has a test in `test_operators.py` that fails if the pandas default
stands in.

**The joins as the session answers them.** `test_join_capability.py` runs every join type
through `joins.py`, which answers each call as the device's join session does: the build set
once, one answer per probe batch, a finish for the five types that need one. A guard reads
`join_session.cpp` and fails when it names a join type the prototype's enum does not. It drives
the name-based join classes, which are also the positional ones' base. `LayoutInjector` keeps the
synthetic `nodes.scan`, `rebatch` and the degenerate hash placements; the driver tests keep
`tests/engine/mocks.py`.

### DuckDB, the oracle

The corpus suites hold every answer to DuckDB's. It runs the query's own text over the same
parquet, so it catches a reading of the SQL that a hand-written pandas equivalent would share.
A compare asserts what SQL determines: the rows as a multiset and the ORDER BY columns by
position (`plans/answers.matches_oracle`). Whole rows by position would fail a tie: in tpch q11
two parts come to 223626.0 exactly, and which prints first is not the query's to say. Tables are
read whole: both benchmarks are clustered by date, so a row prefix is one quarter of 1992 and two
tables sampled independently join to nothing.

## Statistics

`optimizer/stats.py` takes NDV, composite NDV and a string's mean length from the dataset's
sidecar (`testdata/stats/<dataset>.json`, counted by `peacockdb analyze --exact`) and
everything else — rows, min/max, null counts — from the parquet footer over the row groups a
scan reads, so a pruned scan's statistics are its survivors'. NDV comes from the sidecar because
a footer's distinct count, where DuckDB writes one at all, is per row group, and those do not add
up to a table's; counting it at plan time would be a full scan, so the sidecar counts it once per
dataset.

- **The fingerprint.** Each table's sidecar entry records its rows and a sha256 over a text of one
  line per flat column and row group: its rows, NULL count and min/max, each rendered from the
  footer's typed statistics (`stats.fingerprint_text`, the engine's own byte for byte). A table
  whose file does not match is
  refused, table by table: never a guess, since NDV = rows is the error the sidecar removes.
  Vector columns (`*_embedding`) are left out of both the NDVs and the hash, so one sidecar
  fits tpch generated with synthetic or external embeddings. The fingerprint cannot catch every
  stale NDV — values can change between unchanged extremes — so the engine's tests count the
  sidecars again from the data, byte for byte (`stats::tests::recount`).
- **Decimals** are bounded from the stored integer and the scale: pyarrow before 23 cannot
  decode a decimal kept as INT32/INT64, which is how DuckDB writes them.
- **Intermediate NDV at a build** (`optimizer/observed.py`), the only statistics an intermediate
  result has. A build at `build_done` is materialized one batch per lane, so its distinct keys are
  counted per lane, never across lanes. Lanes hashed on columns among those counted hold disjoint
  values and the sum is exact; otherwise the NDV lies between the largest lane's count and the
  sum. Every build side in the goldens is on one lane or hashed on its own keys, so a join's own
  key NDV is exact; the bounds are for its other columns. `cardinality.measured` clamps the
  estimated NDV into those bounds and takes the true rows and NULL shares.

## The estimator's known limits

`scripts/exec_model/testdata/goldens/<bench>/tp1-single.cardinality.txt` holds every join's
estimate against the engine's rows, so a moved estimate is a named line. tpcds q64 is where the
estimator is worst: 37 joins, median q-error 4.88, 5 within 2×; the rest of tpcds is 624 joins,
median 1.20, 72.9 % within 2×. Each half of q64 (store_sales for 1999, then 2000, 18 joins each)
misses by independence and default assumptions, none of them a correlation:

| node | estimate | true | why |
|---|---|---|---|
| `cs_ui` HAVING `sum(cs_ext_list_price) > 2 * sum(refunds)` | 3,572 | 17,157 | an aggregate against an aggregate: DuckDB's default 0.2, true 0.96 |
| `cs_ui ⋈ (store_returns ⋈ store_sales)` | 57,142 | 279,021 | carries it: q 4.88 |
| the FK joins to `date_dim` (`d_year = 1999`), store, customer, two more dates, `cd1` | 11,373 throughout | 53,265 → 48,301 | each keeps every row in the estimate; the truth loses 0.7–3.5 % per join to NULL foreign keys |
| `cd1.cd_marital_status != cd2.cd_marital_status` | ×0.20 | ×0.79 | a column against a column: the default 0.2; five values, so independence would give 0.80 |
| promo, `hd` ×2, `ca` ×2, `ib` ×2 | 2,275 | 38,096 → 37,840 | the product of the above: q 16.6 (1999), 17.1 (2000) |
| item: six colours, `i_current_price` in [65, 74] | 105.6 | 12 | price read as uniform over 0.09–99.99 keeps 9.0 %, truly 0.92 %: skew, no histogram |
| `ss_item_sk = i_item_sk` | 13.3 | 37 / 2 | the item overestimate half cancels the rest: q 2.77 and 6.67 |
| the root, `cs1 ⋈ cs2` | 2.7 | 2 | q 1.33 |

So three limits: no histograms, so a skewed column's range is read as uniform; a comparison of two
aggregates, or of two columns, is the default 0.2 whatever the NDVs say; and a semi or anti join's
residual scales the matched share as if each row had one partner. Read as one value of the larger
NDV, `a != b` gives q64's residual 0.80 and, on a golden of 636 tpcds joins, moves the median
q-error down by 0.01, and tpch q21's anti join goes from q 2.56 to 1.10 — two errors cancelling, not
the third limit lifted. q21 is a self-join: the matched share, 0.59, does not know that each row's
own order holds a late line, the row itself, and `l_suppkey != l_suppkey` always rejects that pair,
which independence cannot see. The same reading also exposes an aggregate's NDV under functional
dependence (q46, q68: an aggregate keyed on `ss_ticket_number` with three columns it determines is
estimated at its input, 123 thousand against 10.7 thousand). Scaling each equi-join's rows, and each
side's matched share, by its keys' non-NULL shares fixes q93 (10.7 → 1.03); counting a join whose
q-error moves by more than 1 %, it worsens 157 tpcds joins and betters 175. q64's middle joins
worsen most, 16.6 to 26.4, since they are under already.

## What the prototype does not model

- **Concurrency.** The scheduler names what may run together — every lane of the picked node, the
  source lanes to read ahead — and the driver runs them one after another in one Python thread.
  A prefetch is a call made in the step, not overlap.
- **Time on the device.** Nothing is timed. `optimizer/call_cost.py` fits a per-call model from
  the sf40 calibration record, `fixed + slope × volume` per kind, which is what lanes and batch
  size would be chosen by where C_out sees no difference; no rule reads it yet.
- **The plan-time resident estimate** (`estimated_max_resident_size`), which the engine derives
  in Rust; and window functions, which the planner refuses.

Device bytes, the replanning's own cost, and statistics past a finished build are above, where
each matters.
