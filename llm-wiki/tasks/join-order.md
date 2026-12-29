# The engine orders each join cluster by DPhyp and rebuilds it over GpuNodes, dark

Kind: production

`clusters` cuts the written tree into join clusters and pins those that lack a statistic. No order
changes yet. `join-order` makes the order (`optimizer-port-design.md`, sections 3.1, 3.2, 4.3, 4.4
and 6). It enumerates each cluster with `peacockdb_dphyp::solve`, orients each join and rebuilds the
cluster as a GpuNode tree, wired by `wiring-split`'s functions. The guard keeps the written plan
where the ordered one prices dearer. `planner::plan_optimized` runs the order with `order` on, and
the opt cells keep `order` off.

The reason is `order-on` (design section 9, row 13). It turns the order on in the opt cells and
holds every opt golden to stages O and OF. A new order over GpuNodes has never run. So this task
holds the plan-time text to stage O. It runs every order on the CPU corpus against the written
answer, and the ordered trees on the device once.

`EM/` is `scripts/exec_model/`, and `REF/` is `EM/testdata/reference/`.

## The base

`join-order` stands on the merge of `clusters` (`637349b2`) and `filters-on` (`36afa884`), commit
`999582fb`. The two parents have two merge bases, `9d3a749d` and `3794c5e9`. The first parent holds
tasks 1, 2a–2c, 3 and 8–11; the second holds 1, 2a–2c, 3–7 and 8. So the base holds build-gate's
observer and `BuildDone`, key-stats, filters, filters-on, table-stats, the estimator, wiring-split
and clusters. Paths and lines below name the base.

The merge commit resolves 23 conflicting files: 15 under `peacockdb-core/src/`, 7 under
`llm-wiki/`, and `EM/README.md`. Three of its results bound this task:
- In the opt variant `filters` is on and `order` is off. The 15 `.opt.decisions.txt` files of the
  45 opt goldens open `rules=filters` (`llm-wiki/tasks/filters-on.md`, "The opt goldens").
- `test_support/corpus.rs` has 985 lines. The merge moved `committed_catalog` and
  `committed_samples` to `test_support/committed.rs` (`:13`, `:29`), which kept the file under 1000.
  This task moves the run functions out too (see "Where it runs").
- Two dark modules stay. `test_support/dark.rs` holds the switches, the rules check and the bytes
  rule. `test_support/corpus/dark.rs` holds `no_fallback` and the `dark …` line. This task edits the
  second.

The base's test counts are Rust 9103, C++ 295 and Python 2176, 11574 in all. The cpu block has
5398: `--lib` 1702, `test_cpu_corpus` 3574, `test_estimate_parity` 32, `test_corpus_goldens` 82,
`test_cost_model` 3 and `cli` 5. The gpu block has 3529, `gpu_tests::` 784 of them.

## What is fixed

- Condition 1 is q20's condition, and condition 3 is not built (see "q20").
- The planning bounds come from the sf1 plans. Holding the sf40 plans to them is `order-on`'s.
- The text at `tp4-sized` and the loaders sized again there are `order-on`'s (see "Later tasks").
- The budget wins over the guard. Where the memory budget refuses the written plan and the ordered
  plan fits, the ordered plan runs. It runs even where the guard prices it dearer. The log records
  both facts. This is a named difference from the prototype, which has no plan-time budget.
- The ordered trees run on the device in this task. A red device run is fixed here, and `done`
  waits for a green one. Only a device that is unavailable moves the run to `order-on`.

## Words

- A **load** is a `GpuLoadParquet` node. The **loader ordinal** of a load is its place, from 0,
  among the loads of the seed tree in preorder (`clusters.md`, "Words").
- The **seed tree** is the written tree after translation and sizing, the tree `optimize` reads.
- **Relation**, **cluster root**, **edge**, **TES** and **one-row relation** are `clusters.md`'s
  terms, and so are **relation order** and **relation ordinal**. **Pinned** is rule R's word for a
  cluster with a lack.
- A **set** is a non-empty set of a cluster's relations, as a mask.
- **C_out** of a tree is the sum, over its hash, nested-loop and cross joins, of
  `whole(whole(rows) × width)` (`Estimator::join_bytes`, `optimizer/mod.rs:563`). The cost of a set
  is the same term for the set's own estimate.
- The **chosen tree** of a cluster is the tree over its relations that ordering returns, oriented,
  build side first.
- The **budget order** of a cluster is its written order oriented again. DPhyp's pair budget gives
  it. It is not a fallback: the ordered tree still plans.
- A **fallback** is the written tree planned after an error, logged `fallback error=<variant>`.
- The **mode's lanes** are the mode's `PlanKnobs::target_partitions` (`planner/mod.rs:55-62`): 1 at
  `tp1-*`, 4 at `tp4-*`.
- **Stage O** is the prototype's written plan ordered under rule R, condition 1 and the guard. It
  runs no filter in flight, at `tp1-single` only (`EM/optimizer/stages.py:39`, `:46-47`). **Stage
  OF** is stage O's plan run with filters in flight.
- The **O text** of a query is its section of `REF/<bench>/O/tp1-single.ordered.txt`. It holds the
  cluster blocks and the `guard` line. It also holds the `node` and `default` lines of the plan that
  runs, and the `plan` block.
- The **dark run** is the CPU corpus run with `PCK_OPT_KNOBS` set. It writes no golden.
- `ORDER_ALONE` is the knob set with `order` on and every other switch off.

## The order of one cluster

`optimize` orders every cluster that `clusters` finds, pinned or not, in id order. Each cluster is
ordered on one estimator, the written tree's (`rule_r.py:139`, `:144-147`). The prototype solves
a pinned cluster too, so its asked sets and its planning counts are the prototype's. A pinned
cluster then keeps its written order.

The estimator reads the samples where `PlanStatistics::samples` is `Some`, as stage O does. With
`None` the order runs on the estimate without samples, which `Estimator::new` already allows. Every
corpus caller passes the committed samples. The optimizer's toy case passes none
(`optimizer/tests/mod.rs:79-84`).

### Numbering and edges

DPhyp numbers relations by loader ordinal, those with no load (`-`) last in relation order
(`numbering`, `EM/optimizer/join_order.py:355-359`). The two orders differ in one corpus cluster,
pbench `empty-side-left-join`'s `MJ1` (derived: the prototype's numbering over the 288 clusters at
`tp1-single`).

DPhyp gets each edge with keys and each one-row edge. A residual-only edge is not passed
(`join_order.py:340`). Each edge is mapped into DPhyp's numbering first. Its side with the lower
lowest relation goes first.

The edges are then sorted by the lowest relation of each side, in DPhyp's numbering, then by the
masks (`:342-346`). The chosen tree does not depend on this order: `neighborhood` ORs the edges
(`peacockdb-dphyp/src/enumerate.rs:85-93`). The order is copied so that each join's edge is the
prototype's too.

### The cost of a set

The cost callback first estimates the set, then gives its cost in bytes (`solved`'s `cost`,
`join_order.py:334-338`; `SetEstimates.cost`, `:51-61`):
- `f64::INFINITY` where the set holds more than one relation that is not one-row and these are not
  connected by key edges (`:55-57`);
- otherwise `whole(whole(rows) × width)` (`:58-61`).

The estimate comes first, so a set priced infinite still asks its key sets and still counts its
`equi_join` calls. The width sums the columns that the joins above and the cluster's output read
(`needed`, `:72-81`). These are the output columns of the set first, then each crossing edge's keys
and residual columns, each once. `row_width` adds the widths in that order, so the order fixes the
floating-point sum.

Each set has one estimate, independent of DPhyp's path (`_estimate`, `:83-94`):
- An inner cluster peels one relation and joins it back (`_join`, `:150-170`). It tries the one-row
  relations first, then every relation, each from the highest in relation order. It peels the
  first whose removal leaves the rest connected by any edge, keyed or not.
- A cluster with a non-inner join splits by the TES (`split`, `_split`, `_applied`, `:96-143`).
  A set is **made** where it is one relation or splits so (`_made`, `:119-120`). The split first
  tries each relation, from the highest in relation order. It peels one where the rest is made
  and an edge joins the rest to it (`:104-109`).
- Failing that, it takes the first two-way split, in falling submask order, whose first part holds
  the set's lowest relation. Both parts must be made, and an edge must join them (`:110-117`). The
  join is estimated by its type.
- A residual multiplies the matches by the default 0.2 (`:133`, `:164`).

The split reads relation order, not DPhyp's numbering, as the prototype does. A set of a non-inner
cluster that no join makes is `PlanError::Invalid` (`:92-93`). The estimates call
`Estimator::equi_join`, `typed`, `shaped` and `row_width` (`optimizer/mod.rs:521-560`).

### DPhyp

`optimizer::order` calls `peacockdb_dphyp::solve(n, edges, cost, 10_000)`
(`peacockdb-dphyp/src/lib.rs:62-81`) in Rust. `peacockdb-core` gains a path dependency on the
crate, and the crate does not change (design section 12).
- `Ok(Solved)` gives the tree, its cost and its pair count. A join's left subtree is its first
  build, as the prototype reads the postfix (`EM/optimizer/dphyp.py:73-82`).
- `Err(BudgetExhausted)` gives the budget order (`join_order.py:348-352`). The corpus has two such
  clusters, tpcds q64's `MJ2` and `MJ4`. Each holds 18 relations and 335,762 pairs (derived: the
  pair count by search, every set priced 0).
