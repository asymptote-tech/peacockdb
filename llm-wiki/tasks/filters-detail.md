# filters — detail

## Routing

- Branch `ENS-filters`, on the merge of `build-gate`, `table-stats`, `prototype-probe` and
  `key-stats`.
- CPU only, through `scripts/build-test.sh`, with the sf1 datasets linked in. The device tests
  compile here, and they run on a GPU.

## What is built

- `stats::scalar_as_i128(value, declared)` gives a footer bound in the key summary's units. It
  gives `None` where the scalar is NULL, not of the declared type, or of a type with no summary. A
  decimal of the declared scale is read at the declared precision. It converts through
  `executor::key_value`, so `executor::value_as_i128` and `executor/key_values.rs` are gone.
- The footer reader gives no bound where the footer does not mark one exact. parquet 54.2.1 reads
  the flags for `BYTE_ARRAY` and `FIXED_LEN_BYTE_ARRAY` only, and reads an absent flag there as
  inexact. No load column of tpch or tpcds is a decimal above 18 digits, so no corpus key is
  stored as fixed-length bytes.
- The catalog's range check declares a dictionary hint's value type, because its footer bounds
  are of that type.
- `optimizer/filters/` holds three modules:
  - `candidates.rs`: the candidates, with check 4 gated by `key_type_has_summary`;
  - `survival.rs`: the ordered test and survival;
  - `in_flight.rs`: the observer made before the run, its `RunObserver` impl for every
    `B: KeyReader`, and its answer at a `BuildDone`.

  `InFlight` and `LoaderOrdinals` are declared in `optimizer/mod.rs`, and the three fact kinds
  are in `optimizer/log.rs`. `InFlight::agrees` holds the facts to the run's counts.
- The CPU opt cell (`test_support/corpus.rs`, `run_switched`) runs through `run_observed` with
  `InFlight` when its knobs turn `filters` on.
  - Its `FooterCache` serves the planner and the observer.
  - After the run, the facts must agree with the counts, and they go into the log.
  - A cell with `filters` off still asserts that the run observed nothing.
- The device has one opt entry, `corpus_gpu::run_on_the_device`, which takes the knobs from its
  caller. The device opt cell calls it with the variant's knobs. `test_support::switched_on_the_device`
  calls it with `filters` on, over a `FooterCache` of its own. `switched_on_the_cpu` is its CPU
  counterpart.
- `test_support/dark.rs` holds the dark run's helpers, moved out of `corpus.rs`, and the
  `dark cost` line.
- `test_support/stage_f.rs` compiles in the 20 reference files and compares one query. The dark
  branch of `cpu_variant_case` calls it only when the switches are exactly `filters`.
- `tests/filter_plans.rs` builds plans by hand over parquet files, for the `filters` unit tests and
  the device tests. `tests/parquet.rs` writes crafted files and rewrites footers, for the `stats`
  and `filters` tests.
- `tests/loader_ordinals.rs` checks the written ordinals against every section of the 15 plan
  goldens.
- `tests/filters.rs` is the matrix: pruned equals unpruned.
- `tests/gpu_tests/filters_cases.rs` holds the spec's device table and the device key reader
  failure.

## Subtle points

- `InFlight` holds no `PlanIndex` and no `FooterCache`. Every footer is read inside `new`, and
  each candidate keeps its planned groups and their bounds as `i128`. A `BuildDone` needs only
  the candidates, each join's build side and every load's ordinal, all made in `new`.
- A no-candidate test points the probe load at a file that does not exist and expects
  `Ok(vec![])`. If a check were skipped, the footer would be read, which is an `Err`. So the test
  also shows that the check runs before any footer is read. A float key's test is one of them.
- `parity` drops a `DIFFERENCES` field from the `build`, `scan` and `fired` facts alike.
- A deliberate key reader error is an observer made for one plan and run on another. Its
  candidate reads build column 1 of a build that has one column. The CPU test is in
  `optimizer/filters/tests/run.rs`, and the device test is in `filters_cases.rs`.
- The allows on `InFlight`, `LoaderOrdinals` and the fact constructors are
  `cfg_attr(not(feature = "test-support"), allow(dead_code))`, because their caller is the
  corpus's opt cell. `mod stage_f` has no allow, and `InFlight::held` is read by the device tests
  alone.

## The matrix

`tests/filters.rs` runs 28 queries at `tp1-single` and `tp4-single` over five written tables:
- `fact`: keys 0 to 399 in 8 row groups, every 25th NULL, and `v` the keys in another order;
- `mid`: 0 to 199 in 4 row groups;
- `big`: the even keys 0 to 1598 in 16 row groups, and `v` 0 to 799;
- `dim`: 100 to 139 in 8 row groups of 5;
- `dim_nulls`: `dim` with every fourth key NULL.

`dim` has groups of 5, so two of them stay after `v < 10`. The planner drops a group by its
footer before the run, and one group of 20 holds every row below `v` 10.

- Each of the nine join types joins `fact` to `dim` in one case. The build key appears with NULL
  and without NULL, and the probe keys hold NULL.
- 16 cases put an inner join to `dim` over a lower join that reads `fact`:
  - `fact` on the lower join's probe side: `Inner`, `Left`, `Right`, `Full`, `RightSemi`,
    `RightAnti`;
  - `fact` on the lower join's build side, against the larger `big`: `Inner`, `Left`, `Right`,
    `Full`, `LeftSemi`, `LeftAnti`, `LeftMark`;
  - a NULL-equal lower join as the inner join's build, and one on its probe side.
- The rest are a NULL-equal candidate, an empty build and a build with NULL keys.

