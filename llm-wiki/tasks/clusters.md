# The engine finds the join clusters of the written plan, as stage F records them

Kind: production

Before a join order can change, the optimizer cuts the written tree into **clusters**. A cluster is a
maximal tree of joins whose order may move (`optimizer-port-design.md`, sections 3.1 and 4.4).
`clusters` ports the prototype's cluster finder, its conflict detection and steps 1 and 2 of rule R
to GpuNodes (sections 3.5 and 8). It also adds `unwire`, the inverse of a join's wiring, and a check
of it over every hash join (section 3.1). No order changes, and every tree that plans or runs is the
written tree.

The reason is `join-order` (design section 9, row 12), which enumerates each cluster with DPhyp.
Different relations, edges or walls would give the engine and the prototype different problems. So
the cluster text is held to the reference first.

`EM/` is `scripts/exec_model/`, and `REF/` is `EM/testdata/reference/`.

## The base

`clusters` stands on the merge of `estimator` (`44f09ea4`) and `wiring-split` (`b8c39305`), merge
base `254d7652`. Paths and lines below are on that merge. The merge has five conflicting hunks in
three files (derived: `git merge-tree` of the three commits). The table gives each hunk and its
resolution.

| file | hunk | resolution |
|---|---|---|
| `peacockdb-core/src/lib.rs` | the header comment | "Nine components", `estimator`'s text with `wiring-split`'s clause "and how a tree is wired over them". The count includes `test_support`, as both parents count |
| `peacockdb-core/src/planner/mod.rs` | the `use` lines | `wiring-split`'s `plan` import and `estimator`'s `stats` import |
| `peacockdb-core/src/planner/mod.rs` | the `partition` relay beside `estimator`'s new `footer_null_counts` | `footer_null_counts` stays; the relay goes, as `partition` is `plan`'s (`plan/mod.rs:1045`) |
| `llm-wiki/build-test.md` | the grand total | 11256: Rust 8800, C++ 286, Python 2170 |
| `llm-wiki/build-test.md` | the cpu block's header | 5131: `--lib` 1452, `test_cpu_corpus` 3574, `test_estimate_parity` 29, `test_corpus_goldens` 68, `test_cost_model` 3, `cli` 5 |

Both counts are derived from the N columns (`build-test.md:7`). Rust 8800 is the base's sum 8618,
plus 156 from `estimator` and 26 from `wiring-split`. The base's header said 8503, which
`wiring-split` corrected (`llm-wiki/tasks/wiring-split-detail.md:87-93`).

## Words

- A **load** is a `GpuLoadParquet` node.
- The **loader ordinal** of a load is its place, from 0, among the loads of the written tree in
  preorder, children left to right. `<mode>.plans.txt` prints the loads in this order
  (`plan_text/dag_walk.rs:45-70`; `numbered`, `EM/optimizer/multijoin.py:245-258`).
- **Wiring** is the set of nodes that the planner puts around a join's sides and a shuffle:
  `GpuCoalesceAllBatches`, `GpuMergePartitions`, `GpuEmitPartitions` and the null-key filter.
- The **null-key filter** of a join side is the `GpuFilter` directly below the side's
  `GpuEmitPartitions` that drops NULL keys (#137; `drop_null_keys_below_shuffle`,
  `plan/wiring.rs:86-127`).
- **Stage F** is the prototype's written plan with filters in flight and no order rule
  (`EM/optimizer/stages.py:42-43`, `:86-93`). Its `.ordered.txt` records each cluster as the plan has
  it (`EM/optimizer/rule_r.py:149-150`). **Stages O, OF and OPF** order the clusters.
- An **opt cell** is a corpus case under the `opt` variant, every switch off.
- The **dark run** is the CPU corpus run with `PCK_OPT_KNOBS` set (`test_support/corpus.rs:606-628`).
  It writes no golden.

## Clusters

### Admission and walls

A cluster takes in a join that is **admitted**. That is a `GpuHashJoin` of type `Inner`, `Left`,
`Right`, `Full`, `LeftSemi`, `RightSemi`, `LeftAnti` or `RightAnti` (`MIRRORED`,
`EM/optimizer/conflicts.py:18-21`; `is_reorderable`, `multijoin.py:176-185`). A cross join with a side
that yields at most one row is admitted too (see "One-row cross joins").

The admission is a positive list of these eight types. Nothing in it matches `JoinType`
exhaustively. So a type that a DataFusion upgrade adds, such as #241's `RightMark`, is a wall with no
code change. The prototype refuses such a plan (`EM/plans/engine_ir.py:315-320`). The engine departs
from it, as design section 8 asks.

A **wall** is a join that a cluster does not take in. The wall and all below it are one relation of
the cluster above. These joins are walls:
- a `GpuHashJoin` of any other type, today `LeftMark`;
- a `GpuNestedLoopJoin`, as #321 keeps it;
- a `GpuCrossJoin` with no side that yields at most one row;
- a one-row cross join in a cluster with a non-inner join, or whose one-row relation a key or a
  residual reads (`assemble`, `multijoin.py:281-296`).

A **relation** of a cluster roots a subtree that the cluster does not enter. Below an admitted join,
a relation is the first node that is not an admitted join, not wiring and not a **picking project**.
A picking project only picks columns (`_collect`, `multijoin.py:335-354`). So a load, a filter, a computing
project, an aggregate, a union, a limit, a `GpuEmpty` and a wall each root a relation.

A cluster holds at least one `GpuHashJoin`. Its **cluster root** is its topmost join. The finder
walks the tree from its root and assembles a cluster at each admitted join. It searches that
cluster's relations before the rest of the tree (`clusters`, `multijoin.py:188-201`). So a cluster
inside a relation, under an aggregate, is found on its own.

