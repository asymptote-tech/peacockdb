# Two DataFusion readings the planner stops trusting

Kind: production

DataFusion 45 moves a sort below a join, and parquet 54.2.1 reads a missing NULL count as zero. Each
gives a wrong answer to a plain query of the right shape today, through the CLI and in the cpu
oracle alike, though no committed answer is wrong: no corpus plan has a sort below a join, and every
committed file records its NULL counts. This task guards both in our planner, as `NOT IN` is guarded
(#80, `architecture.md`, "What the planner rewrites"). It opens chain Q
(`optimizer-port-design.md`, section 8), whose later rules reorder GpuNode trees after DataFusion's
rules have run and so do not meet the first; a rule that ever reorders at DataFusion's level would.

## A sort stays above a join (#322)

`EnforceSorting` pushes a sort requirement below a join whose probe order DataFusion keeps: a
`HashJoinExec` (`handle_hash_join`, `sort_pushdown.rs:627`) or a `NestedLoopJoinExec`
(`handle_custom_pushdown`, line 314), for `Inner`, `Right`, `RightSemi` and `RightAnti`, and it
carries the sort's `fetch` down with it (line 127). With a `fetch`, the probe is cut to its first
rows before it is matched: over tpch sf1, `select * from customer join orders on c_custkey =
o_custkey where c_nationkey = 1 order by o_orderkey limit 10` answers 0 rows of 10 at one partition,
in DataFusion and in the engine, and is refused at four. Without a `fetch`, the answer is right on
the CPU and out of order on the device, whose joins keep no order (`test_support/order_hazard.rs`).
At four partitions the same happens once `parallelize_sorts` removes the `CoalescePartitionsExec`
between the sort and the join (`enforce_sorting/mod.rs:260`); through a union, `is_union` (line 244)
pushes the requirement into each child and on below its join.

- **The barrier.** `build_session_state` (`lib.rs`), which builds the session of the engine and of
  the oracle, gets one physical rule ahead of `EnforceSorting`: an identity `ProjectionExec`
  directly above every `HashJoinExec` and `NestedLoopJoinExec` of those four join types, whatever
  stands above it. A projection stops the pushdown (`pushdown_requirement_to_children` returns
  `None` for it, line 287), and `ProjectionPushdown`, which runs right after `EnforceSorting`,
  drops an identity projection or merges it into the select list above. So a plan the pushdown did
  not touch leaves DataFusion as it does today.
- **What needs nothing.** `CrossJoinExec` keeps no order. A `FilterExec`, `RepartitionExec` or
  `ProjectionExec` already stops the pushdown. A limit without a sort is pushed only where it is
  exact, and a subquery's own `ORDER BY … LIMIT` is below its join by the query's text and stays
  there. Sorts that `EnforceSorting` adds itself (windows, ordered aggregates) do not exist when the
  rule runs; windows are refused today (#143).
- **The cost.** Where the pushdown was right (a sort without `fetch` on the CPU, a `Right` join's
  probe-side TopK), it no longer happens: the sort runs over the join's output.

## A missing NULL count is unknown (#323)

parquet 54.2.1 turns a column chunk's missing thrift `null_count` into `Some(0)`
(`file/statistics.rs:128-142`). Two readers trust it:
- `planner/parquet_nulls.rs::nulls_possible`, through `parquet_meta.rs` and `column_may_hold_null`,
  which decides the `NOT IN` rewrite (#80) and the off-spine `IN` refusal (#250): over such a file a
  `NOT IN` whose subquery column holds a NULL becomes an anti join and answers rows where SQL
  answers none;
- `translator/scan_mapping/rowgroup_prune.rs:69`, whose `null_counts` come from
  `StatisticsConverter::row_group_null_counts`: `c IS NULL` prunes to `c_null_count > 0` and drops
  exactly the row groups that hold the NULLs. DataFusion's own `ParquetExec` prunes alike, so the
  oracle agrees.

- **One footer reading.** One function reads a file's footer tail once and decodes it twice:
  `ParquetMetaDataReader::decode_metadata` for what the readers use today, and
  `parquet::format::FileMetaData` (with a direct `thrift = { version = "0.17", default-features =
  false }`, unified with parquet's) for whether each chunk records `statistics.null_count`. A chunk
  that records none is possibly NULL in `nulls_possible`, and a null entry in `null_counts`, so the
  pruning predicate keeps its group. Every reader of a NULL count takes this function;
  `table-stats`' footer reader will too.
- **The crafted file** is built at test time by a helper in `test_support`: written by the parquet
  crate with statistics, then its footer rewritten with `null_count` absent through
  `parquet::format` and thrift's compact protocol. A test checks that its footer has statistics and
  no `null_count`, so the tests below cannot pass on an ordinary file.

## The corpus lines

Six pbench lines, `duckdb(no_sort, exact)`, CPU and device cells at five modes. pbench is not timed
at sf40, so none of them joins the benchmark list. Each `ORDER BY` is unique over its answer and
reads the probe side only, and each select list is exactly its join's output with the build side
written first: a projection between the sort and the join, from a select list that drops a column
or from `JoinSelection` swapping the inputs, stops the pushdown, and the line would show nothing.
`dim` is filtered to one row per key (`d_id % 40 = 1` keeps `d_k` 0, 20, 40, …), so a `fact` row
matches at most once.

| line | query | DataFusion 45 without the barrier, 1 / 4 partitions |
|---|---|---|
| `topk-below-join` | `SELECT d_k, d_name, f_id, f_k FROM dim JOIN fact ON d_k = f_k WHERE d_id % 40 = 1 ORDER BY f_id LIMIT 10` | 1 / 5 rows of 10 |
| `topk-below-semi-join` | `SELECT f_id, f_k FROM fact WHERE f_k IN (SELECT d_k FROM dim WHERE d_id % 40 = 1) ORDER BY f_id LIMIT 10` | 1 / 5 |
| `topk-below-anti-join` | `SELECT f_id, f_k FROM fact WHERE NOT EXISTS (SELECT 1 FROM dim WHERE d_k = f_k AND d_id % 40 <> 1) ORDER BY f_id LIMIT 10` | 1 / 6 |
| `topk-below-nl-join` | `SELECT t_v, f_id, f_qty FROM (SELECT t_v FROM tiny WHERE t_id = 7) t JOIN fact ON f_qty > t_v ORDER BY f_id LIMIT 10` | 0 / 10, the sort below the join at both |
| `topk-over-joined-union` | the first line's form twice, `AND f_id < 10000` and `AND f_id >= 10000`, under `UNION ALL … ORDER BY f_id LIMIT 10` | 10 / 10; the sort below each join at 1 partition only: out of order on the device |
| `sort-below-join` | the first line without its `LIMIT` | 3,854 rows, the sort below the join at both: out of order on the device |

Measured with DataFusion 45's own session at one and four partitions over `pbench.sf1`. Our session
adds a logical rule only (`NullAwareNotIn`), which none of these meets. `sort-below-join`'s four
columns stay under the result golden's 256 KiB (`RESULT_GOLDEN_MAX_BYTES`), so its sections hold
rows and not a fingerprint, which sorts before it hashes and cannot see order.

## Scope

- `peacockdb-core/src/lib.rs`; the barrier rule beside `planner/not_in.rs`;
  `planner/parquet_nulls.rs`, `translator/scan_mapping/parquet_meta.rs`,
  `translator/scan_mapping/rowgroup_prune.rs`; `peacockdb-core/Cargo.toml` (`thrift`); the helper
  in `test_support`; tests in `planner/tests/`.
- The six lines in `testdata/pbench-queries/`, their registry rows, goldens and DuckDB results,
  `testdata/report.html`, `peacockdb-core/tests/common/corpus_cases.inc` (written from the
  registry's device cells), `ci_coverage.rs`; their join shapes in `PBENCH_JOINS`
  (`planner/tests/plan_goldens.rs`) and their node-level cases in `PBENCH_SHAPES`
  (`tests/gpu_tests/join_shape_cases.rs`); every count in `build-test.md` the six lines move (the
  DuckDB tier, the oracle census, the order tier, the pbench case counts).
- `llm-wiki/architecture.md`, "What the planner rewrites": a paragraph for the barrier; the `NOT
  IN` paragraph's null-count sentence; under Planning, "row-group pruning, which hangs off
  `ParquetExec` statistics", which now takes our NULL counts.
- Tickets: #322 and #323 close and move to `archive/archived-tickets.md`, as #80 did; `tickets.md`
  loses them from its index and open count. `df-upgrade.md`'s status gains one line: on each
  upgrade, the two upstream checks below say whether the guards can go.

## Constraints

- No committed golden or answer file moves (plan, cpu, cost, device goldens, `mini.result.txt`,
  the DuckDB results) except the new lines'. A moved one is named in the signoff with its cause,
  as the design's section 5.2 allows.
- A rule in the session, not a patch of DataFusion or parquet.
- Always on; nothing depends on the optimizer's switches.

## Verification bar

- **Per line, on DataFusion's optimized plan, at one and four partitions:** without the barrier the
  line shows the fault the table gives it, at the partitions it gives; with it no `SortExec` lies
  below a `HashJoinExec` or `NestedLoopJoinExec` and no identity projection is left.
- **A subquery's own `ORDER BY … LIMIT`** under a join keeps its `fetch` below the join, at one and
  four partitions.
- **The six lines** at five modes: DuckDB's rows on the CPU and on the device (in the dispatch);
  each top-N line its 10 rows, `sort-below-join` its rows in order.
- **NULL counts:** over the crafted file, a `NOT IN` whose subquery column holds a NULL answers no
  rows, and `c IS NULL` answers every NULL row, at one and four lanes; the file's own check holds.
- **Upstream checks**, ordinary tests whose comment says that red means the guard can go:
  `datafusion_45_pushes_a_fetch_below_a_join_without_the_barrier` and
  `parquet_54_reads_a_missing_null_count_as_zero`.
- Every existing golden unchanged; the CPU corpus green; a green dispatch of the pipeline with the
  GPU job on the final commit.

## Signoff

Solved under its constraints: both guards always on, no committed golden or answer moved, only the
six lines added. Departures, none of them a shortcut or bandaid:
- A third reader the spec missed, DataFusion's file statistics (`count(col)` folded from them), is
  guarded by `planner/null_count_format.rs` with `async-trait` and `object_store`, beyond Scope.
- The engine's `count(k)` over the crafted file is checked at tp1 only; tp4 is refused by #267,
  pinned by a `bug_` test.
- Each upstream check names the one reader its red retires, narrower than "the guard can go" here;
  the converter's check cannot redden on parquet 54, whose `from_thrift` already yields the zero.
- `OptimizeAggregateOrder` runs between `EnforceSorting` and `ProjectionPushdown`; the barrier
  holds.
