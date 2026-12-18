# clusters: detail

## Departures

### The re-wire check's layer counts

The re-wire check compares equal at all 3,712 joins of the 15 (bench, mode) pairs. Its layer
counts differ from four rows of the table in `clusters.md`, which hold six (bench, mode) cases. The
test asserts the measured counts.

| bench | mode | layer | spec | measured |
|---|---|---|---|---|
| tpch | `tp4-single` | null-key filters | 1 | 4 |
| tpch | `tp4-single` | shuffle coalesces | 0 | 1 |
| tpch | `tp4-single` | shuffle merges | 146 | 148 |
| tpch | `tp4-rowgroup`, `tp4-sized` | null-key filters | 1 | 4 |
| tpch | `tp4-rowgroup`, `tp4-sized` | shuffle coalesces | 0 | 1 |
| tpch | `tp4-rowgroup`, `tp4-sized` | shuffle merges | 89 | 90 |
| tpcds | `tp4-single` | null-key filters | 414 | 416 |
| tpcds | `tp4-single` | shuffle merges | 1168 | 1170 |
| tpcds | `tp4-rowgroup`, `tp4-sized` | null-key filters | 414 | 416 |
| tpcds | `tp4-rowgroup`, `tp4-sized` | shuffle merges | 600 | 601 |

The cause is the same at each row. The derivation counted only the joins whose keys parse as
`\w+@\d+`. Five joins of the tp4 goldens have a key of another shape, each a computed column:

| bench | query | key | null-key filters |
|---|---|---|---|
| tpch | q15 | `max(revenue0.total_revenue)@0` | both sides |
| tpch | q2 | `min(partsupp.ps_supplycost)@0` | the build |
| tpcds | q8 | `` `substr(v1.ca_zip,Int64(1),Int64(2))`@1 ``, `` `substr(store.s_zip,Int64(1),Int64(2))`@3 `` | both sides |
| tpcds | q2 | `` `z.d_week_seq2 - Int64(53)`@8 `` | none |
| tpcds | q59 | `` `x.d_week_seq2 - Int64(52)`@9 `` | none |

The three skipped filters of tpch and the two of tpcds are the difference in null-key filters.
`drop_null_keys_below_shuffle` makes each of them again. The extra shuffle coalesce and merges lie
directly below these filters.

### The filters both tests read through

The spec gives 1,356. The engine's counts are these, over the 7,424 hash join sides:
- `unwire` takes off 1,371 null-key filters: tpch 12, tpcds 1,248 and pbench 111.
- The finder reads through 1,350 of them by the exact test, at the joins it admits.
- The looser test alone reads through 0 more.
- The other 21 lie on `LeftMark` joins, which are walls: tpcds 4 and pbench 3 at each `tp4-*` mode.

The spec's 1,356 is the sum of its table's null-key column over the 15 cases: 3, 1,242 and 111. The
1,371 adds the 15 filters of the computed-key joins above: tpch 3 and tpcds 2, at three modes each.
The finder's 1,350 is the 1,371 less the 21 on `LeftMark` walls.

### Other departures

- The re-wire check also asserts the number of clusters per (bench, mode): tpch 33, tpcds 221,
  pbench 34 at `tp1-*` and 33 at `tp4-*`. Without it, a finder that finds nothing passes the
  numbering check.
- `Cluster` holds the filters that rule R's step 2 reads, as `filters`. The spec's field list does
  not have it.
- `optimizer::estimate::tests` reaches the toy dataset through a private `use` of
  `crate::optimizer::tests::toy`, not a re-export. A re-export would make a path to the estimate
  from cluster code that the layout guard does not see.
- The residual and one-row cases of the prototype assert only the cluster's part: its relations,
  edges and lift. Two checks of the written order go to join-order:
  `plan_text(ordered(root, stats, 1)[0]) == plan_text(root)` at `test_multijoin.py:479` and `:493`.
  Their ports here are `a_residual_reading_a_one_row_relation_keeps_the_wall` and
  `a_key_reading_a_one_row_relation_keeps_the_wall`.
- The spec's `the_empty_component_keeps_the_written_tree` is now
  `without_order_the_written_tree_is_kept`. With `order` on, the component is no longer empty.
- `peacockdb/tests/cli.rs` writes its `asked` line as `cluster=MJ1`, the key the writer prints. The
  spec re-keys only `stats/tests/composites.rs`.
- There are 96 new cases, not 94. Two engine cases were added. A cluster of 64 relations is found.
  A name in a `lacks` value has its spaces and `=` signs written as `_`.

## Planted skips

Each `unwire` step was skipped in turn, and `planner::tests::rewire::tpcds_tp4_rowgroup` run. Each
plant turned the case red. A layer vector lists, in order: joins, build coalesces, join merges,
shuffles, null-key filters, shuffle coalesces and shuffle merges.

| step skipped | red by | layers measured |
|---|---|---|
| 1, the build's coalesce | the layer counts | `[623, 0, 6, 586, 343, 31, 450]` |
| 2, the join's merges | the layer counts | `[623, 609, 0, 1160, 416, 36, 593]` |
| 3, the emit | the re-wired tree | - |
| 4, the null-key filter | the re-wired tree | - |
| 5, the shuffle's coalesce | the layer counts | `[623, 609, 11, 1170, 416, 0, 560]` |
| 6, the shuffle's merge | the re-wired tree | - |

The expected counts are `[623, 609, 11, 1170, 416, 41, 601]`. Steps 1, 2 and 5 make a layer that
the wiring makes again, so only the counts see their skip.

## The dark run

`PCK_OPT_KNOBS=order` over the CPU opt cells: 1,047 cells passed in 173 s, with no fallback. The
table gives the `cluster` facts per mode, the same at each mode of a bench.

| bench | cells per mode | clusters | expected | pinned |
|---|---|---|---|---|
| tpch | 48 | 33 | 33 | 0 |
| tpcds | 82 | 221 | 221 | 0 |
| pbench `tp1-*` | 80 | 33 | 34 | 0 |
| pbench `tp4-*` | 79 | 32 | 33 | 0 |

pbench is one short at each mode. The expected counts come from the plan goldens, and
`float64-key-join` has a plan golden but no CPU cell (`tests/common/corpus_cases.inc:399`). Its one
cluster is the difference. The re-wire check, which reads the plan goldens, finds 34 and 33.

The command:
`PCK_OPT_KNOBS=order scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core
--test test_cpu_corpus cpu_opt_ -- --nocapture`.

## Times

- `test_estimate_parity` before this change: 29 passed in 27.75 s on 12 threads. After: 32 passed in
  27.1 s on 12 threads, 25.9 s on 8 and 74.1 s on one. Runs on 12 threads took from 27.1 s to
  30.5 s, so the cluster comparison adds at most about 3 s.
- The re-wire check: 15 cases in 27.1 s on 12 threads and 107.5 s on one. The spec estimated about
  19 s for the 15 cases from the planning time alone. The comparison costs the rest. With the two
  equality checks skipped, the tpcds `tp4-rowgroup` case takes 2.4 s, not 24.0 s. Each join prints
  its whole subtree as `{:#?}` and as plan text, so a nested join is printed again at each join
  above it.
- `--lib` under `rust-only`: 1543 passed and 2 ignored in 135.9 s.