The finder needs no statistics. A mask of relations is a `u64`, and a cluster of more than 64
relations is an error. The corpus's largest holds 18 (derived: `REF/tpcds/F/tp1-single.ordered.txt`).

### Numbers and names

- The **cluster id** is `MJ<n>`, n from 1 in the order the finder finds the clusters (`named`,
  `multijoin.py:230-242`). In every corpus plan this is the preorder of the cluster roots (derived:
  the prototype's finder over `testdata/goldens/<bench>.sf1/<mode>.plans.txt`).
- The **relation order** is the order of collection: depth first, the build side first.
- The **relation ordinal** is the lowest loader ordinal under the relation, or `-` where it holds no
  load (`loader_ordinal`, `multijoin.py:261-263`). Each ordinal but `-` is distinct within a cluster.
- An ordinal does not identify a cluster. In `REF/tpcds/F/tp1-single.ordered.txt`, 24 groups of
  clusters share their lowest ordinal, tpcds q38's `MJ1` and `MJ2` among them (derived).

The **relation name** is the prototype's (`relation_name`, `EM/optimizer/names.py:62-110`). It reads
down through filters, projects, wiring, merges and sorts (`_THROUGH`, `:26-27`). If it passes a
filter other than the null-key filter, the name ends in ` (f)`, once (`:87-93`). A joined name then
reads `(<name>) (f)`. Below that, the name is:
- a load's table, or the id of a node in a cluster;
- for an aggregate, `agg(<what it reads>)`, read through every aggregate below (`in_aggregate`, `:87`);
- for a join outside every cluster, the build in brackets and a joined probe in parentheses. A
  `Left`, `Semi` or `Anti` join reads `[<build>] <word> <probe>`. A `Right…` join reads
  `<probe> <word> [<build>]`, its word the mirrored one. A cross join's word is `cross join`
  (`_SQL`, `joined`, `:31-55`);
- for a `GpuUnion` or `GpuInterleave`, `union(<branches>)`;
- for any other node, its kind in lowercase without `Gpu`, children in parentheses: `limit(part)`,
  `empty()`.

### Edges and conflicts

An **edge** is a predicate between two sets of relations, given as two masks. In a cluster of inner
joins, a join gives one edge per pair of relations that its keys join. Its residual gives one more
(`_edges`, `multijoin.py:408-423`). The one-row edges come last (`_one_row_edges`, `:329-333`). A
join's edges follow those of its two sides.

In a cluster with a non-inner join, each join gives one edge with all its keys and its residual. Its
masks are the join's **TES** (total eligibility set) from conflict detection (`eligibility`,
`EM/optimizer/conflicts.py:44-62`). The edge is in **logical** order: `logical` (`:25-27`) maps a
`Right…` type to its `Left…` mirror. The edge's left side is then the plan's probe, and each key
pair is reversed (`_operator`, `multijoin.py:439-456`).

A join is **strong** when it has no residual and is not NULL-equal. `logical`, `_assoc`, `_l_asscom`,
`_r_asscom` and `joining` (`conflicts.py:25-104`) are ported as they are.

### One-row cross joins

A node yields **at most one row** when one of these holds (`at_most_one_row`, `multijoin.py:97-111`):
- it is on one lane and one batch, and is a final aggregate with no group key;
- it is on one lane and one batch, with a `fetch` of 0 or 1. `GpuSort`,
  `GpuAccumulateBatchesAndSort` and `GpuMergeSortedPartitions` carry `fetch`; `GpuLimit` carries it in
  its `interval`;
- it is a `GpuEmpty`;
- it is a filter, project, cross join or wiring node whose children all yield at most one row.

An admitted cross join adds each side that yields at most one row as a **one-row relation**. It
collects any other side as a hash join's side (`_crossed`, `multijoin.py:365-372`; #320). tpcds q23's
`MJ3` and `MJ7` hold one (derived, as above).

### The lift

The **lift** maps an output column of a node in a cluster to a relation and a column of its root
(`lift`, `multijoin.py:391-406`). It passes wiring at the same position and a picking project to its
input column. Through an admitted join it passes the projection into the side that emits the column
(`emitted_sides`, `plan/mod.rs:1689`). The cluster's output columns are lifted at assembly, and so
are each key and each residual column.

## The cluster types

`join-order` reads these types (design section 12). They are declared in `optimizer/mod.rs`, since
`no_subcomponent_reaches_a_sibling` (`cost-report/tests/test_source_formatting/walls.rs:24`) keeps
`optimizer::order` from naming `optimizer::cluster::…`. The fields follow `multijoin.py:30-94`, less
`hash_read_above`, which is `join-order`'s. Each node is named by its preorder index, as
`Estimator::at` reads it (`optimizer/mod.rs:265-272`).

