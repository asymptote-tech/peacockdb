
# Complete coverage

Tickets for MVP SQL functionality milestone

## Contents

- [#239 (date_part as Int16) `date_part` could declare cuDF's `Int16` in DataFusion instead of casting on the device](#t239)
- [#195 (corpus shape gaps) the corpus is numeric-aggregate heavy, and six shapes have no query at all](#t195)
- [#161 (FILTER and agg refusals) aggregate shapes the planner refuses: FILTER, and functions with no decomposition](#t161)
- [#144 (multiple DISTINCT args) multiple DISTINCT arguments need a gid-multiplying expand](#t144)
- [#261 (stddev beside DISTINCT) a `stddev` or `var` beside a DISTINCT is refused at planning](#t261)
- [#249 (wire nested/time types) the wire has no Time, Duration, Interval, Struct or List type](#t249)
- [#283 (empty ROLLUP total row) a ROLLUP or CUBE over no rows answers no grand-total row](#t283)
- [#284 (limit over filter at tp4) a limit over a filter is refused above one lane](#t284)
- [#264 (computed group key) the device refuses a group key that is not a bare column](#t264)
- [#267 (tp4 single-mode aggregate) a Single-mode aggregate over a scan split into lanes is refused at tp4](#t267)
- [#327 (expression sort key) the planner refuses a sort key that is an expression](#t327)

<a id="t239"></a>
### #239 (date_part as Int16) `date_part` could declare cuDF's `Int16` in DataFusion instead of casting on the device
DataFusion 45 types `date_part`/`extract` as `Int32`; cuDF's `extract_datetime_component`
answers `INT16` for every field. Since [#191](../archive/archived-tickets.md#t191) the device arm in
`build_column_scalar_fn` (`expr.cpp`) casts the component to the wire's `return_type`, one
extra column per extract.

The alternative: register our own `date_part` `ScalarUDF` in DataFusion's function registry
(`SessionContext::register_udf`), shadowing the built-in, whose `return_type` is the type cuDF
produces. The cpu and the device would then agree with no cast, and the device arm would refuse
any other `return_type` rather than cast to it. To decide: what the user then sees (`Int16`
where DataFusion and Postgres give a wider integer), every field's cuDF type, and whether the
corpus goldens move. No wrong answer today; this is a choice about where the type is fixed.

<a id="t195"></a>
### #195 (corpus shape gaps) the corpus is numeric-aggregate heavy, and six shapes have no query at all
Measured off `tp1-single.plans.txt` over the 61 enabled queries and the four largest held
back: node counts run 33 to 267 while distinct node kinds run 6 to 12, median 9. More corpus
tests scale, not surface, so each shape below wants a hand-written query over the existing
tables, no new dataset, plus the engine work it needs.

- `ORDER BY … LIMIT n OFFSET m`: every corpus limit has `skip=0`, so both lowerings' offset
  half is synthetic-only; shape it away from [#166](#t166)'s two droppers.
- `min`/`max` over a string or date column: zero uses, and the merge is a string reduce.
- a join on a nullable key: [#59](../archive/archived-tickets.md#t59), [#80](../archive/archived-tickets.md#t80) and [#137](../archive/archived-tickets.md#t137) rest on there being none.
- a shuffle keyed on a decimal: delivered by `repartition-keys`, which closed
  [#95](../archive/archived-tickets.md#t95) — two pbench decimal rows run at all five device modes
  and the gate carries both precisions and a decimal-then-string composite.
- two `DISTINCT` args over different expressions: [#144](#t144) has a refusal of its own now,
  pinned by `bug_two_distinct_arguments_are_refused`, but still no query.
- a wide `SELECT DISTINCT`: dedup whose state is the whole row, the compaction worst case.

<a id="t161"></a>
### #161 (FILTER and agg refusals) aggregate shapes the planner refuses: FILTER, and functions with no decomposition
Two refusals in the aggregate arm. A `FILTER (WHERE …)` clause has no lowering, and an
aggregate function outside the decomposition registry is refused by name.

Only the second is reachable: `SELECT median(v) FROM tiny` is refused by name, while
`sum(v) FILTER (WHERE v > 0)` does not parse in DataFusion 45 at all, so that refusal is
constructor-only until the parser gains the clause. The FILTER form would lower to a CASE
inside the aggregate argument and needs no new node; the registry gap is per function and each
wants its merge aggregator stated. Neither shape appears in either benchmark, which is why
they are refusals rather than work.


<a id="t144"></a>
### #144 (multiple DISTINCT args) multiple DISTINCT arguments need a gid-multiplying expand
**Priority: low** — no query in either benchmark has this shape.

`count(DISTINCT a), count(DISTINCT b)` over different expressions is the one distinct shape the
lowering cannot express.

Single-distinct lowers to grouping on the distinct argument, and non-distinct companions ride
along because Σ over the inner groups recovers each total. Two distinct arguments break it: one
grouping can dedup `a` or `b`, not both, and grouping by `(a, b)` dedups neither. The standard
fix is Spark's `RewriteDistinctAggregates` — an expand multiplies each row into one per distinct
argument tagged with a group id, the inner aggregate groups by `(keys, gid, args)`, and the
outer computes each count from the rows carrying its own gid. That needs a new row-multiplying
node, which is why it is a ticket rather than a planner tweak. Not [#65](../archive/archived-tickets.md#t65), whose gid is the
ROLLUP/CUBE `__grouping_id` — the two would coexist as separate columns. Until it lands the
planner refuses the shape at plan time.

**One subcase is cheaper than the expand, and the refusal covers it too.** Two arguments that are
one expression under a coercion the lowering declines to strip — `count(DISTINCT f32),
sum(DISTINCT f32)`, where `sum` coerces to `Float64` and `keeps_distinct` admits that only from an
integer — reach this refusal, and the expand would answer them correctly as two arguments. But
`Float32 → Float64` is injective, so one arm in `keeps_distinct`
(`planner/translator/aggregate/distinct.rs`) would answer that shape with the ordinary
single-distinct lowering instead, and widening the admitted list is the human's call. Pinned by
`bug_one_float32_distinct_argument_under_two_coercions_is_refused`
(`planner/tests/join_refusals.rs`), which goes red the day the arm lands. No corpus query has a
`Float32` column.

<a id="t261"></a>
### #261 (stddev beside DISTINCT) a `stddev` or `var` beside a DISTINCT is refused at planning
**Priority: low** — no query in either benchmark has this shape.

`stddev(y), count(DISTINCT x)` does not plan, on either backend. Every other companion of a
DISTINCT does.

distinct-companions (chain K, closes [#62](../archive/archived-tickets.md#t62)) lowers a DISTINCT in two
stages. The inner stage groups by `(x, keys)` and runs the companions' inits. The outer stage's
first node reads two kinds of input: the DISTINCT aggregate reads values, and the companions
read the inner stage's state. A node has one phase (`AggregateBody`'s `Phase`, the wire's
`AggregateMode`), so that node is an init, and each companion is merged by an init aggregator:
`sum` over a count or a sum, `min`, `max`. That works for every `Merge::PerColumn` rule. Welford
merges as `Merge::Combined(MergeM2)`: the `[count, mean, m2]` triple merges together, and
`MERGE_M2` exists only as a merge (cuDF's groupby `MERGE_M2`, `cpu_backend/merge_m2.rs`). So the
translator refuses a Welford companion beside a DISTINCT. A `stddev(DISTINCT x)` is not this
ticket: it reads values and plans. Pinned by `bug_a_stddev_beside_a_distinct_is_refused`
(`planner/tests/join_refusals.rs`).

**Corpus query:** none. Simplest: `select l_returnflag, stddev(l_quantity), count(distinct
l_partkey) from lineitem group by l_returnflag;` (tpch).

**Fix proposed:** let one node mix phases per call.
- Plan: `AggCall` takes a `phase`, the node's phase its default. The outer stage's first node
  marks the DISTINCT aggregate's calls `Init` and the companions' calls `Merge`, `MergeM2`
  included.
- Wire: append `mode: AggregateMode` to `AggregateFuncNode`. Unset means the node's mode, so no
  existing payload moves.
- Cpu: `aggregate_exec` (`cpu_backend/mod.rs`) already runs `AggregateExec` as Partial in both
  phases and builds one UDAF per call. Each call picks `init_aggregates` or `merge_aggregates`
  for itself. The state-layout check and the `u64` → `Int64` count cast go per call.
- Device: `aggregate.cpp` takes the phase per function, not once per node from `agg_phase`.

The device runs a keyless Welford through the grouped request builder
([#216](../archive/archived-tickets.md#t216)), so a keyless outer stage needs only the
per-function phase above. The `bug_` test flips to a plan test and a cpu-vs-device case.

<a id="t249"></a>
### #249 (wire nested/time types) the wire has no Time, Duration, Interval, Struct or List type
The fbs `DataType` enum (`flatbuffers/gpu_plan.fbs`) has no Time, Duration, Struct or List
member, and its one interval member types a literal, never a column. Most device nodes take a
column's type from the data; where the device builds one from the declared schema — a join's NULL
pads, empty or absent sides, a typed NULL literal — an unnamed type would build wrong.

Related: [#224](scalars.md#t224) (an integer-to-date cast needs a duration type), and
[#245](joins.md#t245) (a nested key cannot cross a shuffle).

**Half done** by [`repartition-keys`](../tasks/repartition-keys.md), which put the `Timestamp`
variants in the fbs and made `serialize_schema` refuse a type it cannot name, and by
[`interval-days`](../tasks/interval-days.md), which carries an interval literal for a date or
naive timestamp ± it alone. Left: `Time`, `Duration`, `Interval` columns, `Struct` and `List`.
Interval-by-number arithmetic, an interval comparison, and an interval on a zoned timestamp or a
`Date64` are refused at plan time, naming this ticket.

**Corpus queries:** none in tpch or tpcds, and none in pbench yet. The two pbench queries
written for this ticket — an interval column carried through a join
(`SELECT d_id, t.iv FROM dim LEFT JOIN (SELECT t_k, INTERVAL '1' DAY AS iv FROM tiny) t ON d_k = t_k`)
and a struct column carried through one (`SELECT d_id, d_kstruct FROM dim JOIN tiny ON d_k = t_k`)
— cannot reach the wire at all: the planner panics on either column before a plan exists
([#255](scalars.md#t255)). They land with that fix, and are declared not runnable on this one then.

<a id="t283"></a>
### #283 (empty ROLLUP total row) a ROLLUP or CUBE over no rows answers no grand-total row
**Priority: low** — no query in either benchmark has an empty input under a rollup.

`select a, count(*), sum(a) from (select 1 as a where false) t group by rollup(a)` answers one
row, `NULL, 0, NULL`, in DuckDB 1.5.4: the grand-total set has no keys, so like a keyless aggregate
it owes a row over nothing. DataFusion 45 answers none, and so do both engines: a grouping-set
init over nothing emits no groups for any set, the empty one included. Found 2026-10-08 reviewing
keyless-identity, which makes a keyless aggregate answer its row and leaves this one as it is.

**Corpus query:** none. Simplest: the query above, or over a filtered `nation` (tpch).

**Fix proposed:** after keyless-identity (chain K): an init with grouping sets, over no rows, emits
the identity row for each set whose mask masks every key, its keys NULL and its grouping id the
set's. DataFusion is not the oracle for it; DuckDB is.

<a id="t284"></a>
### #284 (limit over filter at tp4) a limit over a filter is refused above one lane
**Priority: low** — no corpus query has this shape, and the one-lane modes answer it.

`select * from lineitem where l_quantity > 0 limit 10;` is refused at `tp4-single`,
`tp4-rowgroup` and `tp4-sized` with `invalid plan: GpuLimit: a limit feeding only the sink is
not a node`. The tp1 modes answer it. A legal query, refused.

Above one partition DataFusion plans
`GlobalLimitExec(0,10) → CoalescePartitionsExec → CoalesceBatchesExec(fetch=10) → FilterExec →
ParquetExec`. The inner `CoalesceBatchesExec` **carries a fetch**, and that is the whole of it:
`limit_interval` (`planner/translator/common.rs`) reads the fetch as an interval and
`unload_input` (`translator/nodes.rs`) descends a `CoalesceBatchesExec` only where it has none,
so the inner fetch becomes a `GpuLimit` whose only parent is the sink — which `plan/validate.rs`
refuses, correctly, since the interval belongs on the unload. The filter is only what stops
DataFusion pushing the limit into the scan; `FilterExec` is not in DataFusion 45's
`supports_limit_pushdown` set.

**Predates limits (chain K)**, measured rather than reasoned: reverting `translate` to call
`node()` as the base does gives the same refusal at the same three modes, because `node()`
reaches the same `mid_plan_limit` arm. limits only made it visible, by writing the first test
that asks a scan to map every row group under a limit.

**Corpus query:** none. Simplest: the query above, at any tp4 mode. Wrapping the limit in an
aggregate (`select count(l_quantity) from (…)`) plans at all five modes, which is what
`a_limit_stops_a_scan_that_maps_every_row_group_at_every_mode`
(`tests/end_to_end/limits.rs`) does.

**Fix proposed:** one arm. `unload_input` passes a fetch-carrying `CoalesceBatchesExec` too,
handing its interval back rather than wrapping it, and `translate` composes the two with
`RowInterval::over` — which is the identity here, `{0,10}` over `{0,10}`. The composition is
already written and already tested; what is missing is reaching it from this shape. Tests: the
query above at every mode, and the refusal's own case retired to the shape that still earns it,
a limit over a node that is not erasable.

<a id="t264"></a>
### #264 (computed group key) the device refuses a group key that is not a bare column
`CudfAggregate` throws `CudfAggregate: only ColumnRef group exprs supported`
(`execute_aggregate`, `cpp/src/operators/aggregate.cpp`) for any group expression that is not a `ColumnRef`, so
`GROUP BY` over a cast, an arithmetic expression or a function call is refused at run time on the
device, at every mode. The cpu answers. The planner does not lower a group expression into a
project below the aggregate, and the recipe hands the expression through as it stands — so the
smallest fix is a planner one, and the device needs no new arm.

**Corpus queries:** `pbench/timestamp-s-key-group`
(`GROUP BY arrow_cast(f_ts_s, 'Timestamp(Second, None)')`), its five device cells off here. Not on
[#240](../archive/archived-tickets.md#t240): the timestamp key itself hashes on both engines since `repartition-keys`, which the
three `timestamp-{ms,ns,us}-key-group` rows demonstrate at all five modes. This row carried `240`
until this ticket had a number. clickbench sf1 Q19 (`extract(minute FROM "EventTime")`), Q29
(`regexp_replace`), Q36 (`"ClientIP" - 1` …) and Q40 (a `CASE`), their five device cells off here.

<a id="t267"></a>
### #267 (tp4 single-mode aggregate) a Single-mode aggregate over a scan split into lanes is refused at tp4
DataFusion plans an aggregate `mode=Single` where its input is one partition. The planner can map
that input to several lanes, and `aggregate_sequence` (`translator/aggregate.rs`) then finalizes
on every lane with no merge below it. Validation refuses the plan: "a finalizing merge over several
lanes needs its input hashed on a subset of its group columns". The Final arm merges first; the
Single arm passes `Shuffle::None` and does not.

The small-table rule hides it: a source under 5 MB plans one lane, so a larger one is needed.

**Corpus queries:** `pbench/not-in-uncorrelated` at the three tp4 modes, where the `NOT IN`
rewrite's `count(lit(1i32))` over `sub` is the Single aggregate. pbench turns the small-table rule off, so
`sub` gets four lanes. Its tp1 cells answer on both engines. Found when join-backend lifted #160,
which refused first.

<a id="t327"></a>
### #327 (expression sort key) the planner refuses a sort key that is an expression
`column_ordinal_of` (`planner/translator/common.rs`) takes a sort key only as a column of the
sort's input. A key over the projection, such as `ORDER BY date_trunc('minute', M)`, reaches the
planner as that expression. So the planner refuses the plan, at every mode and for both engines:
"unsupported: sort key date_trunc(minute, m@0) is an expression rather than a column".

**Corpus queries:** clickbench sf1 Q43 (measured with the CLI at one partition), its
plan cells `disabled` and its cpu and device cells off here. Its text stays ClickBench's. Its group key,
`date_trunc` over `EventTime`, meets [#264](#t264) and then [#326](scalars.md#t326) on the device
after this.
