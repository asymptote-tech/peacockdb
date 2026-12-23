# Upgrade from DataFusion 45 to DataFusion 56

Written on 2026-12-23. Tickets: [`tickets/df-upgrade.md`](../tickets/df-upgrade.md).

## The question

peacockdb plans its queries with DataFusion 45.0.0. The latest release is 56.0.0, published on
2026-11-24. This report says what the upgrade needs, what it fixes, and what it can break.

## How the numbers were made

There were two experiments, both outside the repo. No upgraded engine has run a query.

The **trial build** is a copy of commit `135cbe82` with DataFusion 56 and arrow 60. A stub replaced
the murmur3 crate. `cargo check` then read the library of `peacockdb-core`, without its tests.

The **plan probe** is a small program that plans or runs SQL with DataFusion alone. One build uses 45
and one uses 56. It planned the 221 queries of tpch, tpcds and pbench at sf1, at one and at four
target partitions (**tp1** and **tp4**). It has none of our session rules, `NullAwareNotIn` included.
The clickbench queries were not planned.

"Measured" below means one of these two experiments. "Published" means DataFusion's upgrade guide.
"Read" means read in source code and not run.

## What the code needs

**Toolchain.** DataFusion 56 needs Rust 1.95 (published). The build image has 1.99.

**Compile errors.** The trial build stopped at 53 errors (measured). `ParquetExec` and `as_any` no
longer exist, some constructors take one more argument, and 9 errors are matches without
`RightMark`. The count is a lower bound: the compiler did not reach its later passes or the tests.

**murmur3.** The CPU engine assigns rows to its parallel lanes with `datafusion-comet-spark-expr`,
whose last release needs DataFusion 49. `datafusion-spark` 56.1.0 has a murmur3 too, but it hashes a
wide decimal by its shortest byte form. Our CPU engine widens every decimal key to 38 digits, and the
device hashes 16 bytes. The two engines would then disagree on every decimal key (read). The fix is
to copy the hash code of Comet 0.6.0 into the repo: two files, 698 lines, Apache-2.0.