```rust
pub(crate) struct Clusters { pub(crate) clusters: Vec<Cluster> } // in id order
pub(crate) struct Cluster {
    pub(crate) id: usize,                     // n of MJ<n>
    pub(crate) root: usize,                   // the cluster root's preorder index
    pub(crate) joins: Vec<usize>,             // its joins, cross joins included
    pub(crate) relations: Vec<Relation>,      // in relation order
    pub(crate) edges: Vec<Edge>,
    pub(crate) output: Vec<RelColumn>,        // each output column of the root, lifted
    pub(crate) nullable_keys: BTreeSet<RelColumn>, // what a null-key filter it read through tested
    pub(crate) one_row_relations: u64,        // the mask of its one-row relations
    pub(crate) written: Tree,                 // the order the plan has
    pub(crate) lack: Option<Lack>,            // rule R's first lack; `Some` pins the cluster
    pub(crate) condition: Option<bool>,       // with samples: whether the condition fired
}
pub(crate) struct Relation { pub(crate) root: usize, pub(crate) ordinal: Option<usize>, pub(crate) name: String }
pub(crate) struct RelColumn { pub(crate) relation: usize, pub(crate) ordinal: u32 }
pub(crate) struct Edge {
    pub(crate) left: u64, pub(crate) right: u64,       // masks; `left` is the logical left
    pub(crate) keys: Vec<(RelColumn, RelColumn)>,      // the left column first
    pub(crate) null_equals_null: bool,
    pub(crate) residual: Option<Residual>,
    pub(crate) kind: JoinType,                         // the logical type
    pub(crate) builds_left: bool,                      // the plan built the logical left
}
pub(crate) struct Residual { pub(crate) filter: Expr, pub(crate) columns: Vec<(RelColumn, JoinSide)> }
pub(crate) enum Tree {
    Relation(usize),                          // the index in `relations`; the text prints its ordinal
    Join(Box<Tree>, Box<Tree>),               // build first
}
pub(crate) enum Lack { Column { table: String, column: String }, Set { table: String, columns: Vec<String> } }
```

A residual keeps the join's `filter` expression unchanged. Its `columns` parallel the join's
`filter_columns`: each entry is the relation column that the filter's column lifts to, and its plan
side.

## Rule R

Rule R decides which clusters keep the written order (design section 3.5). A cluster is **pinned**
when a statistic that its order needs is lacking. A pinned cluster keeps its order and orientation
whole, and nothing else changes. Rule R is a pass over an `Estimator`.

The search for the first lack stops at the first it finds (`_lack`, `EM/optimizer/rule_r.py:175-190`):
1. each key column of each edge, in edge order, the left column of each pair first, on the estimate
   of its relation root (`Column.lacking`, `optimizer/mod.rs:181-193`). A residual's columns are not
   read;
2. each column that a `GpuFilter` predicate names, in ascending ordinal, on the estimate of the
   filter's input. Filters are taken in relation order, then in preorder within the relation, nested
   clusters and aggregates included;
3. the first set whose NDV is unknown (rule 3), which is `join-order`'s.

Step 2 takes every column that a predicate names, as the prototype does (`rule_r.py:183-189`). A
`LIKE`, two-column or computed predicate over a lacking column pins the cluster. Design section 3.5's
measured figures come from this reading. So rule 6's "and is not a lack" is corrected to say so.

A lack is a base column that a scan reads and the catalog holds no NDV for, named `<table>.<column>`.
An aggregate's or a union's column is no base column and needs nothing
(`optimizer/estimate/nodes.rs:350-405`).

The reference pins one cluster: tpch q5's `MJ1`, on the set `lineitem(l_orderkey, l_suppkey)`, in
11 blocks of stages O, OF and OPF (derived: `grep walled` over `REF/*/*/*.ordered.txt`). That is step
3. So steps 1 and 2 are tested on crafted lacks.

**The condition.** With samples, a cluster's condition **fired** when any relation root's default
marks (`Estimate.marks`) differ between the estimates with and without samples. Otherwise it
**held** (`rule_r.py:138-140`, `:157-159`). This is condition 1, which design section 4.3 places
outside `join-order`. Per mode file, stage F gives tpch 5 fired and 28 held, and tpcds 1 fired and 220
held (derived: `grep -c` over `REF/<bench>/F/*.ordered.txt`).

## The cluster text

The **cluster text** of a plan has one block per cluster, in id order, in stage F's grammar
(`render_ordered`, `EM/optimizer/stages.py:216-237`):

```
cluster MJ<n> written
  relation <ordinal|-> <name>
  condition <sampled|-> <fired|held|->
  order <tree>
```

There is one `relation` line per relation, in relation order. Without samples the condition line is
`condition - -`. `<tree>` is the written order over relation ordinals: an ordinal, or
`(<build tree> <probe tree>)` (`baseline`, `EM/optimizer/disassembly.py:29-41`). Each line is
byte-identical to stage F's, spaces included: `relation 3 agg(MJ2) (f)`. Stage F's `asked` line is
`join-order`'s. The verdict is `written`; `walled <lack>` is the word that stages O, OF and OPF print
for a pinned cluster.

**Where it is printed.** The cluster text is a text of its own, not a block of the decision log.
`Clusters::text` renders it. The parity target reads it, and no golden holds it. Two reasons decide
this:
- A log value holds no space and no `=` (`is_value`, `optimizer/log.rs:157-158`), and the names hold
  spaces. An escape would give each name a second spelling that only a parser reads.
- A name does not identify a relation: tpcds reads `date_dim` more than once in a query. The log
  names relations by loader ordinal (design section 3.1, "Scan identity").

## The decision log line

With `order` on, `optimize` records one fact per cluster:

`cluster id=MJ<n> relations=<ordinals> lacks=<lack|->`

`relations` lists the relation ordinals in relation order, comma-separated. `lacks` is a pinned
cluster's first lack: `<table>.<column>`, or for a set `<table>(<c1>,<c2>)` with no space. A space
or `=` in a name is written `_`; no corpus name holds one. The log sorts facts by line (`order_key`,
`log.rs:93-100`), so `MJ10` precedes `MJ2`. tpch q2 logs these lines (read: section q2 of
`REF/tpch/F/tp1-single.ordered.txt`):

```
rules=order
cluster id=MJ1 relations=0,1,2,3,4,5 lacks=-
cluster id=MJ2 relations=5,6,7,8 lacks=-
```