- Any other `Unsolved` is `PlanError::Invalid`, which falls back (see "Failure").

The callback is infallible (`-> f64`). An error inside pricing, such as a column type with no
width, is held outside the crate. The callback keeps the first error, answers 0 for each later set,
and `order` returns the error once `solve` returns, as `dphyp.py:47-66` does.

The tie rule is the crate's: the first strictly cheaper split stays (`enumerate.rs:162-171`). So
the numbering decides ties, on both sides.

### Orientation

Orientation is `orient` (`join_order.py:188-220`; its term's open question is #294). It works
bottom up, and each side is a 5-tuple: its tree, mask, bytes, emitted batches and rows.

| side | bytes | emitted batches | rows |
|---|---|---|---|
| a relation | `whole(whole(rows) × width)`, the width of its whole root schema | `batches` of its root | its root's estimate |
| a join | the cost of its set, the width of the needed columns | `fed` of its probe | the set's estimate |

Each join chooses its build in this order (`_orient`, `:203-220`):
1. Where only one-row edges cross the join, it builds its one-row side (`_one_row_builder`,
   `:236-241`). Where both sides or neither are one-row, it builds the left.
2. In a cluster that holds a non-inner join, exactly one edge crosses each join that rule 1 does
   not settle (`_plan_builder`, `:223-233`). More than one is `PlanError::Invalid`, at an inner
   join too. A non-inner join then builds the side its plan join built, by the edge's
   `builds_left`.
3. An inner join builds the side with the lower `whole(bytes × (1 + fed batches of the probe))`.
   On a tie it builds DPhyp's left (`:217`).

`fed` is the count of batches a side reaches its join with (`_fed`, `:244-251`). A side keeps its
own count where the join is on one lane. A relation also keeps it where it is already on the join's
lanes and hashed on its keys to the other side (`_hashed_on_keys`, `:254-262`). Any other side
counts `min(emitted × lanes, max(rows, 1.0))` over its unrounded rows.

A joined side always counts so: its hash is on its own keys, which the next join's seldom are.
Only the product is rounded, as the prototype does (`compared`, `:68-70`). `_hashed_on_keys` is
orientation's test alone. It compares the sets of key ordinals, over every keyed edge inside the
two sides. Disassembly's test is another (see "Disassembly").

A node's batch count is ported from `batches` (`join_order.py:268-283`), since the engine's
`plan::batches` gives a layout, not a count (`plan/wiring.rs:28-33`):
- a single-batch node gives its lanes;
- a load gives the batches of its `partition_groups` (`plan/mod.rs:933`);
- a filter, a project and a merge pass their input's;
- an emit gives its input's times its lanes;
- a hash, nested-loop or cross join gives its probe's;
- a union or an interleave gives the sum of its inputs';
- any other node gives its lanes.

A join's lanes are 1 for a cross join. Otherwise they are the lanes of the written hash join over
the same mask, one-row relations left out, else the mode's lanes (`planned_lanes`,
`EM/optimizer/disassembly.py:271-288`). `optimize` takes the mode's lanes as a parameter (see
"Where it runs").

### Step 3 of rule R and the asked sets

The estimate's ask recorder is on while DPhyp and orientation run for one cluster, and off around
them (`Estimator::record_asks`, `asks`, `optimizer/mod.rs:580-591`; `rule_r.py:144-147`). So it
records the sets the order asks, not those of the plan's own estimate.

Step 3 is in `optimizer::cluster::rule_r`, beside steps 1 and 2 (`rule_r.rs:1-2`). It takes the
cluster's asks, through `Cluster::asked_by` (see "Where it runs"). Where steps 1 and 2 found no
lack, the cluster's lack is its first ask whose resolution is `Unknown`, as a `Lack::Set` (`_lack`,
`rule_r.py:175-190`). The cluster's **asked sets** are its asks that are not `Counted`, in ask
order (`rule_r.py:163-164`). So a set resolved as a key or bounded is listed and walls nothing.

In stage O, step 3 walls one tpch cluster, q5's `MJ1` on `lineitem(l_orderkey, l_suppkey)`, after
68 pairs. tpcds has no wall. The asked sets are (derived: `grep asked` over the O texts):
- tpch q5 `MJ1` `lineitem(l_orderkey, l_suppkey)`, and q7 `MJ1` `orders(o_orderkey, o_custkey)`;
- tpcds q15 `MJ1` `customer(c_customer_sk, c_current_addr_sk)`;
- tpcds q24 `MJ1` and `MJ2` `store_sales(ss_customer_sk, ss_store_sk) store(s_store_sk, s_zip)`;
- tpcds q85 `MJ1` `customer_demographics(cd_marital_status, cd_education_status)
  web_returns(wr_item_sk, wr_refunded_addr_sk, wr_order_number)`.

### Verdicts

Each ordered cluster has one **verdict** (`_verdict`, `stages.py:253-258`):
- `walled` where it has a lack, from any step. Its chosen tree is the written order, not oriented
  again;
- `reordered` where its chosen tree differs from the written order;
- `kept` otherwise.

A guard revert leaves each verdict as it is, as stage O prints q54's `MJ1` `reordered`. The guard's
own fact says what the guard chose. A budget order whose orientation flips a join is `reordered`,
as stage O prints q64's two.

`Cluster` gains these fields (types in `optimizer/mod.rs`, as `clusters.md`, "The cluster types",
places them):

```rust
pub(crate) hash_read_above: bool,            // a node above reads the cluster root's hash
pub(crate) asked: Vec<Lack>,                 // `Lack::Set`s asked and not counted, in ask order
pub(crate) chosen: Option<Chosen>,           // set by the order; `None` until it runs
pub(crate) struct Chosen {
    pub(crate) tree: Tree,                   // oriented, build first; written order where walled
    pub(crate) pairs: Option<u64>,           // DPhyp's pairs; `None` at the budget order
}
```

`Cluster::verdict(&self) -> Option<Verdict>` derives the verdict, `None` while `chosen` is `None`.
`enum Verdict { Reordered, Kept, Walled }` is declared beside it. Stage F's text needs no verdict
of its own: it is `Clusters::text`, which prints `written` as today (see "Parity with stage O").

## The ordered tree

### Disassembly

Disassembly builds the GpuNode tree of one chosen tree, as `disassemble` does
(`disassembly.py:53-70`; `_Disassembly`, `:83-235`). A cluster whose chosen tree is the written
order is not rebuilt (`reassembled`, `:44-50`).

Each side of a new hash join is wired as `_wired` wires it (`:153-177`):
1. A side on the join's lanes stays as it is, where the join is on one lane. At more lanes it
   stays where it is hashed on this join's side keys, in key order (`disassembly.py:158`). The
   side may be a relation or a join output.
2. Else, at a join on one lane, the side is `merged` (`plan/wiring.rs:49-55`). That is
   `_wired`'s lone `GpuMergePartitions`, with no emit and no coalesce.
3. Else the side is `shuffled` onto the join's keys at the join's lanes (`wiring.rs:38-45`).

`wired_join` then merges, filters and coalesces as it wires any join (`wiring.rs:343-412`). A join
on one lane over a four-lane side occurs at `tp4-*` only. There `planned_lanes` copies a written
join's one lane, which `wired_join` made by merging a broadcast build (#140, `wiring.rs:376-382`).

The null-key filter of a new join is `wired_join`'s own, by `can_be_null` (`wiring.rs:383-395`).
The prototype filters the keys in `cluster.nullable_keys` instead (`disassembly.py:167`). At
`tp1-single` no side is shuffled, so stage O shows no null-key filter either way. The OF parity at
four lanes is `order-on`'s.

A side's hash test in rule 1 reads the hash the node declares, `ByHash { hash_keys }`. It holds
where that vector equals the side's keys in key order, as `co_partitioned` reads it
(`wiring.rs:66-81`). It is not `_hashed_on_keys`, which compares sets. The order holds this test
itself. So it calls only wiring functions that have a delegate today: `lanes`,
`batches`, `shuffled`, `merged`, `wired_join`, `wired_cross`, `joined_schema` and `rebuild`
(`plan/mod.rs:1042-1183`). `co_partitioned`, `drop_null_keys_below_shuffle` and `can_be_null` keep
no delegate.

The other rules of a new join:
- **Join type.** It is the non-inner edge's type, mirrored where its kept side probes
  (`join_type_of`, `disassembly.py:253-259`). The mirror is one function, `plan::mirrored`. It is
  the match `JoinWiring::swapped` holds today (`wiring.rs:481-497`), which `swapped` then calls.
  `LeftMark` has no mirror and is `PlanError::Unsupported`, as today.
- **Wiring.** Each `JoinWiring` is built from the edges, so `JoinWiring::swapped` gets no caller.
  Its attribute's comment (`plan/mod.rs:1105`) names the tests alone.
- **Projection.** A side is asked first for the columns its parent needs of it. Then come the
  join's keys and residual columns on it, each once (`part`, `:87-109`). Each join projects its
  output to what its parent asked of it (`_joined`, `:206-218`). So stage O's plans hold no
  `GpuProject` between joins.
- **Build.** `wired_join` coalesces a build that is not single-batch (`one_batch_per_lane`,
  `wiring.rs:58-64`). So an aggregate that builds is not coalesced, as in stage O.
- **Cross join.** A join that only one-row edges cross is `wired_cross` on one lane
  (`_cross`, `:116-127`). Where neither side is one-row, it is `PlanError::Invalid`.
