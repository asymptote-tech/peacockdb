# One fused plan for a whole benchmark

<!-- scripts/fused_plan/run.py writes this file from report.md.in. Change the template. -->

## The question

Can one plan run every query of a benchmark, and read each table once within device memory? The
workloads are the queries with a recorded run: 22 of TPC-H and 79 of TPC-DS at sf40, and 34 of
ClickBench at sf10. Three values in a row are for these three, in this order. In the
**separate runs**, one query at a time on the H100, loads take 76%, 62% and 88% of the time
(measured).

The **new plan** is a model of such a plan. It counts bytes and rows, and gives no times. Time does
not follow bytes. **Today's fused run** of the TPC-DS queries loads 13% fewer bytes than the
separate runs, in 29% less load time (measured). ClickBench has no fused run.

## The model

A **scan** is one read of a table by one query. A **pass** reads a table once, in chunks of at most
4 GiB, and feeds many scans. **M/N** means M passes for N scans. A scan can come to a join whose
build side is not complete. Its rows then wait in memory as **held rows**. A **cluster** is a set of
queries that share passes.

The **budget** is 62.1 GiB of device memory, the limit of the engine's fuser. The **peak** is the
most memory at one time. It is the sum of build sides, aggregate states, held rows, one chunk, and
the outputs of one query for that chunk. Plans are modelled from bytes and rows measured on the
H100, and the loads of hits from its file.

## Passes and loaded bytes

Two measured runs, then two modelled plans. A cell has the passes, the GB (10^9 decoded bytes), and
the peak in GiB of a modelled plan.

|  | TPC-H | TPC-DS | ClickBench |
| --- | ---: | ---: | ---: |
| separate runs | 87 / 171.2 / – | 755 / 628.2 / – | 34 / 161.8 / – |
| today's fused run | 46 / 118.9 / – | 426 / 546.6 / – |  |
| no held rows | 11 / 57.0 / 26.2 | 66 / 67.1 / 44.7 | 1 / 71.5 / 20.2 |
| new plan | 8 / 42.4 / 37.0 | 24 / 59.1 / 48.4 | 1 / 71.5 / 20.2 |

The new plan loads the **lower bound**: each needed column of a row group once. It makes 18, 35 and
17 read calls; separate runs need 113, 814 and 62 with the same chunk limit. Shared passes in a good
order give most of the saving. Against today's fused run, the new plan saves 76.5 GB on TPC-H and
487.4 GB on TPC-DS. With no held rows, shared passes already save 61.9 GB and 479.5 GB. Held rows
give the rest, and raise the peak.

Today's fuser shares one pass per table. A scan that waits for a build side holds its rows, or reads
the table again alone. Such reads are 7 of the 8 passes over lineitem, and 76 of the 77 over
store_sales. There the rows do not fit in memory, or are over the budget and not smaller than the
new read.