`Fact::asked` has no caller outside tests (`optimizer/log.rs:42-45`). Its key changes here to the
cluster id: `asked cluster=MJ<n> table=<t> columns=<a>,<b>`. A lowest ordinal is ambiguous (see
"Numbers and names").

## Where it runs

`optimize(written, knobs, statistics: Option<PlanStatistics<'_>>, log)` takes the statistics.
`plan_optimized` passes them in a closure, so `plan_with` and `pipeline::plan` keep their bounds
(`planner/mod.rs:140-148`, `planner/pipeline.rs:22-34`).
- With `order` off, `optimize` reads nothing and records nothing. So every opt golden stays equal to
  its written one (design sections 5.1, "Invariance", and 5.2).
- With `order` on, it finds the clusters, builds the estimator, applies rule R and records the facts.
  It returns `Ok(None)`, so the written tree plans.
- With `order` on and no statistics, it returns `PlanError::Invalid`, logged as
  `fallback error=Invalid` (design section 3.2).

The opt cells keep `order` off. The device opt cells pass no statistics
(`test_support/corpus_gpu.rs:56`, `:203`) and need none.

The dark run with `PCK_OPT_KNOBS=order` holds each cell to the written answer, the bytes bar and the
log header (`corpus.rs:630-660`). A new check makes a log with a `fallback` fact red, as design
section 3.2 asks. Each cell also writes a line to standard error: dataset, mode, query, its `cluster`
facts and its pinned clusters. Both are in a new child module, `test_support/corpus/dark.rs`, since
`corpus.rs` has 963 of the 1000 lines a file may have.

## Unwire

**`unwire`** is the inverse of `wired_join` (`plan/wiring.rs:333-402`) and of the `shuffled` below a
side (`:38-45`). It is in `plan/wiring.rs`, with a delegate in `plan/mod.rs`. It rests on their rules:
which merge is whose, and which filter #137 makes.

```rust
pub(crate) fn unwire(join: &GpuHashJoin) -> Unwired<'_>
pub(crate) struct Unwired<'a> {
    pub(crate) sides: [&'a dyn GpuNode; 2],      // build first, each bare
    pub(crate) taken: [usize; 2],                // the nodes taken off each side
    pub(crate) fields: JoinWiring,               // the join's own fields
    pub(crate) coalesced: bool,                  // the build's coalesce came off
    pub(crate) merged: [bool; 2],                // the join's merge came off this side
    pub(crate) null_keys: [Vec<u32>; 2],         // the null-key filter's key ordinals
    pub(crate) shuffles: [Option<Shuffle>; 2],
}
pub(crate) struct Shuffle { pub(crate) keys: Vec<u32>, pub(crate) lanes: usize, pub(crate) coalesced: bool, pub(crate) merged: bool }
```

The finder computes a bare side's preorder index from `taken`, since each node taken off has one
child. No node is compared by pointer.

`unwire` takes a node off only where its function would make it again from what lies below. It goes
down each side in the order the tree has them:
1. the build's `GpuCoalesceAllBatches`, where its input is not one batch per lane;
2. each side's `GpuMergePartitions` over more than one lane, where the sides below the merges are not
   co-partitioned (`merged`, `co_partitioned`, `wiring.rs:49-81`). One side can carry a merge and
   the other none;
3. the `GpuEmitPartitions`;
4. the null-key filter, where it passes the exact test below;
5. `shuffled`'s `GpuCoalesceAllBatches`, where it sits over a merge whose input is one batch per lane;
6. `shuffled`'s `GpuMergePartitions`, where its input has more than one lane.

**The exact test.** A `GpuFilter` below a side's emit is the null-key filter when all of these hold:
- the join is not NULL-equal, and `null_key_droppable` names the side (`wiring.rs:375-385`);
- the join took no merge off that side, since `drop_null_keys_below_shuffle` acts only on an emit at
  the side's top (`wiring.rs:93-95`);
- the filter has no projection, and its predicate is exactly what `drop_null_keys_below_shuffle`
  makes for the side's keys over the filter's input.

Any other node stays on the side. Every join type unwires, `LeftMark` included.