- **Residual.** An edge's residual rides the lowest join whose two sides hold the edge's span and
  split it (`_across`, `:262-268`). For a non-inner edge the span is its TES. Each column is read
  again from its new side (`_resided`, `:223-233`).
- **Several residuals.** They become one conjunction, in edge order (`_conjunction`, `:296-300`).
  The second residual's filter columns follow the first's, and its column indices shift by their
  count.
- **Refusals.** No key between two sides and keys disagreeing on `null_equals_null` are
  `PlanError::Invalid` (`:95-96`, `:148-150`).

The new cluster root:
- comes back onto one lane where the written root was on one (`:61-62`);
- is shuffled back onto the hash the written root declares, where `hash_read_above` holds and its
  lanes or hash differ (`:63-66`);
- takes the written root's schema whole, names and nullability included (`:67-69`).

The schema needs one entry beside `wired_join`, so no `JoinWiring` literal changes:

```rust
pub(crate) fn wired_join_as(build, probe, wiring: JoinWiring, schema: Schema) -> Result<Box<dyn GpuNode>, PlanError>
```

It is `wired_join` with the given names and nullability in place of `joined_schema`'s. A field type
that differs from the derived one is `PlanError::Invalid`. `wired_cross` already takes its schema
from the caller (`wiring.rs:551-572`). The engine gives the schema to the root join, and a merge or
an emit above passes it on. At `tp1-single` no root is shuffled back, so the plan text equals
stage O's.

### The hash a node above reads

`hash_read_above` is set by the finder, as `clusters` in the prototype sets it
(`EM/optimizer/multijoin.py:188-228`):
- at the plan root it holds where the root declares a hash;
- for a cluster in a relation of another cluster, by `_hash_joined_on`: the relation declares a
  hash on columns among its keys (`:204-213`);
- below any other node, by `_reads_hash` (`:219-228`), over the kinds of `_EXCHANGES`
  (`:216`). An emit, a merge, a sorted merge or an
  unload reads none. A hash join or a final aggregate reads it. Any other node passes on what is
  above.

The finder walks a stack of bare node indices today (`optimizer/cluster/assembly.rs:21-45`). From
this task each stack entry carries whether a node above reads the hash. The docstring of
`_hash_joined_on` records that the rule adds no shuffle beyond those of q10, q35, q56 and q60
(`multijoin.py:205-208`).

### The rebuilt tree

The rebuild walks the seed tree once in preorder. Clusters and their fields name nodes by their
preorder index in the seed tree, as the finder found them (`optimizer/mod.rs:67-68`).
- At the root of a reordered cluster it emits the disassembled cluster. Each relation subtree is
  rebuilt first, so a nested cluster is rebuilt inside its relation.
- Every other node is copied by `plan::rebuild` with its rebuilt children (`plan/mod.rs:1042`).

An outer cluster is ordered and oriented on the seed tree's estimates and layouts. Its disassembly
wires the rebuilt relation. The rebuilt relation keeps the seed relation's lanes and hash wherever
an outer join reads them. The one-lane root and `hash_read_above` give that.

The rebuild also gives the **carried ordinals**: for each load of the new tree, the loader ordinal
of the seed load it copies. A relation subtree is copied whole, so its loads keep their seed order.
Design section 3.1, "Scan identity", asks for this: the decision log names a scan by its seed
ordinal.

`optimize` returns `Ok(None)` where no cluster is reordered. The seed tree then plans as
`planner::plan` plans it. That is the prototype's case too: `reassembled` returns the written
object (`rule_r.py:166-169`; `disassembly.py:44-50`).

## The guard

The guard prices the whole written plan and the whole ordered plan by C_out, with the samples
(rule 7, design section 3.5; `Guard`, `rule_r.py:107-114`; `plan_cost`,
`EM/optimizer/cost.py:64-67`). Every join counts, in and out of clusters. The written plan's figure
is the written estimator's `join_bytes`. The ordered plan's needs one more estimator, over the
rebuilt tree. The guard prices the ordered plan dearer only where it is strictly dearer. A tie
keeps the ordered plan.

The guard runs for every query with `order` on, clusters or not. A query with no reordered cluster
prices both plans equal, from the one estimator. tpch q1 prints `guard ordered written=0 ordered=0`
(`stages.py:224-226`).

In stage O the guard keeps the written plan in one query: tpcds q54, `written=111259
ordered=250950`. At `tp4-*` it also keeps tpcds q52 (derived: `stages.decided` at the five modes).
The guard prices the ordered plan cheaper in 13 tpch and 58 tpcds queries at `tp1-single`, and equal
in 35 and 23 (derived: the same).

A dearer ordered plan still comes back from `optimize`, marked dearer. The pipeline then runs the
written tree, unless the budget refuses it (see "Sizes and the budget").

## Sizes and the budget

Sizing precedes ordering, because orientation reads batch counts (design section 3.1). Sizing
reads `planner::estimate` only at `BatchSizing::Budgeted`, that is `tp4-sized`
(`planner/pipeline.rs:46-57`). `checked` prices the tree that will run at every mode
(`pipeline.rs:94-103`). Its refusal is `certain_accumulator_bytes >= budget`
(`planner/memory_estimation.rs:38-45`).

With `order` off the pipeline sizes and refuses as today (`pipeline.rs:39`, `:46-57`). So no written
plan, golden or benchmark tree moves. With `order` on it runs these steps:
1. The seed tree is sized without the budget's refusal.
2. `optimize` orders it.
3. With no ordered tree, `checked` takes the seed tree.
4. With an ordered tree the guard does not price dearer, the ordered tree is sized as the seed was.
   `checked` then takes it. An error there falls back, and `checked` takes the seed tree.
5. With an ordered tree the guard prices dearer, `checked` takes the seed tree. Where the budget
   refuses it, the ordered tree is sized and checked, and runs if it fits. Otherwise the written
   tree's refusal refuses the query.

Skipped alone, the refusal leaves `budget - certain_accumulator_bytes` to underflow (`:46-50`). So
the unrefused form is a new entry:

```rust
pub(crate) fn estimate_unrefused(root: &dyn GpuNode, budget: u64) -> Result<MemoryModel, PlanError>
```

It is `estimate` without the refusal. Its remainder saturates at 0, so each source's target is
`coarse(0)`, `MIN_TARGET_BATCH_BYTES`, at most the source's bytes (`:93-98`). That is the seed
batching's own size (`pipeline.rs:108-115`). Where a tree fits, the two entries give the same
model. So a written tree that runs with `order` on is the tree `planner::plan` makes.

**A refused written plan whose order fits.** Where the ordered tree runs, the pipeline prices the
written tree by `estimate_unrefused`. Where its certain bytes reach the budget, the pipeline records
`refused plan=written`. That is "a gain, listed apart" (design section 3.2). In step 5 the guard's
fact keeps `verdict=written`, and the `refused` fact says the ordered tree ran.

No sf1 plan is refused for the budget. The sf1 refusals are translation's and DataFusion's: tpcds
17 per mode, pbench 1 at `tp1-*` and 2 at `tp4-*` (derived: `grep ^refused` over
`testdata/goldens/*.sf1/*.plans.txt`). So a planner test plants a budget. The candidates are sf40's
tpcds q17, q25 and q29 at `tp1-single`, refused written
(`testdata/benchmark-results/h100-80gb-hbm3/cases.csv`). Their listing is `order-on`'s sf40 plans.

## Failure

Any error before the main run discards the ordered tree. The written tree, which the order only
read, plans, and the log records `fallback error=<variant>` (design section 3.2;
`pipeline.rs:77-88`). The optimizer returns errors and never panics. The errors are:
- from pricing: a column type with no width, held through DPhyp (see "DPhyp"), and a set of a
  non-inner cluster that no join makes;
- from DPhyp: any `Unsolved` but the budget;
- from orientation: more than one edge across a non-inner join;
- from disassembly: no key between two sides, and two many-row sides under one-row edges. Also
  keys disagreeing on `null_equals_null`, a `LeftMark` to mirror, and a schema type that differs;
- from the planning budget: a count over its bound (see "The planning budget");
- from sizing or `checked` of the ordered tree: validation, an empty schema, the output schema, the
  recipe depth cap (#169), and the budget's refusal.

`optimize` holds its facts in a buffer and records them only after the rebuild and the guard. So an
error inside `optimize` records no order fact: only the `fallback` fact follows the header. An
error from sizing or `checked` of the ordered tree comes after `optimize` returns. Its order facts
stay, and the `fallback` fact says the written tree planned.

## The planning budget

The optimizer's planning has a budget in counts, not time (design section 6). Three counts:
- **pairs**: DPhyp's pairs per cluster, bounded at 10,000 by `max_pairs` (design section 4.4);
- **footer reads**: the reads the query's planning asks of the `FooterCache`, decodes and hits
  together. It is the change of `FooterCache::counts` across `optimize` (`stats/mod.rs:207-209`).
  Hits count, so a warm session gives the count a fresh one gives;
- **estimator calls**: the `Estimator::new` passes and the `equi_join` calls that `optimize` makes
  for one query, the guard's included. `optimize` counts them itself, since the estimator has no
  counter.

The order checks the footer and estimator counts after each cluster and after the guard. A count
over its bound is `PlanError::Unsupported` naming the count, which falls back to the written tree.

The two bounds are ten times the sf1 maximum of their counts. The pairs keep DPhyp's 10,000. The
maximum is over the dark run of the three benchmarks at five modes. The dark run first prints the
counts with no bound, and the constants in `optimizer::order` follow. The bounds are a parameter of
an inner function, so a test can pass small ones; `optimize` passes the constants.

The detail file and `llm-wiki/artifacts/join-order/budget.md` record the counts per bench and mode:
maximum, median, 90th percentile and sum. `order-on` holds its sf40 plans to the bounds (design
section 6).

The prototype's counts at `tp1-single` show the expected scale (derived: `stages.decided` with
counters, the five modes giving the same):