The new plan has M = 1 for every table, for example lineitem 1/22, store_sales 1/100 and hits 1/34.
[Appendix A](#appendix-a-tables) lists M/N for each table. Most scans of tables with 10 million rows
or more arrive at a probe side or an aggregate. They are 35 of 41 on TPC-H and 209 of 219 on TPC-DS,
and one pass can feed them together.

A pass whose scans all have a filter can drop the rows that no query needs. Only `region` and
`time_dim` qualify. Up to 4 of 5 and 86,400 of 86,400 rows can stay there, so the plan drops none.

ClickBench has one table and no join, so one pass feeds all its scans, and none waits. q24 alone
reads all 105 columns. Without it, the pass loads 25.3 GB.

## Memory

One cluster has all queries. [Appendix B](#appendix-b-peaks) gives the parts of each peak. A peak
leaves out the reader's scratch memory, pool fragmentation, groups that repeat between chunks, and
the copy that a coalesce makes. It is thus not comparable with `peak_bytes` of a recorded run. For
these parts the budget leaves 25.1 GiB, 13.7 GiB and 41.9 GiB.

Repeated groups matter on ClickBench, where states are most of the peak. They add at most 23.2 GiB,
and the peak of 43.4 GiB still fits. On TPC-DS, the 13.7 GiB limit this plan, and not the result.
With a budget of 40 GiB, chunks of 2 GiB keep one pass per table.

## Masks

A filter can write a **mask**, one bit per row, in place of a copy of its rows. **Processing** is
the output bytes of all operators but the scans, with the weights of `testdata/cost_model.conf`.
Shared passes change the loads alone, so without masks it equals that of the separate runs. "Rows"
are those that joins and aggregates read. The figures with masks are modelled.

|  | processing | with masks | change | rows | with masks | change |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 152.1 GB | 115.1 GB | −24.3% | 4.9B | 5.4B | +10.3% |
| TPC-DS | 819.3 GB | 801.5 GB | −2.2% | 22.7B | 24.6B | +8.3% |
| ClickBench | 55.8 GB | 55.8 GB | 0.0% | 1.6B | 1.6B | 0.0% |

Masks have a price: a hidden row stays in the table, and the next join or aggregate reads and skips
it. Of the filters, 17 of 43, 32 of 360 and 0 of 22 become masks. TPC-DS gains little because 293 of
its filters are on a build side, which needs the copied rows. ClickBench gains nothing: 15 of its
filters feed a group-by with keys that can be null. Its file declares no column not null.

The **selectivity** of a filter is the part of its input rows that it passes. A device timed one
hash join after a copy and after a mask, in [the mask-join report](mask-join.md). On an H100 with
cuDF 25.02, the join after a mask was faster only at a high selectivity. Without a string column,
the two took the same time at a selectivity from 0.87 to 0.88 (interpolated from measured). With
one, they did from 0.55 to 0.58.

## Verdict

In the model, one pass per table fits the budget on all three. Pairs are TPC-H, then TPC-DS:

- First, shared passes in a good order. They give most of the saving, and all of it on ClickBench.
- Then held rows. They save 14.7 GB and 7.9 GB more, for 10.8 GiB and 3.7 GiB of peak.
- Masks last. They change processing by −24.3% and −2.2%, and rows read by +10.3% and +8.3%.

Read the two changes of masks together: a mask removes a copy, and adds work to the join. On the
device, the join after a mask was faster only where its filter passes most rows, as [the mask-join
report](mask-join.md) gives. The figures with masks count a mask wherever it saves bytes, at any
selectivity.

Shared passes do not lower processing: with masks it is 801.5 GB on TPC-DS, against 59.1 GB of
loads.

## Appendix A: tables

The tables of 10 million rows or more, with the scans by the side where their rows arrive. The side
"other" is a sort or the answer. A held scan is also in one of the four sides:

| table | M/N | today's passes | no held rows | probe | aggregate | build | other | held |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TPC-H lineitem | 1/22 | 8 | 3 | 14 | 7 | 1 | 0 | 4 |
| TPC-H orders | 1/12 | 6 | 2 | 8 | 0 | 4 | 0 | 2 |
| TPC-H partsupp | 1/7 | 6 | 1 | 6 | 0 | 1 | 0 | 0 |
| TPC-DS store_sales | 1/100 | 77 | 2 | 79 | 21 | 0 | 0 | 2 |
| TPC-DS catalog_sales | 1/44 | 42 | 3 | 44 | 0 | 0 | 0 | 11 |
| TPC-DS web_sales | 1/53 | 50 | 3 | 51 | 0 | 2 | 0 | 16 |
| TPC-DS inventory | 1/6 | 5 | 1 | 6 | 0 | 0 | 0 | 0 |
| TPC-DS store_returns | 1/16 | 15 | 3 | 8 | 0 | 8 | 0 | 3 |
| ClickBench hits | 1/34 |  | 1 | 0 | 29 | 0 | 5 | 0 |

The other tables as M/N, with the passes of today's fused run in brackets:

- TPC-H: part 1/8 (2), customer 1/9 (6), supplier 1/12 (10), nation 1/13 (7), region 1/4 (1).
- TPC-DS: catalog_returns 1/14 (14), customer 1/52 (44), web_returns 1/12 (12),
  customer_demographics 1/17 (11), customer_address 1/52 (28), date_dim 1/189 (27), item 1/85 (44),
  time_dim 1/14 (1), household_demographics 1/23 (6), catalog_page 1/2 (2), store 1/35 (16),
  promotion 1/8 (3), web_page 1/5 (4), web_site 1/5 (4), reason 1/3 (2), warehouse 1/8 (8),
  ship_mode 1/4 (3), income_band 1/5 (5), call_center 1/3 (3).

Every row group is needed by some scan. On TPC-H, q1 gives 48% of what masks save.

## Appendix B: peaks

Each row is the pass with the peak of a plan, in GiB. The first column of numbers has build sides
and aggregate states. The query in brackets makes the outputs.

| pass | builds and states | held rows | chunk | outputs | peak |
| --- | ---: | ---: | ---: | ---: | ---: |
| TPC-H, new plan: lineitem | 16.1 | 12.1 | 4.0 | 4.9 (q1) | 37.0 |
| TPC-H, no held rows: lineitem | 17.3 | 0.0 | 4.0 | 4.9 (q1) | 26.2 |
| TPC-DS, new plan: catalog_sales | 23.8 | 14.1 | 4.0 | 6.5 (q4) | 48.4 |
| TPC-DS, no held rows: store_sales | 8.1 | 0.0 | 3.5 | 33.1 (q23) | 44.7 |
| ClickBench, new plan: hits | 16.1 | 0.0 | 4.0 | 0.1 (q25) | 20.2 |

In the new plan, q18 (5.5 GiB), q7 (4.6 GiB) and q9 (1.6 GiB) have the most builds and states on
TPC-H. On TPC-DS, they are q14 (9.5 GiB), q78 (5.6 GiB) and q95 (1.8 GiB). On ClickBench, they are
q33 (4.2 GiB), q34 (3.4 GiB) and q35 (3.4 GiB).

Smaller budgets give the TPC-DS plans below, each in one cluster. Smaller chunks keep one pass per
table, for more read calls. TPC-H keeps it at 40 GiB.

| budget, GiB | chunk, GiB | passes | GB | read calls | peak, GiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| 48 | 4 | 24 | 59.1 | 35 | 45.5 |
| 40 | 4 | 37 | 94.3 | 54 | 32.0 |
| 40 | 2 | 24 | 59.1 | 48 | 39.7 |

## Appendix C: choices and sources

- For TPC-H and TPC-DS, the script fits the width of each column to the recorded bytes, with an
  error of 0.0022% at most. The sizes of hits come from its file. No recorded scan differs by more
  than 0.0001%.
- q24 of ClickBench has a recorded run only in the mode `tp4_sized`. Its bytes are in all figures,
  and its time is not in the 88%.
- A recorded state has each group once. The bound on repeated groups takes every chunk as a new
  start. A row of the input adds at most its keys and its `min` and `max` values, plus 8 bytes and a
  bit per other result.
- Of the other filters of ClickBench, 5 feed a sort or the answer, and 2 would cost more bytes as a
  mask. The parquet schema declares all columns of hits optional, and
  `testdata/clickbench/prepare.sql` adds no rule.
- The TPC-DS scans leave some widths open. The new plan takes the low end, and the lower bound can
  be as high as 62.4 GB.
- Above a union, the output of a join is split by the rows of the branches. This is an assumption:
  the tree has one total. A union itself copies nothing.
- A build side or a state counts whole from its first rows on.
- Work after a pass counts in the peak, one query at a time.
- Held scans with no filter share one copy of their columns.
- Outputs count at their recorded size, also where a filter writes a mask.
- A pass drops rows only where fewer than half can stay, because the drop copies those.
- No plan loads less than the new plan. A better one can exist with no held rows, or for a smaller
  budget.

The plans are one HTML page to download and open,
[`fused-plan.html`](../artifacts/fused-plan/fused-plan.html). They are also text:
[TPC-H](../artifacts/fused-plan/tpch.txt), [TPC-DS](../artifacts/fused-plan/tpcds.txt) and
[ClickBench](../artifacts/fused-plan/clickbench.txt). The recorded runs are `tp1_single` in
[`h100-80gb-hbm3`](../../testdata/benchmark-results/h100-80gb-hbm3).

## Glossary

- **separate runs**, **new plan**, **today's fused run**: see [The question](#the-question).
- **scan**, **pass**, **M/N**, **held rows**, **cluster**, **budget**, **peak**: see [The
  model](#the-model).
- **lower bound**: see [Passes and loaded bytes](#passes-and-loaded-bytes).
- **mask**, **processing**, **selectivity**: see [Masks](#masks).