The finder calls `unwire` at each admitted hash join. It then reads through what remains by the
prototype's rules, its looser null-key test included (`_read_through`, `_is_null_key_shuffle`,
`multijoin.py:133-173`). The looser test is a test on an emit. Sometimes `unwire` takes an emit and
keeps the filter directly below it. The finder then applies the looser test to that filter, with
`Shuffle.keys` as the hash. The two tests differ at 0 of the 7,424 hash join sides of the 15
(bench, mode) pairs. Both read through the same 1,356 filters (derived: both tests over the plan
goldens' text).

`co_partitioned`, `drop_null_keys_below_shuffle` and `can_be_null` get no delegate, because only
`plan` calls them (`llm-wiki/tasks/wiring-split.md:33-35`).

## The re-wire check

The **re-wire check** takes each `GpuHashJoin` of each plan of tpch, tpcds and pbench at five modes.
It unwires the join and copies the bare sides with `plan::rebuild` (`plan/mod.rs:1034`). It calls
`shuffled` where a side had a shuffle, then `wired_join`. It compares the result with the join's
subtree as `{:#?}` and as plan text (as `planner/tests/remap.rs:81-90` does).

Re-wiring is idempotent over each layer but the null-key filter. So an `unwire` that leaves a layer on
would still compare equal. Each (bench, mode) is one case, and it also asserts the number of each
layer taken off. The table gives the expected counts.

| bench | modes | joins | build coalesces | join merges | shuffles | null-key filters | shuffle coalesces | shuffle merges |
|---|---|---|---|---|---|---|---|---|
| tpch | `tp1-*` | 78 | 77 | 0 | 0 | 0 | 0 | 0 |
| tpch | `tp4-single` | 78 | 77 | 0 | 149 | 1 | 0 | 146 |
| tpch | `tp4-rowgroup`, `tp4-sized` | 78 | 77 | 1 | 149 | 1 | 0 | 89 |
| tpcds | `tp1-*` | 623 | 599 | 7 | 0 | 0 | 0 | 0 |
| tpcds | `tp4-single` | 623 | 609 | 7 | 1170 | 414 | 41 | 1168 |
| tpcds | `tp4-rowgroup`, `tp4-sized` | 623 | 609 | 11 | 1170 | 414 | 41 | 600 |
| pbench | `tp1-*` | 42 | 41 | 0 | 0 | 0 | 0 | 0 |
| pbench | `tp4-*` | 41 | 40 | 9 | 70 | 37 | 0 | 70 |

The counts are derived from the plan goldens' text, each layer by the shape of its step in "Unwire".
A null-key filter is a projection-free `GpuFilter` of `IS NOT NULL` on the side's keys alone. The
predicate is read as an expression, because a fold of three or more tests prints with parentheses
(tpcds q14 and q75). Each counted merge lies over sides that are not co-partitioned. Each counted
filter lies on a droppable side of a join that is not NULL-equal (derived).

That is 3,712 joins. Each case also checks the numbering. Each relation ordinal is the place of its
first load among the query's `GpuLoadParquet` lines in `<mode>.plans.txt`. The ordinals of a cluster
but `-` are distinct (`EM/tests/optimizer/test_numbering.py:31`, `:44`).

Design section 3.1 names three modes. The check runs at five, because it executes nothing and costs
little. A bench at a mode plans in about 1.25 s: `test_estimate_parity` plans 60 of them in "a minute
and a quarter on one thread" (read: `.github/workflows/pipeline.yml:330-331`). So the 15 cases take
about 19 s (derived).

## The shapes of section 8

Design section 8 asks one case per shape that a new order meets, with what the shape does to the
cluster and to the lift. Each case plans its query, at `tp1-single` unless named. It asserts the
cluster text and each edge's keys as `RelColumn` pairs. One row is one shape: the case, the cluster
and the lift. The cluster facts are derived from the prototype's finder over the plan goldens.

| shape | case | the cluster | the lift |
|---|---|---|---|
| NOT IN's rewrite (`planner/not_in.rs`) | pbench `not-in-correlated`, `not-in-uncorrelated` | three `RightAnti` joins form `MJ1` of `sub`, `sub (f)`, `sub`, `fact`, order `(0 (1 (2 3)))`, one edge each on its TES; the top one's residual makes it not strong. In `not-in-uncorrelated` the cross join is a wall, `MJ1` holds 2 and 3, and `tp4-*` is refused | a column passes a `RightAnti` join into its probe side only; the upper keys lift to relation 3, `fact` |
| promoted `IS NOT DISTINCT FROM` (`null_equal_keys`, `planner/translator/nodes.rs:341`) | pbench `indf-full-join` | a NULL-equal `Full` join forms `MJ1` of `tiny`, `dim`. It is not strong, and no null-key filter is read or unwired | as any key. tpcds q8, q14, q38 and q87 hold 11 more NULL-equal joins |
| `__rowmarker__` (`past_rowmarkers`, `planner/translator/common.rs:31-35`) | tpcds q96 | the `count(*)` project `0 as __rowmarker__` sits above `MJ1` and is no part of it | nothing reads the marker; no corpus cluster holds one |
| a limited scan (`source`, `planner/translator/nodes.rs:477-482`) | pbench `dim` joined to `fact` limited to 10 rows, its own SQL (design section 11, "a test on `scan-limit` under a join") | the `GpuLimit` roots a relation, `limit(...)`. tpch `nested-limits` forms no cluster: its cross join has no one-row side | ends at the limit; no corpus cluster holds a limit |
| mark joins | tpcds q45; pbench `exists-or-mark` | the `LeftMark` join is a wall. `MJ1` of `item`, `date_dim (f)`, `customer_address`, `customer`, `web_sales` forms under its build. `exists-or-mark` forms no cluster | the mark column is the mark join's own; no corpus mark join lies under a cluster join |
| interleaves (`planner/translator/nodes.rs:168`) | pbench `topk-over-joined-union` at `tp4-sized` | the interleave sits above `MJ1` and `MJ2`, each `dim (f)`, `fact (f)`, both null-key filters unwired. The text equals `tp1-single`'s | under a cluster join it roots `union(...)`, as a `GpuUnion` does; no corpus cluster holds one |
| grouping sets and DISTINCT (`planner/translator/aggregate.rs:416-439`) | tpch `rollup-over-join`; tpcds q38 | the grouping-sets aggregate sits above `MJ1` (`nation`, `customer`). In q38 the DISTINCT aggregates are relations 0 `agg(MJ2)` and 3 `agg(MJ3)` of `MJ1` | `__grouping_id` and `__distinct_arg` are an aggregate's columns, which need nothing |
| empty sides (`planner/translator/nodes.rs:181`) | pbench `empty-side-left-join`, `cross-empty-build` | the `GpuEmpty` build is relation `-`, `empty()`, first; order `(- 0)`. In `cross-empty-build` no side yields at most one row, so no cluster forms | a key of the `GpuEmpty` side lifts to relation `-`, which needs nothing |

The cases are plan-level, because no order changes and no answer moves. Design section 5.1's
"Answers" row changes to match (see "Scope").

## Tests

### The finder

In `optimizer/cluster/tests/`, over trees built in the test, with no statistics:
- the prototype's cluster cases (`EM/tests/optimizer/test_multijoin.py:45-508`), less the two on the
  hash a node above reads (`:209`, `:223`), which are `join-order`'s: 31 cases;
- the relation names (`test_names.py:51`, `:94`, `:121`) and the conflict cases
  (`test_conflicts.py:34-62`, `joining` at `:62` included): 9 cases;
- the nine `JoinType`s of DataFusion 45 through the admission: eight admitted, `LeftMark` a wall;
- the text of a pinned cluster, of a `-` ordinal, of a name with spaces, and the condition line with
  and without samples;
- a `cluster` fact and a re-keyed `asked` fact read back through `DecisionLog::parse`, and a set lack
  with no space;
- a cluster of 65 relations is an error;
- a filter of null-key shape below an emit under the join's merge is read through, and the relation
  name has no ` (f)`.

### Rule R

Rule R's cases write a toy dataset, count it and drop a column from the sidecar, as
`optimizer/estimate/tests/inputs.rs:77-93` does. The toy helpers move from
`optimizer/estimate/tests/mod.rs` to `optimizer/tests/toy.rs`, where both subcomponents' tests reach
them. The table gives each case and what makes it red.

| case | checks | red when |
|---|---|---|
| a key that lacks | the cluster is pinned: `lacks=t.b`, `Lack::Column`, the written order | step 1 reads the wrong estimate, or a lack does not pin |
| the first lack | of two lacking keys, the first edge's is named | the search does not stop, or reorders the edges |
| a mirrored pair | a `RightSemi` join with both keys lacking names its probe's | a pair is read in plan order, not logical |
| keys first | a key and a filter column lack; the key is named | step 2 runs first |
| a filter column | no key lacks; the filter's lacking column is named | step 2 is missing, or reads the filter's output |
| a `LIKE` | a `LIKE` over a lacking column pins the cluster | step 2 skips a predicate with no statistic |
| a nested filter | a lacking filter column under an aggregate pins the outer and the nested cluster | the walk stops at an aggregate or a nested cluster |
| a residual | a lacking column that only a residual reads pins nothing | step 1 reads residuals |
| no base column | the key is a group key over a lacking column; nothing is pinned | a lack passes an aggregate |
| one of two | only the lacking cluster of two is pinned | rule R pins the query |

### Unwire

In `plan/tests/unwire.rs`, over sides built in the test:
- a co-partitioned join over two shuffles, a coalesced build and two null-key filters: each layer
  comes off, and `fields` equals the join's;
- sides hashed apart: both merges come off, and no filter is found;
- a merge on one side only comes off, and the other side stays whole;
- a merge or coalesce that no function would make again stays;
- a query's own `IS NOT NULL` filter stays below an emit, on a `Left` join's build and where the
  predicate differs;
- a filter of null-key shape below an emit stays where the join merged that side;
- a NULL-equal join has no filter to take off;
- `shuffled`'s coalesce and merge come off together over a single-batch input;
- a `LeftMark` join unwires.

### The corpus walk and the shapes

`planner/tests/rewire.rs` holds 15 cases, the re-wire check per (bench, mode).
`optimizer/cluster/tests/shapes.rs` holds 8, one per row of "The shapes of section 8".

### The opt path

Two tests turn red under the new contract, and each changes:
- `the_empty_component_keeps_the_written_tree` (`optimizer/tests.rs:18-44`) keeps every switch off,
  and every switch on but `order`: the tree is kept and the log is its header. Its doc line
  (`:18-19`) and the module's, "the empty component" (`:1-2`), change.
- `order_without_filters_plans` (`planner/tests/optimized.rs:70-78`) keeps `None` statistics and
  asserts `fallback error=Invalid` after the header. Its doc line, "a reordered plan is a plan
  without them" (`:70`), and the module's (`:1-3`) change.

The new cases:
- `optimizer/tests/`: `order` on over a toy dataset keeps the tree and records one `cluster` fact;
  `order` on with no statistics is `PlanError::Invalid`;
- `planner/tests/optimized.rs`: tpch q2 with `order` on and the exact sidecar logs the lines of "The
  decision log line", and plans the tree that `planner::plan` plans;
- `test_support/corpus/tests.rs`: the dark run's check refuses a log with a `fallback` fact.

### Parity with stage F

The oracle is stage F's cluster text at five modes, tpch and tpcds: the `cluster`, `relation`,
`condition` and `order` lines of `REF/<bench>/F/<mode>.ordered.txt`. Per file, tpch has 48 sections,
33 clusters and 111 relation lines. tpcds has 99 sections, 17 of them skipped, 221 clusters and 841
relation lines (derived: `grep -c` over the ten files). The lines are the same at all five modes
(derived: one md5 per bench). Every verdict is `written`. pbench has no reference.

The comparison joins `test_estimate_parity`, which already plans each query with the exact sidecar
and the committed samples. It reads the same ten files, and its reader takes only the `node` and
`default` lines (`reference_nodes`, `tests/test_estimate_parity.rs:50-60`).
- `EstimatedTree` (`test_support/mod.rs`) gains the cluster text. `test_support/estimates.rs` renders
  it with `Clusters::text`, after rule R and the condition over a second estimator without samples.
- `estimated_plans` opens the catalog (`test_support/estimates.rs:32`). Under `Counts::Estimated` it
  panics where `StatisticsCatalog::listed()` is not empty, naming the entries.
- Each of the 10 parity cases compares the four line kinds per query and asserts its counts of
  clusters and relation lines.
- Each of the 2 HyperLogLog cases checks, at five modes, that the text over `.hll.json` equals F's.
  It is red when `listed()` is not empty.
- Three new cases test the comparison. A planted difference in a relation, a condition, an order or
  a verdict is found. A missing or an extra cluster is found. A `cluster` line in `differences.txt`
  is refused.

The HyperLogLog cases check only that. Both sidecars list the same columns, 62 for tpch and 425 for
tpcds (derived: the column keys of `testdata/stats/<bench>.sf1.json` and `.hll.json`). So no key or
filter column lacks under either.

Both `REF/<bench>/F/differences.txt` list nothing, and `clusters` adds nothing to them. A difference
is a defect that `clusters` fixes. `named_differences` (`:83-104`) skips a `cluster` line today. It
now refuses one at any mode, before it tests the mode (`:95-97`). A task that lists a `cluster` line
makes it exempt that query's cluster lines at its mode, and changes the refusal case. The module doc
(`:1-6`) and the comment "`scan`, `cluster` and `answer` are other stages'" (`:82-84`) change.

### The dark run

`PCK_OPT_KNOBS=order` over the CPU corpus at five modes, outside CI. The detail file records the
`cluster` facts and pinned clusters per bench and mode. The expected cluster counts are tpch 33,
tpcds 221, pbench 34 at `tp1-*` and 33 at `tp4-*` (derived: the prototype's finder over the plan
goldens). tpch and tpcds expect no pinned cluster. pbench's pinned clusters are recorded, not judged:
its exact sidecar lists 44 columns.

### Invariance and counts

With every switch off, every golden stays the same, and the opt logs stay `rules=none`. The table
gives each group of new tests and its number of cases.

| group | where | cases |
|---|---|---|
| the finder, ported | `optimizer/cluster/tests/` | 40 |
| the finder, the engine's own | `optimizer/cluster/tests/` | 5 |
| rule R | `optimizer/cluster/tests/` | 10 |
| unwire | `plan/tests/unwire.rs` | 9 |
| the corpus walk | `planner/tests/rewire.rs` | 15 |
| the shapes | `optimizer/cluster/tests/shapes.rs` | 8 |
| the opt path | `optimizer/tests/`, `planner/tests/optimized.rs`, `test_support/corpus/tests.rs` | 4 |
| the comparison | `tests/test_estimate_parity.rs` | 3 |

That is 94 new cases: 91 in `--lib` and 3 in `test_estimate_parity`, which goes from 29 to 32. Its
12 corpus cases and the 2 opt-path tests above change, and so do the `asked` cases of
`optimizer/tests.rs:144-160`.

## Hand-offs

Each is recorded in the receiving outline, its board row and design section 9, as
`llm-wiki/tasks/estimator.md:182` did (see "Scope"). `join-order` (row 12) takes:
- the `asked` lines and step 3 of rule R, with tpch q5's `walled lineitem(l_orderkey, l_suppkey)`;
- rule R over HyperLogLog counts with step 3: q7 not walled under rule 3's 0.98 slack (design
  section 3.5);