| bench | queries | pairs, max (query) | next largest pairs (query) | footers, max | `equi_join`, max |
|---|---|---|---|---|---|
| tpch | 48 | 116 (q8) | 68 (q5) | 7 (q8) | 106 (q8) |
| tpcds | 82 | 335,762 (q64) | 313 (q85) | 13 (q64) | 13,661 (q64) |
| pbench | 83 | 7 (not-in-correlated) | 1 | 3 | 35 |

A row is one bench. "Footers" counts distinct tables, since at sf1 a table is one file. The
engine's counts are its own and need not equal these. No cluster lies between 313 and 335,762
pairs, so the bound of 10,000 parts the two q64 clusters from every other.

## The decision log

### Plan-time facts

With `order` on, `optimize` records these facts. Each is one line of `optimizer::log`'s grammar: a
value holds no space and no `=` (`log.rs:214-223`).

```
cluster id=MJ<n> relations=<o,…> lacks=<lack|-> verdict=<reordered|kept|walled> order=<tree> pairs=<n|over>
asked cluster=MJ<n> table=<t> columns=<a>,<b>,…
guard verdict=<ordered|written> written=<C_out> ordered=<C_out>
budget footers=<n> estimates=<n>
refused plan=written
```

There is one `cluster` fact per cluster and one `asked` fact per asked set. There is one `guard`
and one `budget` fact per query. The pipeline records a `refused` fact where the budget refuses the
written tree and the ordered tree runs.

- `id`, `relations` and `lacks` are `clusters`' fields, unchanged (`log.rs:47-65`). Where `chosen`
  is `None`, `Fact::cluster` writes these three alone, as today.
- `order` is the chosen tree over relation ordinals, `-` for none. Stage O's spaces become commas:
  stage O's `(((3 5) 4) ((0 1) 2))` is `order=(((3,5),4),((0,1),2))`.
- `pairs` is `over` at the budget order. So tpcds q64's budget order is in the log, which stage O's
  text does not show.
- `Fact::asked` cleans its table and column names with `word()`, as the `lacks` field is cleaned
  (`log.rs:42-65`, `:92-94`). `is_value` refuses a space, an `=` and a newline (`:221-223`), and
  `word()` replaces the first two. It gains the newline. So no name panics `log::with`
  (`:33-40`).
- The log carries no condition. Under condition 1 the condition decides nothing. It needs a second
  estimator without samples per query, the prototype's `bare` (`rule_r.py:140`), for a line no rule
  reads. The parity renderer keeps it, as today.
- The log carries no per-node figure and no default mark. tpch and tpcds would add 567 and 3,505
  node lines per mode at `tp1-single`. The parity target renders them from the estimator, as for
  stage F.

The log sorts by kind, then by line (`order_key`, `log.rs:157-164`). tpch q2 at `tp1-single` with
`ORDER_ALONE` logs these plan-time lines, the `budget` fact aside (derived: stage O's q2 section
and its DPhyp pairs):

```
cluster id=MJ1 relations=0,1,2,3,4,5 lacks=- verdict=reordered order=(((3,5),4),((0,1),2)) pairs=49
cluster id=MJ2 relations=5,6,7,8 lacks=- verdict=reordered order=(((5,6),7),8) pairs=10
guard verdict=ordered written=51003344 ordered=4332830
```

`Fact::asked` loses its `allow(dead_code)` attribute (`optimizer/mod.rs:269`). Its one fact per
set is what `DecisionLog::asked` and `analyze --asked` read (`log.rs:111-131`;
`stats/analyze.rs:69-70`).

### The build fact's estimate

Each `BuildDone` writes a `build` fact (`optimizer/filters/in_flight.rs:119-122`, `log.rs:67-73`).
With `order` on, the fact gains `estimated=<rows>` before `rows=`:

`build loaders=<ordinals|-> keys=<names|-> estimated=<n> rows=<n> outside_started=<yes|no>`

`estimated` is the whole rows of the build side's estimate, in the plan that runs, with the samples
(`EM/optimizer/in_flight.py:40-46`). `rows` is the true rows of the run. Stage O's `.survivors.txt`
holds the same two numbers per build: 84 tpch and 661 tpcds `build` lines at `tp1-single`.
`estimated` equals `rows` in 40 and 286 of them, and is off by more than ten times in 4 and 49
(derived: the two files). `Fact::build` takes `estimated: Option<u64>`, `None` with `order` off.

The figures come from a new facade entry:

```rust
pub(crate) fn build_rows(tree: &dyn GpuNode, statistics: PlanStatistics<'_>) -> Result<BuildRows, PlanError>
pub(crate) struct BuildRows(BTreeMap<usize, u64>)   // per join, by `BuildDone.join`'s index
```

It builds one estimator over the tree that runs. The run's caller calls it, since that caller makes
the observer and holds the statistics. The prototype makes the same pass (`stages.py:200`). An
error from `build_rows` fails the case before the run, as an `InFlight::new` error does. Nothing
outside the tests calls it in this task.

### The observer under `order`

The `build` and `scan` facts come from `InFlight`, which runs today only with `filters` on. Stage O
runs no filter, yet its survivors hold `build` and `scan` lines. So with `order` on and `filters`
off, the run is observed by a new observer:

```rust
pub(crate) fn builds_only(tree: &dyn GpuNode, ordinals: LoaderOrdinals) -> Result<InFlight, String>
pub(crate) fn with_estimates(self, estimated: BuildRows) -> InFlight
```

`InFlight::builds_only` lists no candidate, reads no footer and prunes nothing. Its `answer` writes
the `build` and `scan` facts, and `InFlight::facts` adds `fired filters=0 pruned=0`
(`in_flight.rs:87-134`; `optimizer/mod.rs:344-348`). `InFlight::with_estimates` gives either
observer its `estimated=` figures. `InFlight::new` keeps its signature, so its callers stay.

The observer names a build's loaders by its `LoaderOrdinals`. For an ordered tree these are the
carried ordinals. `LoaderOrdinals::written` ranks the loads of the tree that runs
(`in_flight.rs:49-53`), which names scans that the seed does not.

Three gates choose the observer today, each on `filters` alone:
- `run_switched` (`test_support/corpus.rs:141-164`);
- `run_on_the_device` (`test_support/corpus_gpu.rs:96-98`);
- `in_flight_of`, which ranks by `LoaderOrdinals::written` (`corpus.rs:188-192`).

From this task `in_flight_of` makes the one choice, and the other two take the observer it gives:

```rust
pub(crate) fn in_flight_of(tree: &dyn GpuNode, footers: &FooterCache, switches: OptimizerKnobs,
    ordinals: LoaderOrdinals, estimated: Option<BuildRows>, what: &str) -> Option<InFlight>
pub(crate) fn run_switched(ctx: &SessionContext, tree: Box<dyn GpuNode>, what: &str,
    log: &mut DecisionLog, observer: Option<InFlight>) -> (CpuRun, Option<InFlight>)
```

`in_flight_of` gives `InFlight::new` where `filters` is on, and `InFlight::builds_only` where only
`order` is on. Otherwise it gives `None`. It ranks the loads by the ordinals the plan came with.
`estimated` is `build_rows`' figures where `order` is on, and `None` otherwise. Each caller makes
them, since it holds the statistics. `run_on_the_device` takes the observer in place of its own
`knobs.filters` test.

`answer` writes the `build` fact (`in_flight.rs:122`). It passes the figure `with_estimates` gave,
and `None` where the observer has none.

The counts `reordered=`, `walled=` and `reverts=` of stage O's `fired` line (`stages.py:204-211`)
stay out of the `fired` fact. The `cluster` and `guard` facts give them. `fired` stays a run fact.

## Where it runs

`optimize` takes the mode's lanes and returns the tree with its carried ordinals:

```rust
pub(crate) fn optimize(written, knobs, lanes: usize, statistics, log) -> Result<Option<Ordered>, PlanError>
pub(crate) struct Ordered {
    pub(crate) tree: Box<dyn GpuNode>,
    pub(crate) ordinals: LoaderOrdinals,     // the carried ordinals
    pub(crate) dearer: bool,                 // the guard prices it over the written plan
}
```

With `order` on and statistics given, it finds the clusters, builds the written tree's estimator
and pins. It orders each cluster, rebuilds and guards, and then records the buffered facts. With
`order` off it reads nothing, as today. With `order` on and no statistics it is
`PlanError::Invalid`, as today. `cluster::record` (`optimizer/cluster/rule_r.rs:8-20`) and its
facade (`cluster/mod.rs:40-45`) give way to this path.

The order's entry and the entries by which it reads `optimizer::cluster` are these, in
`optimizer/mod.rs`, under the sibling wall:

```rust
impl Clusters {
    pub(crate) fn order(&mut self, seed: &dyn GpuNode, planned: &Estimator<'_>, lanes: usize,
        counts: &mut PlanningCounts) -> Result<(), PlanError>;  // the order's entry
    pub(crate) fn ordered_text(&self) -> String;  // stage O's blocks
}
impl Cluster {
    pub(crate) fn asked_by(&mut self, asks: &[Ask]);  // step 3: the asked sets and a set's lack
    pub(crate) fn verdict(&self) -> Option<Verdict>;
}
pub(crate) fn joining(edges: &[Edge], left: u64, right: u64) -> Option<Vec<&Edge>>;
```

