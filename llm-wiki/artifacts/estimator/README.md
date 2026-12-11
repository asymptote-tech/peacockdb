# estimator: measurements

What `optimizer::estimate` was held to against the exec-model prototype's reference, at sf1, and
what it costs. The figures come from `peacockdb-core/tests/test_estimate_parity.rs`, run with
`--nocapture --test-threads=1` in the cargo test profile (optimized, with debug info). The two
TSVs are its printed rows below a header line; cargo prints a test's first row after its
`test <name> ... `, which the `sed` takes off:

```sh
scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core \
    --test test_estimate_parity -- hll --nocapture --test-threads=1 \
  | sed -E 's/^test [a-z_]+ \.\.\. //' | grep -P '^tp(ch|cds)\t'
```

gives every row of `hll-against-exact.tsv` below its header line, byte for byte; `-- soundly` in
place of `-- hll`, and `grep -P '^(pbench|tpch|tpcds)\t'`, gives those of `estimate-time.tsv`, with
this run's times.

## Parity

Every node line of stage F's `<mode>.ordered.txt` compared byte for byte with the engine's
rendering, each node's number of default marks against its `  default` lines, the sections the
reference skips as refused against the planner's refusals, and every OF section's
`guard … written=` against the written plan's C_out. **No difference at any mode, in either
bench; no named difference.**

| bench | mode | node lines | default lines | refused | OF guards |
|---|---|--:|--:|--:|--:|
| tpch | tp1-single | 587 | 104 | 0 | 48 |
| tpch | tp1-rowgroup | 587 | 104 | 0 | 48 |
| tpch | tp4-single | 1,045 | 175 | 0 | 48 |
| tpch | tp4-rowgroup | 964 | 173 | 0 | 48 |
| tpch | tp4-sized | 964 | 173 | 0 | 48 |
| tpch | **all** | **4,147** | **729** | **0** | **240** |
| tpcds | tp1-single | 3,664 | 633 | 17 | 82 |
| tpcds | tp1-rowgroup | 3,664 | 633 | 17 | 82 |
| tpcds | tp4-single | 7,109 | 1,193 | 17 | 82 |
| tpcds | tp4-rowgroup | 6,499 | 1,170 | 17 | 82 |
| tpcds | tp4-sized | 6,499 | 1,170 | 17 | 82 |
| tpcds | **all** | **27,435** | **4,799** | **85** | **410** |

The 17 tpcds refusals per mode are 13 window functions the planner refuses and 4 queries
DataFusion refuses before it. A planted difference — a figure, a mark count, C_out, a node too
few, a refusal on one side — is found by the target's own cases, and the estimator's default
selectivity moved from 0.2 to 0.21 turned tpch at `tp1-single` red with 67 differences.

## The sweep

Every tpch, tpcds and pbench plan at the five modes, with and without the samples: every plan the
planner accepts estimates, every figure and width finite and not negative, every NDV at most its
node's rows, every NULL share in [0, 1], its nodes placed in a post-order. pbench plans 83 queries
at the tp1 modes and 82 at tp4.

## Exact against HyperLogLog counts

`hll-against-exact.tsv`: the same rendering over the sf1 `.hll.json` sidecars, with the samples,
one row per node whose figures differ from the exact sidecar's, each differing figure as
`exact>hll`. Not judged; for `order-on`'s HyperLogLog pass.

| bench | mode | nodes that differ | of queries |
|---|---|--:|--:|
| tpch | tp1-single, tp1-rowgroup | 251 each | 32 |
| tpch | tp4-single | 455 | 32 |
| tpch | tp4-rowgroup, tp4-sized | 441 each | 32 |
| tpcds | tp1-single, tp1-rowgroup | 1,072 each | 69 |
| tpcds | tp4-single | 2,287 | 69 |
| tpcds | tp4-rowgroup, tp4-sized | 2,205 each | 69 |

Over the five modes the differing figures are NDVs at 1,769 tpch and 8,043 tpcds nodes, rows at
912 and 4,673, NULL shares at 55 and 200; no width differs.

## Time

`estimate-time.tsv`: one estimate of each sf1 plan that plans, with the samples, in microseconds.
A bench's footer cache is shared across its plans at one mode, so a plan's time includes reading
the footers no earlier plan read.

| bench | mode | plans | total ms | median µs | 90th µs | slowest |
|---|---|--:|--:|--:|--:|---|
| tpch | tp1-single | 48 | 22.7 | 244 | 818 | 7,085 (aggregate-groupby, the first) |
| tpch | tp1-rowgroup | 48 | 17.7 | 268 | 842 | 2,013 (aggregate-groupby) |
| tpch | tp4-single | 48 | 18.5 | 266 | 848 | 2,088 (aggregate-groupby) |
| tpch | tp4-rowgroup | 48 | 17.8 | 224 | 819 | 1,983 (aggregate-groupby) |
| tpch | tp4-sized | 48 | 17.8 | 225 | 851 | 2,103 (aggregate-groupby) |
| tpcds | tp1-single | 82 | 49.8 | 443 | 1,017 | 4,875 (q10) |
| tpcds | tp1-rowgroup | 82 | 50.9 | 444 | 1,030 | 3,991 (q10) |
| tpcds | tp4-single | 82 | 55.5 | 484 | 1,253 | 3,808 (q10) |
| tpcds | tp4-rowgroup | 82 | 54.4 | 504 | 1,010 | 3,809 (q10) |
| tpcds | tp4-sized | 82 | 55.9 | 494 | 1,298 | 5,115 (q10) |
| pbench | tp1-single | 83 | 7.2 | 74 | 104 | 877 (anti-null-preserved-condition) |
| pbench | tp1-rowgroup | 83 | 6.8 | 73 | 99 | 608 (anti-null-preserved-condition) |
| pbench | tp4-single | 82 | 7.8 | 79 | 136 | 744 (anti-null-preserved-condition) |
| pbench | tp4-rowgroup | 82 | 8.8 | 93 | 144 | 625 (anti-null-preserved-condition) |
| pbench | tp4-sized | 82 | 8.2 | 84 | 158 | 632 (anti-null-preserved-condition) |