- the verdicts `reordered`, `kept` and `walled`, the fallback, the guard and stage O's text;
- the chosen order in the `cluster` fact, and whether the fact carries the condition;
- the hash a node above a cluster reads (`_reads_hash`, `_hash_joined_on`, `multijoin.py:204-227`);
- a delegate for each wiring function it calls;
- DPhyp's numbering, `-` last (`numbering`, `EM/optimizer/join_order.py:355-359`);
- the shapes' answers under a new order, and `test_conflicts.py:218-236` ported.

`order-on` (row 13) takes:
- the statistics in the device opt cells, and the HyperLogLog pass in CI;
- one null-key test from two: `filters`' (`optimizer/filters/candidates.rs:160-197`) and the
  finder's;
- one loader-ordinal function from two: `filters`' `LoaderOrdinals::written` and the finder's.

`order-on` is the first task that holds both `filters` and `clusters`. In design section 9, rows 6
and 11 are independent. Row 7 needs only 6 and row 12 only 11, and row 13 needs 7 and 12.

## Scope

- The merge, as in "The base": `peacockdb-core/src/lib.rs`, `planner/mod.rs`, `llm-wiki/build-test.md`.
- `peacockdb-core/src/optimizer/mod.rs`:
  - `optimize` takes the statistics and, with `order` on, records the facts;
  - the types of "The cluster types";
  - `clusters(tree: &dyn GpuNode) -> Result<Clusters, PlanError>`, the finder;
  - `Clusters::pin(&mut self, planned: &Estimator<'_>)`, rule R's steps 1 and 2;
  - `Clusters::condition(&mut self, planned: &Estimator<'_>, bare: &Estimator<'_>)`;
  - `Clusters::text(&self) -> String`, and `Fact::cluster`;
  - `Fact::asked` takes the cluster id, and its doc comment says so;
  - the doc comment "No rule is written yet" changes, and the `allow(dead_code)` attributes on what
    rule R reads go.