`Clusters::order` runs DPhyp, orientation and step 3 for every cluster and sets each `chosen`.
`optimize` and the parity renderer both call it, so the parity renders what the order chose.

`seed` is the tree the clusters were found in. Orientation and `planned_lanes` read its nodes by
the preorder indices the clusters hold. They read each relation root's lanes, batch layout,
`partition_groups`, declared hash and schema, and each written hash join's lanes. The set costs
read its field types for `row_width`. Neither `Estimator` nor `Cluster` holds these
(`optimizer/mod.rs:67-131`, `:404-412`).

`PlanningCounts` is declared beside it. It holds the `&FooterCache` and the cache's counts at the
start of `optimize`, the estimator count and the bounds. `Clusters::order` reads the footer count
through it as the change since that start, and checks the counts after each cluster. `optimize`
makes one per query and checks it again after the guard. The parity renderer passes one with no
bounds.
`joining` delegates to `cluster/conflicts.rs:107-116`. The mirror is `plan::mirrored(JoinType) ->
Result<JoinType, PlanError>`, with its delegate in `plan/mod.rs`.

`planner::plan_optimized` passes `knobs.target_partitions` as the lanes. Its closure already
captures `knobs` (`planner/mod.rs:140-152`), so the closure's parameters do not change. Its return
type does: `pipeline::plan` and `plan_with` take a closure that returns `Option<Ordered>`. A test's
planted closure builds one by `Ordered::planted(tree)`. It is a `pub(crate)` inherent method in
`optimizer/tests/mod.rs`, which any test module can call (`coding-style.md:66-80`). It ranks the
loads by `LoaderOrdinals::written` and is not dearer.

`planner::plan_optimized` returns a fourth item, `Option<LoaderOrdinals>`: `Some` where the
optimizer's tree runs, `None` where the written tree runs. `plan_with` and `pipeline::plan` return
it too. `planner::plan` keeps its signature.

The callers that run with `order` on:
- **The CPU cell** (`cpu_variant_case`, `corpus.rs:596-665`) passes the statistics already. Its run
  observes as "The observer under `order`" says.
- **The planning entry** (`plan_variant_at`, `corpus.rs:71-90`) returns the ordinals to observe by:
  the carried ones, or `LoaderOrdinals::written` over the tree.
- **The device entries** (`run_on_the_device`, `corpus_gpu.rs:84-140`, and `switched_on_the_cpu`,
  `corpus.rs:167-185`) pass no statistics today. Where `order` is on, they open the committed exact
  sidecar and samples, as the CPU cell does. The device opt cells keep `order` off, so they do not
  change.

`corpus.rs` has 985 lines, and five of its functions change. So the run functions move to a
sibling module, `test_support/corpus_runs.rs`: `run_planned`, `run_logged`, `run_switched`,
`switched_on_the_cpu`, `in_flight_of`, `logging_hook`, `run_hooked` and `observed_nothing`
(`corpus.rs:114-256`). No item is re-exported, which `coding-style.md:200-205` forbids. `corpus.rs`
reaches them by a private `use`, and then holds about 842 lines.

The callers outside `corpus.rs` name the new module: `corpus_gpu.rs:98`, `:102`, `:124` and
`:251`, `test_support/mod.rs:1451`, and `corpus/tests.rs:9-10`.

The CLI plans through `planner::plan`, so no CLI output moves.

## q20

`prototype-stages` chose condition 1, the sampled `LIKE` (`stages.py:36-37`;
`llm-wiki/artifacts/prototype-stages/conditions.md:23-30`). It lives in `estimator` and in every
stage's estimates. Condition 3 is not built, and nothing here walls a cluster for a default.

Under condition 1, q20 is 1.000 of written at stage O, against 1.194 with no condition. Its `part`
is estimated at 1,953 rows against 2,127 true, and its `MJ1` is `kept`. Condition 1 gives up
5,781,592 engine bytes over five modes, and changes q9's plan at three modes besides q20's.
Condition 3 would give up 10,786,610,887 and wall tpch q9, q18 and q21 whole
(`conditions.md:32-66`).

## Tests

### The order, ported

In `optimizer/order/tests/`, over trees built in the test:
- the prototype's ordering cases (`EM/tests/optimizer/test_join_order.py:52-367`): set estimates,
  set costs, orientation, one-row relations, the engine's rounding, the numbering and the edge
  order. 21 cases;
- the disassembly cases (`test_disassembly.py:57-354`), 22 cases. The written order disassembles
  to the written tree. The others cover residuals, nested clusters, the refusals and four-lane
  wiring. They also cover NULL-equal joins, the null-key filter, cross joins and the hash restored;
- the written order kept at the two one-row walls: the order leaves the plan text unchanged
  (`test_multijoin.py:479`, `:493`). 2 cases.

### The engine's own

In `optimizer/order/tests/`, 15 cases:
- a pricing error is held through DPhyp and returned once `solve` returns;
- at the DPhyp budget the budget order plans, and the fact says `pairs=over`;
- another `Unsolved` is `PlanError::Invalid`;
- in a cluster that holds a non-inner join, an inner join with two edges across it is
  `PlanError::Invalid`;
- a set the connectivity test prices infinite still records its asks;
- at four lanes, a relation hashed on its keys keeps its own batch count. A join output hashed on
  the next join's keys still counts as shuffled;
- a join on one lane over a four-lane side merges it, with no emit;
- at four lanes, a side hashed on `(k2, k1)` under a join on `(k1, k2)` is shuffled;
- the guard prices the ordered plan dearer where it is strictly dearer, and a tie keeps it ordered;
- a query with no cluster logs a guard with two equal figures;
- a footer count over a small bound falls back, through the inner function;
- an estimator count over a small bound falls back, the guard's estimator counted;
- an error in the rebuild leaves no order fact in the log;
- `Fact::asked` with a space, an `=` and a newline in its names writes a fact that parses;
- the `cluster`, `guard`, `budget` and `refused` facts read back through `DecisionLog::parse`. The
  case asserts the values read back: a two-digit ordinal, `lacks=-`, `pairs=over`, and the kinds in
  `order_key`'s order.

### The finder and step 3

In `optimizer/cluster/tests/`, 5 cases:
- the two cases on the hash a node above reads (`test_multijoin.py:209`, `:223`);
- step 3: an unknown set walls its cluster and is asked; counted sets leave it ordered with nothing
  asked (`test_rule_r.py:132`, `:140`);
- the slack: a set holds a column whose NDV is 0.99 of its rows less NULLs. The cluster stays
  ordered, and the set is asked. At 0.97 it walls. A toy dataset gives both, as `rule_r.rs`'s cases
  do.

### The planner

In `planner/tests/optimized.rs`, 4 new cases:
- tpch q3 at `tp1-single`, whose one cluster is `kept`, plans with `ORDER_ALONE` the tree
  `planner::plan` plans, byte for byte;
- tpch `hash-join` at `tp4-sized` with a budget of 32 MiB, under its 39 MB of certain bytes. Its
  closure reads the seed's load targets and returns `Ok(None)`. The seed is sized by
  `estimate_unrefused` to `MIN_TARGET_BATCH_BYTES`, at most each source's bytes. The query then
  refuses with the budget's error;
- a planted ordered tree runs where the budget refuses the written tree, and the log says
  `refused plan=written`;
- the same with the planted tree marked dearer: the ordered tree runs, and the log holds the
  planted `guard verdict=written` and `refused plan=written`. At a budget both trees reach, the
  query refuses with the written tree's error.

The last three cases plan through `plan_with` with `ORDER_ALONE`, so step 1 sizes the seed
without the refusal. Their closures stand in for `optimize`. With `order` off the seed's own
sizing would refuse before a closure runs.

The two planted cases use one tpch query at `tp4-sized`, with its first join swapped as
`swapped_first_join` swaps it (`optimized.rs:200-240`). It is the first tpch query whose swapped
tree holds fewer certain bytes than its written tree, by `estimate_unrefused`. The budget is the
midpoint of the two figures. Each case asserts that the swapped figure is the lower, so a query
that stops qualifying is red. Each doc comment names the query and both figures, as
`a_tree_its_own_estimate_refuses…` names its own (`optimized.rs:293-295`).

Where no tpch query qualifies, the cases plan a query of their own: a dimension scan joined to an
aggregate. A build over a scan holds certain rows and an aggregate's does not
(`memory_estimation.rs:33-36`). So a swap that builds the aggregate holds fewer certain bytes.

### Tests that change

- `planner/tests/optimized.rs` `order_logs_q2_s_clusters_and_plans_the_written_tree` (`:84-114`)
  becomes `order_logs_q2_s_order_and_plans_the_ordered_tree`. It reads the committed samples. Its
  log literal is that of "Plan-time facts", with the `budget` figures the engine logs for q2. The
  detail file lists them. Its tree differs from `planner::plan`'s. Its doc comment and the module
  doc (`:1-4`) change.
- `optimizer/tests/mod.rs` `order_records_a_cluster_and_keeps_the_tree` (`:55-90`) still returns
  `Ok(None)`. Its literal gains `verdict=kept order=(0,1) pairs=1` and the `guard` and `budget`
  facts. The toy's C_out is 160 both ways: 10 estimated rows of two 8-byte columns.