The build-side cases join `fact.v` to `big`, and the candidate key is `fact.k`. A lift into the
wrong side then prunes `big` on another column, and the answer changes. Where the lower join keeps
`big`'s rows, the answer also carries a `big` column.

In the NULL-equal probe case, `dim` comes first in the SQL. With the lower join first, the
planner makes the lower join the build, and the case has no candidate.

`lower_null_equal_build` and `lower_anti` read `mid` below `v` 105 alone. In the first, the build's
keys then stop below 105, so the `dim` group of keys 105 to 109 goes. In the second, keys 105 to
109 pass the anti join and meet `dim`. Over all of `mid`, which holds every key from 0 to 199, the
first would prune nothing and the second would answer no row.

Each case asserts the plan's hash joins, equal answers with and without the observer, agreeing
counts, and a prune or none.

The check of the matrix, by three mutations, each one run at both modes and then restored:

| mutation | cases that went red at both modes |
|---|---|
| survival step 3 turned around (`max > least`) | 23 of 28: all but `right`, `full`, `fact_not_exists`, `null_equal` and `empty_build` |
| the lift sends a build column to the probe child | the 7 build-side cases and `lower_null_equal_probe` |
| survival keeps no group that has bounds | the same 23 as for step 3 |

The four cases with no candidate stay green under every mutation of survival. `empty_build`
drops every group before step 3. Their guards are the candidate tests in
`optimizer/filters/tests/`.

## The dark run

The run was `PCK_OPT_KNOBS=filters` over the CPU corpus's opt cells at the five modes: 1047
cells, all green, with parity. No field differs from stage F, so `DIFFERENCES` is empty.

The compared facts and the `fired` sums equal stage F's reference at every mode:

| dataset | `build` facts | `scan` facts | `filters` | `pruned` |
|---|--:|--:|--:|--:|
| tpch | 84 | 164 | 3 | 0 |
| tpcds | 661 | 1541 | 163 | 149 |

The byte totals are Σ opt `peacockdb_cost` over Σ written. They are taken over the queries
stage F prices: 48 tpch and 82 tpcds, each of them an opt cell.

| dataset | mode | engine | stage F |
|---|---|--:|--:|
| tpch | each of the five | 1.000 | 1.000 |
| tpcds | `tp1-single` | 0.549 | 0.549 |
| tpcds | `tp1-rowgroup` | 0.550 | 0.550 |
| tpcds | `tp4-single` | 0.498 | 0.498 |
| tpcds | `tp4-rowgroup` | 0.498 | 0.498 |
| tpcds | `tp4-sized` | 0.497 | 0.497 |

Every pbench cell fired `filters=0 pruned=0`.

## Hand-offs

- `probe-first` reuses the admission, the lift, the ordered test and survival. `candidates` and
  `survival` are private modules of `optimizer::filters`, so their `pub(crate)` functions are not
  reachable from a sibling module. `probe-first` must make the two modules reachable.
- `filters-on` takes the `DIFFERENCES` list in `stage_f.rs` and the facts in the opt cell's log on
  both backends.
- `join-order` adds `estimated=` to the `build` fact (design, section 3.4).
- `gpu-session` makes the observer after planning, with `InFlight::new` and a `&FooterCache`.

## The device run

The pipeline's `gpu-tests`, by a dispatch on f0dc887f (run 50282352138), ran `gpu_tests::`: 782
passed and 2 failed. That is 784 cases, the count `build-test.md` gives. The VM was then
preempted, so the rest of the L40S list did not run. The two failures were
`tpcds_q39_at_tp1_single_prunes` and `tpcds_q39_at_tp4_single_prunes`. Each was one float
cell that differed from the CPU's written answer in the last digit, for example
`1.1285483279713715` against `1.1285483279713713`.

The cause: `answers_meet` held every cell exact. q39's line declares `golden(no_sort,
approx_std)`, so the device corpus holds q39's cells within `STDDEV_TOLERANCE` (1e-11). The device
sums floats in another order. `answers_meet` now holds each cell by the class the query's line
declares, which `device_answer::declared_class` reads off the binary's `CorpusDeclaration`s.
`peacockdb-core/src/tests/corpus_lines.rs` declares every line of `corpus_cases.inc` in the crate's
test binary. The other queries of `filters_cases`, and q13 and q85 of the prune cases, declare
`exact`, as the device corpus holds them.

## Open

- `filters_cases` on a device with the class fix, and the rest of the L40S list.
- The time `filters_cases` adds to `gpu-tests` is not measured.
- The pipeline on the final commit, with `gpu-tests` by a dispatch.

## Evidence

CPU, in the build image, through `scripts/build-test.sh`:
- Bar item 1, the rules, the crafted footers, the matrix, the loader ordinal and the failures:
  `--features rust-only -p peacockdb-core --lib`, 1497 passed and 2 ignored. Within it,
  `optimizer::filters::tests` 49, `tests::filters` 2, `tests::loader_ordinals` 3,
  `stats::tests` 45 and `test_support::stage_f::tests` 9.
- Bar items 2 and 3, the dark run: `PCK_OPT_KNOBS=filters` over the `cpu_opt_` cells of
  `--test test_cpu_corpus`, 1047 passed with parity ("The dark run").
- Bar item 5, every golden the same:
  - `--test test_cpu_corpus`: 3574 passed, and no file under `testdata/` changed;
  - `cpu_opt_` with the default knobs: 1047 passed;
  - `--test test_corpus_goldens`: 70 passed;
  - `cost-report --test test_source_formatting`: 61 passed.
- The device tests: `--gpu --build --no-release-bench` builds and stages them with no warning.