- `peacockdb-core/src/optimizer/cluster/` (new subcomponent): finder, walls, edges, TES, names, lift,
  rule R, condition and text. `optimizer/log.rs`: the `cluster` fact and the `asked` key.
- `peacockdb-core/src/optimizer/tests.rs` becomes `optimizer/tests/mod.rs`, beside `toy.rs`.
  `optimizer/estimate/tests/mod.rs` re-exports the helpers, so `cardinality.rs`, `cost.rs`,
  `figures.rs`, `inputs.rs`, `lookup.rs`, `marks.rs` and `selectivity.rs` keep their imports.
  `stats/tests/composites.rs:89` writes `cluster=MJ1`.
- `peacockdb-core/src/plan/wiring.rs`, `plan/mod.rs`: `unwire`, `Unwired`, `Shuffle`.
- `peacockdb-core/src/planner/mod.rs`: `plan_optimized` passes the statistics. `PlanStatistics`
  loses its `allow(dead_code)`. The doc lines "No rule reads them yet" (`:76`) and "none reads it
  yet" (`:139`) change.
- `peacockdb-core/src/test_support/`: `estimates.rs`, `EstimatedTree` in `mod.rs` (no engine type in
  a signature), `corpus/dark.rs`. Tests: those of "Tests".
- `llm-wiki/build-test.md`: the new rows and counts, and the rows "Optimizer | optimizer::tests" and
  "Planning with the optimizer".