- The `optimize` calls of `optimizer/tests/mod.rs` (`:49`, `:79`, `:106`) pass 1 lane.
- The closures planted through `plan_with` return `Ordered::planted(tree)`: `optimized.rs:141-145`,
  `:164-168`, `:188`, `:284-285` and `:311-312`, and `test_support/corpus/tests.rs:330` and
  `:355`.
- Each `plan_optimized` result gains its fourth item: `optimized.rs:80`, `:100`, `:123`,
  `corpus.rs:84` and `src/tests/join_fixture.rs:214`. So does each `plan_with` result:
  `optimized.rs:145`, `:170`, `:190`, `:287` and `:314`, and `corpus/tests.rs:330` and `:355`.
- `Fact::build`'s callers gain the estimate: `in_flight.rs:122` passes the figure of
  `with_estimates`, or `None`. `test_support/stage_f/differences.rs:96` passes `None`.
- `optimizer/cluster/tests/engine.rs:91-116` does not change: its clusters have no chosen tree.

### The conflicts, ported

`test_conflicts.py:218-236` is ported to `optimizer/order/tests/conflicts.rs`. It runs in `--lib` on
`CpuBackend`, over four toy tables of 6 or 7 Int64 rows with two NULLs each (`FRAMES`, `:77-82`).
Each case disassembles every order that `joining` admits over the keyed edges (`_admitted`,
`:156-168`). It runs each at one lane against the written plan's answer, rows sorted and NULL as -1:
- every three-relation plan, one orientation drawn per order;
- 60 sampled four-relation plans;
- 150 sampled three-relation plans with residuals.

The plans range over every split of the tables, the 8 join types and both `null_equals_null`
settings (`_plans`, `:182-199`). The draws use fixed seeds of their own, since Python's `Random`
gives other plans. Each case asserts its counts, as the prototype's do: more orders than plans, and
more than 100 plans with a residual.

### The shapes' answers under a new order

Each of `clusters`' eight shape cases (`optimizer/cluster/tests/shapes.rs`; `clusters.md`, "The
shapes of section 8") gains an answer case in `optimizer/order/tests/shapes.rs`. It disassembles
every order of the shape's cluster that its TES admits, at most 16 drawn by a fixed seed. It runs
each on the CPU against the written answer, by the answer rule. Seven run at `tp1-single`. The
interleave shape runs at `tp4-sized`, as its `clusters` case does (`clusters.md:406`). The order is
given, not chosen: pbench orders nothing at any mode, so the statistics alone would test no new
order.

### Parity with stage O

The oracle is the O text of tpch and tpcds at `tp1-single`. The table gives what each file holds
(derived: `grep -c` over the two files).

| bench | sections | skipped | clusters | relation lines | reordered | kept | walled | guards | node lines | default lines | `plan` blocks |
|---|---|---|---|---|---|---|---|---|---|---|---|
| tpch | 48 | 0 | 33 | 111 | 16 | 16 | 1 | 48 | 567 | 107 | 14 |
| tpcds | 99 | 17 | 221 | 841 | 127 | 94 | 0 | 82 | 3,505 | 622 | 65 |

The cluster block is stage F's with the verdict, and an `asked` line before the condition:

```
cluster MJ<n> <reordered|kept|walled <lack>>
  relation <ordinal|-> <name>
  asked <set> <set> … | asked -
  condition sampled <fired|held>
  order <tree>
```

`Clusters::text` keeps stage F's block (`optimizer/mod.rs:173-179`), and a second entry,
`Clusters::ordered_text`, prints O's. So the F parity and the cluster tests that read `text` do
not change.

The renderer is `test_support/estimates/ordered.rs`, beside `estimates.rs`. It plans each query
with `ORDER_ALONE`, the exact sidecar and the samples, and renders the O text:
- the cluster blocks, from the clusters found, pinned and ordered by `Clusters::order`. The
  condition is rendered over the second estimator, as `cluster_text` does today
  (`estimates.rs:98-116`);
- the `guard` line, from the log;
- the `node` lines and mark counts, over the tree that runs;
- the plan text, where that tree is not the written one.

`EstimatedTree` gains the `guard` line and the plan text (`test_support/mod.rs:1169-1186`). The
comparison is a child module, `tests/test_estimate_parity/order.rs`, since the parent file has 854
lines. It compares as F's parity compares (`test_estimate_parity.rs:54-110`, `:161-222`):
- the `cluster`, `relation`, `asked`, `condition`, `order` and `guard` lines whole;
- each `node` line whole, and each node's count of default marks against its `default` lines. The
  `default` text is the prototype's own lowered expression, and no engine text equals it
  (`llm-wiki/tasks/estimator.md:118-127`);
- the `plan` block against the node part of the engine's plan text.

The ordered plans hold every load line of the written plans (718 at `tp1-single`, tpch and tpcds).
They fold 19 and 149 projects into joins (derived: the plan blocks against
`testdata/goldens/<bench>.sf1/tp1-single.plans.txt`). They also drop 1 and 10 coalesces over
single-batch builds. "Disassembly" makes both shapes, so the text is equal.

Six cases:
- tpch and tpcds at `tp1-single`, each section compared, the counts of the table asserted;
- a planted difference in a verdict, an `asked` line, a guard, a mark count or a `plan` line is
  found;
- a missing `plan` block is found;
- the two HyperLogLog cases below.

Both `REF/<bench>/O/differences.txt` list nothing. A difference is a defect that `join-order`
fixes, and O's list stays empty. Its reader and the test that a listed line still differs are
`order-on`'s (`llm-wiki/tasks/order-on.md`, "What it leaves"). pbench has no reference. The dark
run holds it to answers and bytes.

### HyperLogLog

Two cases render the O text over `.hll.json` at `tp1-single`, tpch and tpcds. Against stage O over
the same sidecar (derived: `stages.decided` over `.hll.json`):
- every verdict, wall and asked set is equal;
- the `order` lines are equal but in tpcds q17, q25 and q29, `MJ1` each. The cases assert those
  three:

| query | exact | HyperLogLog |
|---|---|---|
| q17 | `((((((3 (6 5)) 2) 7) 4) 1) 0)` | `((1 (4 ((2 ((3 6) 5)) 7))) 0)` |
| q25 | `(((((2 (3 (6 5))) 7) 4) 1) 0)` | `((1 (2 ((3 ((4 7) 6)) 5))) 0)` |
| q29 | `(((4 (((3 (6 5)) 2) 7)) 1) 0)` | `((1 (2 ((4 ((3 6) 7)) 5))) 0)` |

- the guard figures and node lines are not compared: they move a little everywhere.

So tpch q7 is `reordered` over HyperLogLog counts and q5 is walled, as design section 3.5 asks of
rule R. At the committed sidecars rule 3's slack moves nothing in q7. `analyze` clamps
`o_orderkey`'s HyperLogLog NDV to its rows, 1,500,000 (`testdata/stats/tpch.sf1.hll.json`). The
exact count is the same. q7 is `reordered` at 0.98 and at 1.0, exact and HyperLogLog alike. The
slack case of "The finder and step 3" tests the 0.98 instead.

### The dark run

`PCK_OPT_KNOBS=order` over the CPU corpus at five modes, outside CI. Each cell holds its answer to
the written answer and its cost to 1.10 of the committed written `.cost.txt`. Its log holds no
`fallback` fact (`corpus.rs:643-653`; `corpus/dark.rs:6-14`).

`dark::line` finds a pinned cluster by its `lacks` field, read by its key (`corpus/dark.rs:16-34`).
Today it tests the line's end, which every fact past `lacks=` defeats. The line gains the `guard`
and `budget` facts. The `cluster` facts on it carry the verdicts.

With `ORDER_ALONE`, at `tp1-single`, tpch and tpcds, each cell also holds its run to stage O:
- the `build` and `scan` facts equal the lines of `REF/<bench>/O/tp1-single.survivors.txt`,
  `estimated=` included;
- the `fired` fact equals the first three words of stage O's `fired` line;
- stage O's `walled=` is the count of `verdict=walled` facts, and `reverts=` is 1 where the guard
  prices the ordered plan dearer;
- stage O's `reordered=` is the count of `verdict=reordered` facts, or 0 where the guard prices the
  ordered plan dearer (`fired_line`, `stages.py:204-211`);
- the cell's `peacockdb_cost` equals stage O's `optimized` one, as each opt cost equals stage F's
  today.

O's survivors (9,997 and 97,414 bytes) and costs (90,092 and 157,943 bytes) are compiled in, in a
new `test_support/stage_o.rs`. The `stage_f!` macro takes the stage's directory as its first
argument (`test_support/stage_f.rs:16-33`). `test_support/mod.rs` declares `mod stage_f;` with
`#[macro_use]`, before `mod stage_o;`, as `src/tests/gpu_tests/mod.rs:4` declares `coverage`.
`facts_of_section` takes whether it keeps `estimated=` (`:171-207`). The O module reuses
`section_of`, `in_log_order` and `fired_of`, which become `pub(crate)` (`:154`, `:209`, `:233`).

The detail file records the verdicts per bench and mode beside the prototype's (derived:
`stages.decided` at the five modes):

