# join-order: detail

## State

Done. Every check of "Done when" is green, the 36 device cases included; see "The device".

## Departures

### The plan text of a renaming join

Disassembly names a join's projection by the columns it selects, as the prototype lowers it
(`engine_ir._columns`) and as `planner::tests::join_projection_names` states. A cluster root takes
the written root's names in its schema. Printed by that schema, 15 O `plan` blocks differ from stage
O's. They are tpch q15 and tpcds q4, q11, q30, q31, q34, q46, q59, q65, q68, q73, q74, q78, q81
and q83.

So `plan_text/node_text.rs` names each ordinal of a join's projection by the joined schema of its
children (`joined_schema`). The file is outside the spec's Scope. With `order` off no text moves.
A written join's schema names the columns it selects, and the corpus, the cost goldens and the
corpus goldens are green. The case is
`a_join_whose_schema_renames_names_its_projection_by_the_columns_it_selects`.

The prototype's `_joined` keeps its input names, since its lowering validates them. Output names
there fail `test_disassembly_corpus.py` (`EnginePlanFormatError`: "`customer_id@0` is
`c_customer_id` there"). The prototype is unchanged.

### A residual's columns in read order

The prototype reads a residual's columns in the order the expression reads them (`multijoin.py`,
`sided_columns`). That order decides the column order a side outputs and the columns a set needs.
Read sorted, tpcds q4, q11, q74 and q13 differ from stage O in their plan blocks and costs.
`Residual::read_order` gives the read order; disassembly's needed columns and
`SetEstimates::needed` use it. The two cases are
`a_side_outputs_a_residual_s_columns_in_the_order_the_residual_reads_them` and
`a_set_needs_a_residual_s_columns_in_the_order_it_reads_them`.

### The estimate of a join on no key

DPhyp prices a set made by a one-row edge alone, which joins on no key. `estimate/joins.rs` takes
an empty key set as no table's set (`:135-137`) and no table's key (`:245-252`). The estimate is
then the product of the sides' rows, and nothing is asked. The estimator panicked on `bases[0]`
there. The file is outside the spec's Scope. The case is
`a_join_on_no_key_is_the_product_of_its_sides_and_asks_nothing`.

### One preorder index

The finder and the order read one preorder index, `optimizer::indexed`, an implementation module
of `optimizer` beside `cluster` and `order`. So both read the same preorder by construction. The
file `optimizer/indexed.rs` is outside the spec's Scope paths.

### The counts

`--lib` gains 98 cases, not 85. Four are the cases of the departures above: the two read-order
cases, the renderer's and the join on no key. Nine pin what the spec implies and its named cases
leave open: a cluster DPhyp cannot connect, a load's carried ordinal, a load count short of its
ordinals, two residuals on one join, a given schema, a key named by an expression, the `asked`
facts, a fallback with the order on, and filters with the order. `build-test.md` holds the
measured counts: `--lib` 1800 (1798 pass, 2 ignored), the cpu block 5502, Rust 9243 and the total
11714. The ported cases are 47: 22 of `test_join_order.py` and 23 of `test_disassembly.py`, with
the two one-row walls.

### The ports

- The toy's C_out is 163 both ways, not 160. A row of two 8-byte columns is 16.25 bytes with the
  validity, 1/8 byte per column: 10 rows give 162.5, rounded up.
- The orders tables hold 40 row groups, not 30 batches. The engine's scan emits one batch per row
  group.
- The q23 data is a hundredth of the prototype's: 1,000 customers and 27,500 store sales. The
  orientations are the same.
- The tie case uses two equal sides.
- The fidelity and numbering cases read the engine's `numbering` and `dphyp_edges`, and an empty
  relation is numbered last.
- The shapes' limit case plans pbench's `dim` joined to `fact` under a `LIMIT 10`. tpch
  `nested-limits` has no cluster. Its answers are compared row for row.
- Engine cases 2 and 15 share one log: the budget order of a twelve-relation star.
- The shapes count the orders run, the written one not among them. A cluster of two relations
  runs one order, its swap.
- Engine case 6's relation hashed on its keys is a filter over an emit. The finder reads through
  an emit and a picking project, so a relation root under them declares no hash.

### The planted budget