**`RightMark`** ([#241 (RightMark on DF 49)](../tickets/df-upgrade.md#t241)). A mark join adds a
column that says whether a row has a match. `RightMark` marks the rows of the right input, and we have
only `LeftMark`. DataFusion 56 plans `RightMark` in tpcds q10 and q45 and in pbench
`finish-without-probe` (measured). The planner, the wire format and the C++ join session need it.

**Repeated grouping sets** ([#228 (DF 55 grouping id)](../tickets/df-upgrade.md#t228)). A grouping
set listed twice now keeps its own rows: the ticket's query answers 7 rows (measured). The wire needs
one more field, and C++ must read it.

## Where the translator needs care

The translator turns DataFusion's plan into ours. DataFusion 56 puts new facts on nodes it already
reads, and the compiler does not report all of them.

**Limits.** This is a silent fault. DataFusion 56 puts a limit on a `FilterExec`, a `HashJoinExec` or
a `CoalescePartitionsExec`, sometimes with no other limit node (measured). The translator does not
read those three, so a query would answer too many rows. Two examples at tp1:

    select * from lineitem where l_quantity > 0 limit 10
    select c_name, o_orderkey from customer join orders on c_custkey = o_custkey limit 10

None of the 221 queries shows the fault, so it needs tests of its own.

**Null-aware joins.** DataFusion 56 plans `NOT IN` as a join with a `null_aware` flag, which the
translator does not read. `NullAwareNotIn` rewrites `NOT IN` only where the data can hold a NULL. So
tpch q16 and `anti-join` should keep the flag (read). The translator must accept the flag where the
data has no NULL, and refuse it elsewhere.

**Scan expressions.** 13 of the 221 queries compute or rename a column inside the scan (measured), for
example `CAST(l_quantity AS Float64)`. The translator reads a list of column numbers, which 56
removed, so the old code does not compile. The deprecated `file_column_projection_indices()` returns
numbers only, and would drop the expression without an error (read).

## Session options

Two options of DataFusion 56 change many plans. Turn both off for the upgrade, and consider them
later as separate tasks.

- `datafusion.optimizer.enable_dynamic_filter_pushdown` puts run-time filters in the plans of 140
  queries (measured).
- `datafusion.optimizer.enable_physical_uncorrelated_scalar_subquery` puts a new node,
  `ScalarSubqueryExec`, in 10 queries (measured). Off has a cost: a scalar subquery with several rows
  stays a wrong answer, as it is today.

Join plans still change with both options off. A **collected** join gathers its whole left input into
one partition. A **partitioned** join shuffles both inputs. The table counts hash joins at tp4 in the
217 queries that both versions plan, with table statistics on, as in our session (measured).

| DataFusion | collected | partitioned |
|---|---|---|
| 45 | 674 | 113 |
| 56, both options off | 711 | 77 |

Our translator runs a collected join on one lane where its inputs are not shuffled alike
([#140](../tickets/optimizer.md#t140)). So some queries can lose parallelism, and tp4 times need a
comparison before the merge.

## What the upgrade fixes

Each row is one ticket. The results come from the plan probe unless the row says otherwise. "Right"
means the row count of DuckDB 2.0.1 or of the ticket; the values were not compared.

| ticket | on DataFusion 56 |
|---|---|
| [#23 (q27/q72 do not plan)](../tickets/df-upgrade.md#t23) | Both queries plan. The ticket says that an upgrade fixes neither. |
| [#166 (lost LIMIT interval)](../tickets/df-upgrade.md#t166) | Both of its shapes give the right count. For limits inside a `UNION ALL`, 56 gives 13 rows, and 45 gives 16 at tp1 and 40 at tp4. |
| [#247 (DF 45 subquery shapes)](../tickets/df-upgrade.md#t247) | Five of seven shapes give the right count. A scalar subquery with several rows is an error only with its option on. A correlation under a `LIMIT` is still refused. |
| [#257 (IN subquery IS NULL)](../tickets/df-upgrade.md#t257) | DataFusion gives the right count, 14,998. Our session still refuses the query ([#250](../tickets/joins.md#t250)). |
| [#322 (sort below a join)](../tickets/df-upgrade.md#t322) | With a `LIMIT`, the sort stays above the join and the count is right. Without one, the sort still goes below the join, and a device join does not keep that order. |
| [#323 (missing NULL count)](../tickets/df-upgrade.md#t323) | DataFusion reads a missing count as unknown (published). Our own two readers of the count need a test. |

## Verdict

In our judgement this is a task of medium size, and one step from 45 to 56 is enough. The trial found
nothing that blocks it. The most work is likely in the translator, `RightMark` and the review of
changed plans, not in the compile errors.

The order of work:

1. Raise the versions, copy murmur3, and fix the compile errors.
2. Set the two session options.
3. Translate or refuse each limit, null-aware join and scan expression, with a test for each.
4. Add `RightMark` and the grouping-set field to the wire and to C++.
5. Regenerate the committed plans (`testdata/goldens/*/*.plans.txt`, 114,992 lines at `7f044404`) and
   the wire payloads, and review the differences.
6. Run the CPU corpus and the device corpus, and compare tp4 times.

Do the upgrade before chain Q, the port of the optimizer, because chain Q builds on these plans. Its
first task, [`df-guards`](../tasks/df-guards.md), then needs a new scope. Its rule that holds a sort
above a join is still necessary for a sort without a `LIMIT`. Its own reading of NULL counts from the
file footer may not be.

## Glossary

- **collected join**, **partitioned join**: see [Session options](#session-options).
- **plan probe**, **trial build**, **tp1**, **tp4**: see
  [How the numbers were made](#how-the-numbers-were-made).

## Appendix: versions

Each row is one crate, with the version in `Cargo.lock` and the version that DataFusion 56.0.0 needs.

| crate | today | with DataFusion 56 |
|---|---|---|
| `datafusion` | 45.0.0 | 56.0.0 |
| `arrow`, `parquet` | 54.2.1 | 60.1.0 or later |
| `object_store` | 0.11.2 | 0.14.2 or later |
| `sqlparser` | 0.53.0 | 0.63 |

Sources: the crates.io index, and the upgrade guides for 46 to 56 under
`docs/source/library-user-guide/upgrading/` in the `apache/datafusion` repository at tag `56.0.0`.