| bench | modes | clusters | reordered | kept | walled | guard prices dearer | budget order |
|---|---|---|---|---|---|---|---|
| tpch | all five | 33 | 16 | 16 | 1 (q5) | none | none |
| tpcds | `tp1-single` | 221 | 127 | 94 | 0 | q54 | q64 `MJ2`, `MJ4` |
| tpcds | `tp1-rowgroup` | 221 | 131 | 90 | 0 | q54 | the same |
| tpcds | `tp4-single`, `tp4-sized` | 221 | 134 | 87 | 0 | q52, q54 | the same |
| tpcds | `tp4-rowgroup` | 221 | 137 | 84 | 0 | q52, q54 | the same |
| pbench | `tp1-*` | 34 | 0 | 33 | 1 | none | none |
| pbench | `tp4-*` | 33 | 0 | 32 | 1 | none | none |

`tp1-single` is judged by the parity with stage O. The other four modes are recorded, not judged:
their parity is stage OF's, `order-on`'s. pbench's wall is `not-in-correlated`'s `MJ1`,
`walled fact(f_k, f_qty)`. The engine's pbench counts hold one cluster fewer per mode, since
`float64-key-join` has no CPU cell (`clusters.md`, "Signoff").

### The device

A new order over GpuNodes has never run on the device (design section 3.1). A new module,
`src/tests/gpu_tests/order_cases.rs`, holds one case per query and mode, as `filters_cases.rs` does
(`src/tests/gpu_tests/filters_cases.rs:32-62`). Each plans its query at sf1 with `ORDER_ALONE`, the
exact sidecar and the samples. It runs the query on the device and on the CPU. Three checks:
- the two run texts are equal, byte for byte;
- the two decision logs are equal, byte for byte;
- the device's answer is the written plan's, by the answer rule.

The tpch queries are those stage O reorders. They are q2, q7, q8, q9, q10, q11, q14, q15, q17, q18
and q21, and `anti-join-reorder`, `left-join-reorder` and `semi-join-reorder`. tpcds adds q17,
q23, q64 and q85. They bring eight relations, one-row relations, the budget order and asked sets.
Each runs at `tp1-single` and at `tp4-sized`, which shuffles and sizes again: 36 cases.

The cases run in `gpu-tests` by a dispatch of the pipeline on the final commit. A red case is a
defect of this task and is fixed here. The detail file records the run and the cases' time beside
the job's. Only where no device is available does the run move to `order-on`, and the detail file
says so.

### Invariance and counts

With `order` off, every golden stays the same: the written goldens, the 45 opt goldens, the plans,
answers and benchmark trees. The table gives each group of tests and its number of cases.

| group | where | new | changed |
|---|---|--:|--:|
| the order, ported | `optimizer/order/tests/` | 45 | 0 |
| the order, the engine's own | `optimizer/order/tests/` | 15 | 0 |
| the finder and step 3 | `optimizer/cluster/tests/` | 5 | 0 |
| the planner | `planner/tests/optimized.rs` | 4 | 1 |
| the optimizer's toy | `optimizer/tests/mod.rs` | 0 | 1 |
| the conflicts | `optimizer/order/tests/conflicts.rs` | 3 | 0 |
| the shapes' answers | `optimizer/order/tests/shapes.rs` | 8 | 0 |
| the dark run's comparator | `test_support/stage_o/tests.rs`, `test_support/corpus/tests.rs` | 5 | 0 |
| parity with stage O, HyperLogLog | `tests/test_estimate_parity/order.rs` | 6 | 0 |
| the device | `src/tests/gpu_tests/order_cases.rs` | 36 | 0 |

The comparator's five cases, the first three in `stage_o/tests.rs` and the last two in
`corpus/tests.rs`:
- an `estimated=` one off is red;
- a `reordered=` count that differs is red;
- a cost one byte off stage O's is red;
- a run with `ORDER_ALONE` logs `build` and `scan` facts and `fired filters=0 pruned=0`;
- `dark::line` names a pinned cluster whose fact has fields past `lacks=`, and no cluster with
  `lacks=-`.

That is 85 new cases in `--lib` under `rust-only`, 6 in `test_estimate_parity` and 36 in
`--lib -- gpu_tests::`. The cpu block becomes 5489: `--lib` 1787 and `test_estimate_parity` 38.
The gpu block becomes 3565, `gpu_tests::` 820 of them. Rust becomes 9230, and the total 11701.

## Later tasks

`order-on` (row 13) takes, beside its outline's items:
- the device cases, where no device was available here;
- the text at `tp4-sized`. The prototype keeps the written plan's batches at every mode
  (`EM/optimizer/pipeline.py:42`), so a loader that the engine sizes again differs from stage OF's.
  `order-on` measures and names those differences;
- the null-key filter of a new join at four lanes, `wired_join`'s against the prototype's, in the
  OF parity;
- one null-key test from three: `filters`' (`optimizer/filters/candidates.rs`), the finder's, and
  `can_be_null`, which the order reaches through `wired_join`;
- one loader-ordinal function from three: `filters`' `LoaderOrdinals::written`, the finder's, and
  the carried ordinals;
- the end-to-end, join-fixture and whole-plan suites with `order` on (design section 5.1,
  "Answers");
- the sf40 plans held to the planning bounds, and the refused written plans that fit ordered at
  sf40 listed;
- the floor on reordered clusters, read from the `cluster` facts' verdicts.

## Scope

- `peacockdb-core/Cargo.toml` and `Cargo.lock`: the path dependency on `peacockdb-dphyp`.
- `peacockdb-dphyp/Cargo.toml`: the comment "the rlib is there for a Rust caller, which nothing is
  yet" (`:6-7`) names its caller. No other line of the crate changes.
- `peacockdb-core/src/optimizer/order/` (new subcomponent): numbering, set estimates and costs, the
  DPhyp call, orientation and batch counts. Also disassembly, the rebuild and its carried
  ordinals, the guard, the planning counts and bounds, and `build_rows`. Under the sibling wall it
  reads the cluster types and the finder through `optimizer/mod.rs`
  (`cost-report/tests/test_source_formatting/walls.rs:24`).