No tpch query's first join swapped holds fewer certain bytes than its written tree. The two planted
cases plan the spec's own query: a customer scan joined to an aggregate of orders.
At `tp4-sized` it holds 2,700,000 bytes for certain as written and 0 with its first join swapped;
the budget is their midpoint. Each case swaps the first join bare, as `swapped_as(…, true)` does:
the old build's `GpuCoalesceAllBatches` is dropped.

## The dark run

`PCK_OPT_KNOBS=order` over the CPU opt cells at five modes: 1047 passed in 128.7 s on 8 threads,
with no fallback. At `tp1-single`, tpch and tpcds, every cell's cost equals stage O's. So do its
`build` and `scan` facts, `estimated=` included, its `fired` fact and its `walled=` and `reordered=`
counts. The verdicts per bench and mode, beside the prototype's (`stages.decided` at the five modes,
the spec's table):

| bench | modes | cells | clusters | reordered | kept | walled | guard prices dearer | budget order |
|---|---|--:|--:|--:|--:|--:|---|---|
| tpch | all five | 48 | 33 | 16 | 16 | 1 (q5) | none | none |
| tpcds | `tp1-single` | 82 | 221 | 127 | 94 | 0 | q54 | q64 `MJ2`, `MJ4` |
| tpcds | `tp1-rowgroup` | 82 | 221 | 131 | 90 | 0 | q54 | the same |
| tpcds | `tp4-single`, `tp4-sized` | 82 | 221 | 134 | 87 | 0 | q52, q54 | the same |
| tpcds | `tp4-rowgroup` | 82 | 221 | 137 | 84 | 0 | q52, q54 | the same |
| pbench | `tp1-*` | 80 | 33 | 0 | 32 | 1 | none | none |
| pbench | `tp4-*` | 79 | 32 | 0 | 31 | 1 | none | none |

The tpch and tpcds rows are the prototype's figures exactly. The prototype's pbench rows hold one
cluster more, kept: 34 and 33 clusters, 33 and 32 kept. `float64-key-join` has a plan golden but no
CPU cell, and its one cluster is the difference. The pinned clusters are tpch q5's `MJ1`,
`lineitem(l_orderkey,l_suppkey)`, and pbench `not-in-correlated`'s `MJ1`.

The command:
`PCK_OPT_KNOBS=order scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core
--test test_cpu_corpus cpu_opt_ -- --nocapture`. The `dark …` lines go to stderr and interleave
with the harness's stdout. A reader of the output finds them by pattern, not by line.

## The planning budget

The counts per bench and mode and the bounds are in `llm-wiki/artifacts/join-order/budget.md`. The
maxima are 552 footer reads (tpcds q14), 13,293 estimator calls (tpcds q64) and 313 pairs (tpcds
q85). The bounds are 5,520 and 132,930, and the pairs keep 10,000. tpch q2 at `tp1-single` logs
`budget footers=92 estimates=27`, the figures of `order_logs_q2_s_order_and_plans_the_ordered_tree`.
The facts sort by kind, so `budget` comes first after the header.

## The device

The 36 cases of `src/tests/gpu_tests/order_cases.rs` and the device entry in `corpus_gpu.rs`
type-check with `cargo check --features gpu -p peacockdb-core --lib --tests`. The FFI's build
script skips cmake for that check, since `cargo check` does not link. A planted type error in
`order_cases.rs` fails the same check. Each case holds that the CPU's log reorders a cluster and
holds no fallback.

The pipeline, run 52367618377 on `88bb84c1`, is green with `gpu-tests` on the L40S:
- `gpu_tests::`: 820 passed in 1321 s. The 36 `order_cases` take about 85 s of these.
- `test_gpu_corpus`: 2077 passed in 1531 s.
- The `gpu-tests` job takes 56 of its 150 minutes.

## Times

On 8 threads:
- the conflict cases: 3 in 1.19 s;
- the shapes' answers: 8 in 3.57 s;
- the dark run: 1047 cells in 128.7 s;
- `test_estimate_parity`: 38 in 26.4 s, and 77.7 s on one thread;
- `test_cpu_corpus`: 3574 in 349.9 s;
- `--lib` under `rust-only`: 1798 passed and 2 ignored in 173.3 s.

## Warnings

A build of the CLI warns that `answer`, `read_keys` and `survives` of `optimizer::filters` are never
used. The order's code holds none of the three, and master's build warns the same.