- `llm-wiki/architecture.md`, the sentences this makes false and no more:
  - "No rule is written yet, so every switch keeps the written tree" (`:90`);
  - "its callers are the parity target and the tests" (`:103`);
  - "`plan_optimized` still drops them" (`:213`).
- `llm-wiki/tasks/optimizer-port-design.md`:
  - section 3.1: five modes for the re-wire check;
  - section 3.5, rule 6: a predicate with no statistic is 0.2, and a lacking column it names still
    pins its cluster;
  - section 5.1, the "Answers" row: one case per shape of section 8, the cluster and the lift
    (`clusters`), their answers under a new order (`join-order`);
  - section 9, rows 12 and 13: the items of "Hand-offs" for `join-order` and `order-on`;
  - section 12: `unwire` in the wiring module's row, and the cluster types in `optimizer/mod.rs`.
- `llm-wiki/tasks/join-order.md` and its row 12 in `llm-wiki/tasks/tasks.md`: the items of
  "Hand-offs" for `join-order`, as "From 11: …".
- `llm-wiki/tasks/order-on.md` and its row 13 in `tasks.md`: the items for `order-on`, as "From 11:
  …".
- `llm-wiki/tasks/clusters-detail.md`: the dark run's counts, the corpus walk's time, and the planted
  skips.
- Component API: in `optimizer`, `optimize`'s new parameter, the cluster types, `clusters`, the three
  `Clusters` methods and `Fact::cluster`; in `plan`, `unwire`, `Unwired` and `Shuffle`. No `SURFACE`
  row, trait signature, ABI symbol or wire field changes.

## Constraints

- Nothing is on. `OptimizerKnobs::default()` and the `opt` variant keep `order` off. Every plan
  golden, `.cpu.txt`, `.cost.txt`, decision log, answer and benchmark tree stays byte for byte.
- No execution changes, so every test runs on the CPU and no device test is added. Design section
  5.1 asks a `gpu-tests` dispatch only of a change to execution.

## Verification bar

- The finder, rule R, `unwire`, the corpus walk, the shapes and the opt path are green.
- The detail file records that a planted skip of each `unwire` step turns its corpus walk case red.
- `test_estimate_parity` is green with the cluster text, and each difference from stage F is fixed.
- The dark run with `order` is green at five modes with no fallback. The detail file has its counts
  beside the expected ones, and the corpus walk's time.
- Every golden stays the same. The pipeline's CPU jobs are green on the final commit.

## Glossary

- **admitted**, **picking project**, **relation**, **wall**: see "Admission and walls".
- **at most one row**, **one-row relation**: see "One-row cross joins".
- **cluster**: see the opening section.
- **cluster id**, **relation name**, **relation order**, **relation ordinal**: see "Numbers and names".
- **cluster root**: see "Admission and walls".
- **cluster text**: see "The cluster text".
- **dark run**, **load**, **loader ordinal**, **null-key filter**, **opt cell**, **stage F**,
  **stages O, OF and OPF**, **wiring**: see "Words".
- **edge**, **logical**, **strong**, **TES**: see "Edges and conflicts".
- **fired**, **held**, **pinned**: see "Rule R".
- **lift**: see "The lift".
- **re-wire check**: see "The re-wire check".
- **unwire**: see "Unwire".

## Signoff

Solved under its constraints: no switch changes the tree, and no golden, answer or reference
section moved. The cluster text equals stage F's at five modes in both benchmarks: 33 and 221
clusters, 111 and 841 relations, and no named difference. The re-wire check is equal at all 3,712
joins. The dark run with `order` is green at five modes, with no fallback. Departures, none of them
a shortcut or bandaid:
- The re-wire check asserts the measured layer counts at four rows of the table, six cases. The
  derivation skipped the five joins whose keys are computed columns. The 1,356 filters are 1,371
  taken off and 1,350 read through by the finder (`clusters-detail.md`).
- The re-wire check also asserts the number of clusters at each bench and mode.
- `Cluster` has a private `filters` field, which step 2 of rule R reads.
- `optimizer::estimate::tests` reaches the toy dataset through a private `use`, since the layout
  allows no re-export.
- The residual and one-row cases assert the cluster's part. Their two checks of the written order,
  `test_multijoin.py:479` and `:493`, go to `join-order`.
- 96 new cases, not 94: a cluster of 64 relations is found, and a name in a `lacks` value is written
  as a word.
- `the_empty_component_keeps_the_written_tree` is now `without_order_the_written_tree_is_kept`.
- The dark run counts 33 and 32 pbench clusters, not 34 and 33: `float64-key-join` has no CPU cell.
- Files outside *Scope*: `test_support/corpus.rs`, which wires `dark.rs` in;
  `peacockdb/tests/cli.rs`, whose `asked` line takes the `MJ` key; and the parity step's comment in
  `.github/workflows/pipeline.yml`, which gives the measured times.
- `dataset-matrix` and `cost-report` green is the CI run of this commit; every local CPU target is
  green (`clusters-detail.md`).