- `peacockdb-core/src/optimizer/mod.rs`:
  - `optimize` takes `lanes` and returns `Option<Ordered>`. Its doc comment ("No switch changes the
    tree yet", `:35-38`) and the module doc (`:1-12`) change;
  - `Ordered`, `build_rows`, `BuildRows`, `Verdict`, `Chosen`, `Cluster::verdict`,
    `PlanningCounts`;
  - `Cluster` gains `hash_read_above`, `asked` and `chosen`;
  - `Fact::build` takes `estimated: Option<u64>`; `Fact::cluster` writes the new fields;
    `Fact::guard`, `Fact::budget` and `Fact::refused` are new;
  - `InFlight::builds_only` and `InFlight::with_estimates`;
  - the order's entry, `Clusters::order`, and the facade it reads: step 3 as
    `Cluster::asked_by`, `joining` and `Clusters::ordered_text`.
- `peacockdb-core/src/optimizer/tests/mod.rs`: `Ordered::planted`, a test-only inherent method.
- The attributes that go, each now with a caller:
  - `allow(dead_code)` on `Fact::asked` (`optimizer/mod.rs:269`), `Edge` (`:118`), `Residual`
    (`:136`) and `Lack` (`:153`);
  - on `Cluster` (`:70`) the attribute narrows to `nullable_keys`, which `order-on`'s merge reads;
  - "callers: `join-order`" on `equi_join`, `typed`, `shaped`, `record_asks` and `asks`
    (`:520`, `:533`, `:547`, `:581`, `:588`);
  - the `cfg_attr` "caller: the parity renderer" on `row_width` and `join_bytes` (`:554`, `:562`);
  - `allow(dead_code)` on `joining` (`optimizer/cluster/conflicts.rs:106`).
- The attributes that stay: `estimates`, `key_ndv` and `resolution` get no caller outside tests
  (`optimizer/mod.rs:513`, `:569`, `:575`). Each becomes `cfg_attr(not(test), allow(dead_code))`,
  its comment naming the estimator's tests. `Clusters::condition` and `Clusters::text` keep the
  parity renderer as their caller (`:168`, `:175`).
- `peacockdb-core/src/optimizer/cluster/`:
  - `hash_read_above` in the finder (`assembly.rs`);
  - step 3 and the asked sets in `rule_r.rs`. Its `record` goes, and its module doc (`:1-2`)
    changes. `cluster/mod.rs`'s `record` (`:40-45`) goes with it;
  - the O block in `text.rs`, whose module doc (`:1-3`) changes.
- `peacockdb-core/src/optimizer/log.rs`: the new facts and fields, `word()` in `asked`, and the
  newline in `word()`.
- `peacockdb-core/src/optimizer/filters/in_flight.rs`: the observer with no candidate, and
  `estimated=` on the `build` fact.
- `peacockdb-core/src/plan/wiring.rs`, `plan/mod.rs`: `wired_join_as`, `mirrored`, and the comment
  of `JoinWiring::swapped`.
- `peacockdb-core/src/planner/`: `optimize`'s lanes in `plan_optimized`; its fourth item; the
  closure's return type in `plan_with` and `pipeline::plan`; the steps of "Sizes and the budget" in
  `pipeline.rs`; `estimate_unrefused` in `mod.rs` and `memory_estimation.rs`.
- `peacockdb-core/src/test_support/`:
  - `corpus_runs.rs` (new), the run functions moved from `corpus.rs`, with `in_flight_of`'s one
    choice and `run_switched`'s observer parameter;
  - the callers that name `corpus_runs`: `corpus_gpu.rs`, `mod.rs:1451` and `corpus/tests.rs`;
  - `corpus.rs`: the ordinals from `plan_variant_at`; `BuildRows` and the O checks in
    `cpu_variant_case`;
  - `corpus/dark.rs`: `line` reads `lacks` by its key and prints the `guard` and `budget` facts;
  - `corpus_gpu.rs`: the statistics and the observer in `run_on_the_device` where `order` is on;
  - `stage_f.rs`: the macro's stage argument, `facts_of_section`'s parameter, and three functions
    made `pub(crate)`; `#[macro_use]` on its declaration in `mod.rs`;
  - `stage_o.rs` (new): O's survivors and costs, and their comparator;
  - `estimates/ordered.rs` (new) and `EstimatedTree`'s two fields; `ORDER_ALONE` in `mod.rs`.
- Tests: those of "Tests", "Tests that change", and `tests/test_estimate_parity.rs`'s module doc
  (`:1-7`).
- `llm-wiki/build-test.md`:
  - the counts of "Invariance and counts", in the header (`:7`) and the block lines (`:28`,
    `:1391`);
  - the rows "Planning with the optimizer" (`:451`), "Join clusters" (`:512`), "The estimate's
    parity" (`:176`) and "DPhyp join enumeration" (`:1651`);
  - new rows for `optimizer::order`, `order_cases` and `test_support::stage_o::tests`, the last
    beside "Parity with stage F" (`:1140`);
  - "Corpus helper" (`:1083`) gains its two cases;
  - "Opt cells": "Only `order` reads them, and the opt cells keep it off" (`:2139`) becomes
    true of `order` reading them while planning;
  - "A dark run" (`:2162-2171`) gains the O checks with `order` alone, the verdicts and the
    `guard` and `budget` facts on the `dark …` line;
  - "Time" (`:2172-2176`) gains the device cases' minutes.
- `llm-wiki/architecture.md`, the sentences this makes false and no more:
  - "No switch changes the tree yet. `order` finds the join clusters and records …" (`:90-91`);
  - "In the budgeted arm a tree it returns is sized for itself …" (`:85-89`). It gains the
    unrefused sizing with `order` on, and the budget over the guard;
  - "Nothing plans by it yet: its callers are `order`'s rule R, the parity …" (`:104-105`);
  - "A corpus cell passes one only when its knobs turn `filters` on" (`:1029`): `order` alone
    passes the observer with no candidate.
- `llm-wiki/tasks/optimizer-port-design.md`, where the facts differ from it:
  - 3.1, "Sizes" (`:150-152`): the clause on the 18 of 868 loaders goes. In its place: the
    prototype keeps the written batches at every mode. So at `tp4-sized` a loader the engine sizes
    again differs from stage OF's, and `order-on` names it;
  - 3.2, "A refused written plan" (`:170-174`): no sf1 plan is refused for the budget, and a
    planted budget tests the gain. The budget wins over the guard, a named difference from the
    prototype. The written tree is priced too, to list the gain;
  - 3.4 (`:229-234`): the log carries every fact parity compares but the per-node figures and
    default marks. The parity renderer draws those from the estimator. With `order` on and
    `filters` off, the observer writes the `build` and `scan` facts;
  - 3.4, "Determinism" (`:240-243`): orientation's batch count reads a side's unrounded rows, and
    the product it compares is rounded;
  - 3.5, "Exact and estimated" (`:268-271`): "on 2 tpcds queries" becomes "on 3 tpcds queries, q17,
    q25 and q29";
  - 3.5, rule 3 (`:291-292`): "at an exact `>=`, `o_orderkey` misses and q7 is walled, 23.7 % of
    tpch's priced saving" goes. In its place: `analyze` clamps `o_orderkey` to its rows, so q7 is
    ordered at 0.98 and at 1.0. A planted set tests the slack;
  - 3.5, rule 7 (`:299-300`): "it misses q20" becomes "without condition 1 it misses q20";
  - 4.3 (`:391-394`): condition 1 is chosen and lives in `estimator`. Condition 3 is not built.
    Stages O and OF apply condition 1;
  - 5.1, "Named differences" (`:423-424`): "such as the 9 queries whose sizes differ" becomes
    "such as a loader sized again at `tp4-sized`";
  - 5.1 (`:434-435`): where no device is available, `join-order`'s device run moves to `order-on`;
  - 6 (`:525-527`): the units of the three counts. The footer and estimator bounds are ten times
    the sf1 maximum, and the pairs keep 10,000;
  - 9, row 12 (`:589`): it loses "q20's condition 3 unless 1 is chosen", and it needs 7 and 11. Row
    2b (`:578`) reads "q20's condition 1". Row 13 (`:590`) takes the merges from three;
  - 9 (`:601`): "Lines 4–5, 8–12 and 14 are independent of each other until 6, 13, 15 and 16".
    The sentence leaves 12 out, which needs 7;
  - 12 (`:654-672`): a new row, `optimizer::order`, owner 12, read by 13–16. It holds the DPhyp
    call, orientation, disassembly, the guard and the carried ordinals;
  - 12, the other rows: the cluster types gain `hash_read_above`, the asked sets and the chosen
    tree. The wiring row gains `wired_join_as` and `mirrored`. The `InFlight` row gains
    `estimated=` and `InFlight::builds_only`. `peacockdb_dphyp::solve`'s row names
    `peacockdb-core` as a reader.
- `llm-wiki/tasks/join-order.md`: this spec replaces the outline, whose lines `:24`, `:61` and
  `:66` named condition 3 and `:60` the 18 of 868.
- `llm-wiki/tasks/tasks.md`, row 12 (`:164-170`): condition 3 goes, and it needs 7 and 11. Row 13
  (`:172-177`): the merges are from three.
- `llm-wiki/tasks/order-on.md`:
  - the items of "Later tasks", as "From `join-order` (12): …";
  - "q20's condition (1 or 3)" (`:41`) becomes condition 1;
  - the two merges "from two" (`:44-46`) become "from three";
  - "2 tpcds queries by the prototype's figures" (`:63-64`) becomes q17, q25 and q29.
- `llm-wiki/tasks/join-order-detail.md` (new): the dark run's counts and verdicts, and the device
  run. It also holds the times of the conflict, shape and device cases and of the dark run.
- `llm-wiki/artifacts/join-order/budget.md` (new): the planning counts per bench and mode, and the
  bounds.
- Component API:
  - in `optimizer`: `optimize`'s parameter and return type, `Ordered`, `build_rows` and
    `BuildRows`, the new `Cluster` fields and types, `InFlight::builds_only` and
    `InFlight::with_estimates`, the new facts and `Fact::build`'s parameter. Also the facade:
    `Clusters::order` with `seed` and `counts`, `PlanningCounts`, `Cluster::asked_by`,
    `Clusters::ordered_text` and `joining`;
  - in `planner`: `plan_optimized`'s fourth item, the seam's closure type and `estimate_unrefused`;
  - in `plan`: `wired_join_as` and `mirrored`;
  - the decision log's text gains fields and kinds. No `SURFACE` row, trait signature, ABI symbol
    or wire field changes.

## Constraints

- Nothing is on. `OptimizerKnobs::default()`, the CLI and the `opt` variant keep `order` off.
- Every golden stays byte for byte: written and opt goldens, plans, answers, benchmark trees and the
  reference. With `order` off the pipeline runs as today.
- `peacockdb-dphyp` keeps its code and its C ABI, which the prototype loads.
- The optimizer never panics. Every error before the main run falls back to the written tree,
  logged.
- No file passes 1000 lines, `mod.rs` and `common.rs` aside.
- The device cases run on the final commit. `done` waits for them to be green, unless no device is
  available.

## Done when

- The ported, engine, finder, planner, conflict and shape cases are green, and the tests that
  change are green as "Tests that change" states them.
- `test_estimate_parity` is green with the O text and the HyperLogLog cases, and each difference
  from stage O is fixed.
- The dark run with `order` is green at five modes, with no fallback. At `tp1-single` its runs equal
  stage O's survivors, `fired` counts and costs, in tpch and tpcds.
- The detail file has the dark run's verdicts beside the prototype's. It has the times of the
  conflict, shape and device cases and of the dark run.
- `llm-wiki/artifacts/join-order/budget.md` has the planning counts and the bounds.
- Every golden stays the same. The pipeline's CPU jobs are green on the final commit.
- A `gpu-tests` dispatch on the final commit is green with the 36 device cases, and the detail
  file records it. Only where no device is available does the detail file record the run's move to
  `order-on` instead.

## Glossary

- **asked sets**: see "Step 3 of rule R and the asked sets".
- **budget order**, **C_out**, **chosen tree**, **dark run**, **fallback**, **load**, **loader
  ordinal**, **mode's lanes**, **O text**, `ORDER_ALONE`, **seed tree**, **set**, **stage O**,
  **stage OF**: see "Words".
- **carried ordinals**: see "The rebuilt tree".
- **estimator calls**, **footer reads**, **pairs**: see "The planning budget".
- **verdict**: see "Verdicts".

Solved under its constraints. Every golden stays the same. At `tp1-single` the ordered plans equal
stage O on tpch and tpcds. The pipeline is green with `gpu-tests` and the 36 device cases.
Departures, each in `join-order-detail.md`, none of them a shortcut or bandaid:
- `plan_text/node_text.rs` names a join's projection by its joined schema, so the O text equals
  stage O's.
- A residual reads its columns in the order of its expression, as the prototype does.
- `estimate/joins.rs` estimates a join on no key, which a one-row edge alone makes.
- The finder and the order read one preorder index, `optimizer::indexed`.
- `--lib` gains 98 cases, not 85. The toy's C_out is 163, not 160.
