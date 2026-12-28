# join-order: the planning counts at sf1

The planning budget's three counts (`join-order.md`, "The planning budget"), measured by the dark
run with `PCK_OPT_KNOBS=order` over the CPU opt cells at five modes. A row is one bench at one
mode:
- footer reads and estimator calls are counted per query, from its `budget` fact;
- pairs are DPhyp's, counted per cluster from its `cluster` fact. The budget orders, tpcds q64's
  `MJ2` and `MJ4` at `pairs=over`, are left out of the pairs columns.

| bench | mode | queries | footers, max (query) | median | p90 | sum | estimates, max (query) | median | p90 | sum | clusters | pairs, max (query) | median | p90 | sum |
|---|---|--:|---|--:|--:|--:|---|--:|--:|--:|--:|---|--:|--:|--:|
| tpch | `tp1-single` | 48 | 92 (q2) | 11.5 | 54 | 969 | 38 (q8) | 2 | 21 | 265 | 33 | 116 (q8) | 4 | 49 | 448 |
| tpch | `tp1-rowgroup` | 48 | 92 (q2) | 11.5 | 54 | 969 | 38 (q8) | 2 | 21 | 265 | 33 | 116 (q8) | 4 | 49 | 448 |
| tpch | `tp4-single` | 48 | 92 (q2) | 11.5 | 54 | 969 | 38 (q8) | 2 | 21 | 265 | 33 | 116 (q8) | 4 | 49 | 448 |
| tpch | `tp4-rowgroup` | 48 | 92 (q2) | 11.5 | 54 | 969 | 38 (q8) | 2 | 21 | 265 | 33 | 116 (q8) | 4 | 49 | 448 |
| tpch | `tp4-sized` | 48 | 92 (q2) | 11.5 | 54 | 969 | 38 (q8) | 2 | 21 | 265 | 33 | 116 (q8) | 4 | 49 | 448 |
| tpcds | `tp1-single` | 82 | 552 (q14) | 70 | 156 | 7,352 | 13,293 (q64) | 17 | 62 | 15,167 | 219 | 313 (q85) | 4 | 35 | 3,946 |
| tpcds | `tp1-rowgroup` | 82 | 552 (q14) | 70 | 156 | 7,368 | 13,293 (q64) | 17 | 62 | 15,168 | 219 | 313 (q85) | 4 | 35 | 3,946 |
| tpcds | `tp4-single` | 82 | 552 (q14) | 70 | 156 | 7,352 | 13,293 (q64) | 17 | 62 | 15,167 | 219 | 313 (q85) | 4 | 35 | 3,946 |
| tpcds | `tp4-rowgroup` | 82 | 552 (q14) | 70 | 156 | 7,368 | 13,293 (q64) | 17 | 62 | 15,168 | 219 | 313 (q85) | 4 | 35 | 3,946 |
| tpcds | `tp4-sized` | 82 | 552 (q14) | 70 | 156 | 7,352 | 13,293 (q64) | 17 | 62 | 15,167 | 219 | 313 (q85) | 4 | 35 | 3,946 |
| pbench | `tp1-single` | 80 | 18 (topk-over-joined-union) | 7.5 | 9 | 558 | 6 (not-in-correlated) | 1 | 2 | 117 | 33 | 7 (not-in-correlated) | 1 | 1 | 39 |
| pbench | `tp1-rowgroup` | 80 | 18 (topk-over-joined-union) | 7.5 | 9 | 558 | 6 (not-in-correlated) | 1 | 2 | 117 | 33 | 7 (not-in-correlated) | 1 | 1 | 39 |
| pbench | `tp4-single` | 79 | 18 (topk-over-joined-union) | 7 | 9 | 546 | 6 (not-in-correlated) | 1 | 2 | 115 | 32 | 7 (not-in-correlated) | 1 | 1 | 38 |
| pbench | `tp4-rowgroup` | 79 | 18 (topk-over-joined-union) | 7 | 9 | 546 | 6 (not-in-correlated) | 1 | 2 | 115 | 32 | 7 (not-in-correlated) | 1 | 1 | 38 |
| pbench | `tp4-sized` | 79 | 18 (topk-over-joined-union) | 7 | 9 | 546 | 6 (not-in-correlated) | 1 | 2 | 115 | 32 | 7 (not-in-correlated) | 1 | 1 | 38 |

The p90 is the nearest rank. pbench `tp4-*` has one query fewer than `tp1-*` in the CPU corpus.

## The bounds

| count | sf1 maximum | bound | constant |
|---|--:|--:|---|
| footer reads per query | 552 (tpcds q14) | 5,520 | `MOST_FOOTERS` |
| estimator calls per query | 13,293 (tpcds q64) | 132,930 | `MOST_ESTIMATES` |
| DPhyp pairs per cluster | 313 (tpcds q85) | 10,000 | `max_pairs` |

The footer and estimator bounds are ten times the sf1 maximum. The constants are in
`peacockdb-core/src/optimizer/order/optimize.rs`. The pairs keep DPhyp's 10,000. No cluster lies
between 313 pairs and the budget, so the bound parts tpcds q64's two clusters from every other.

A footer read counts a decode and a cache hit alike, so a table read again counts again. The
prototype's footer figures count distinct tables (7, 13 and 3), and are not these.
