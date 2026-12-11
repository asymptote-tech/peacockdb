# table-stats: measurements

What `peacockdb analyze` was measured against when it replaced the DuckDB counter, at sf1.

## Format 2 against format 3

`format2-vs-format3.tsv`: every column and set of the format 2 sidecars of tpch and tpcds sf1
(DuckDB's exact `count(DISTINCT)` and mean `strlen`) beside `analyze --exact`'s format 3 count of
the same data. **505 entries, 505 equal**, `ndv` and `avg_bytes` both: tpch's 62 columns and 3
sets, tpcds' 425 columns and 15 sets.

`pbench-duckdb-vs-format3.tsv`: pbench had no sidecar. Its 44 columns counted by DuckDB in the
format 2 way, against `analyze --exact`: **44 equal**, and the prototype's format 3 fingerprint
of each of its five tables equal to the engine's.

## The estimate's error

`estimate-error.tsv`: each column and set of tpch and tpcds sf1, its exact count, the estimate
before the bounds (`raw`), after them (`estimate`, what `.hll.json` records) and
`max(estimate/exact, exact/estimate)`. 487 columns, 392 of them counted exactly (no more than
65,536 values) and 95 by HyperLogLog, and 18 sets.

| | entries | largest ratio | at | moved by the bounds |
|---|--:|--:|---|--:|
| tpch | 65 | 1.02093 | `lineitem(l_partkey, l_suppkey)` | 8 |
| tpcds | 440 | 1.01976 | `catalog_sales.cs_ext_discount_amt` | 16 |

The bound written into the tests is 2.1 % (`BOUND = 1.021`, `stats/tests/recount.rs`), the
largest rounded up to the next 0.1 %. No key — an entry whose exact NDV is its non-NULL rows —
reads under 0.98 of its rows.

## Time and memory

`analyze` over sf1 in the build image, the dev profile (the engine at `opt-level` 1, its
dependencies at 3), one core: wall time equals CPU time. Peak resident memory is the process's.

| dataset | parquet | exact | estimated |
|---|--:|--:|--:|
| tpch sf1 | 367 MB | 22.5 s, 460 MiB | 7.1 s, 69 MiB |
| tpcds sf1 | 408 MB | 35.6 s, 580 MiB | 13.6 s, 88 MiB |
| pbench sf1 | — | under 1 s, 20 MiB | — |
| tpch sf40 | 42.4 GB | — | 263 s, 84 MiB |
| tpcds sf40 | 15.8 GB | — | 350 s, 115 MiB |

sf40 is counted estimated only, by the command `build-test.md` records. Its memory stays near
sf1's, since every counter above 65,536 values is a sketch; tpch's `partsupp` embeddings are
never read. A second count of `tpcds.sf40` gave the same file byte for byte.

## The sf40 sidecars' keys

The spec holds keys to the 0.98 slack at sf1 only. `sf40-keys.tsv` reads the committed
`tpch.sf40.hll.json` and `tpcds.sf40.hll.json` for every column and set whose sf1 exact NDV is
its non-NULL rows: 74 entries, 33 estimated at sf40 and 41 still counted exactly (no more than
65,536 values). sf40's non-NULL rows are not in its sidecar, so the ratio is given over the
table's rows and over an estimate of the non-NULL rows, the table's rows times the sf1 non-NULL
share.

One estimated entry reads under 0.98, and it is a primary key:

| entry | sf40 NDV | rows | ratio |
|---|--:|--:|--:|
| tpcds `store_returns(sr_item_sk, sr_ticket_number)` | 11,282,796 | 11,516,827 | 0.9797 |
| tpch `customer.c_custkey` | 5,902,565 | 6,000,000 | 0.9838 |
| tpcds `store_returns(sr_customer_sk, sr_item_sk, sr_ticket_number)` | 10,948,347 | ≈ 11,113,112 non-NULL | 0.9852 |
| tpch `supplier.s_phone` | 395,453 | 400,000 | 0.9886 |

The four exactly counted entries under 0.98 (`call_center.cc_rec_end_date`,
`store.s_closed_date_sk`, `warehouse.w_street_type`, `store.s_street_name`) are true counts: tiny
dimension columns unique at sf1 by chance, not keys at sf40.

`sf40-sets-under-a-subset.tsv`: a set whose estimate reads under one of its subsets'. Two are
the NULL filter, the set over fewer rows than the subset (`customer_address(ca_address_sk,
ca_zip)` under `ca_address_sk`; `store_sales(ss_customer_sk, ss_item_sk, ss_ticket_number)` under
`(ss_item_sk, ss_ticket_number)`), and so is `store_returns`' 3-column set under `(sr_item_sk,
sr_ticket_number)`. One is the estimate's: `store_returns(sr_customer_sk, sr_item_sk,
sr_ticket_number)` reads 10,948,347, under its subset `(sr_customer_sk, sr_item_sk)` at
11,097,081, over the same rows (both 0.9649 non-NULL at sf1).

Rule 3's 0.98 slack and the order between a set and its subsets are for the tasks that read sf40
(`clusters`, `order-on`) to judge; no figure in the spec or the design changes here.
