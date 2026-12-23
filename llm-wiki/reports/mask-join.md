# A hash join after a filter, two ways

<!-- scripts/mask_join/mask_report.py writes this file from report.md.in. Change the template. -->

## The question

A **mask filter** writes one bit per row in place of a new table of the rows that it passes ([the
fused-exec report](fused-exec.md)). The rows that it drops stay in the table, and the join after it
reads and skips them. The **selectivity** of a filter is the part of its input rows that it passes.

Which is faster on the device: a join over a new table of the kept rows, or one over all rows after
a mask filter? The bar is the **crossing**, the selectivity where the two take the same time. One
run on an H100 with cuDF 25.02 gives the answer.

## The program

The mask-join program ([`cpp/benchmarks/mask_join/`](../../cpp/benchmarks/mask_join/README.md))
times one **step** on the device, in two **variants**:

- **copy**: `cudf::apply_boolean_mask` over the whole probe table, then `hash_join::inner_join` on
  the kept rows, then a gather of the probe and build payloads. The engine's filter and join do the
  same.
- **mask**: `cudf::bools_to_mask` makes the keys of the dropped rows null. Then the same join runs
  on all rows with `null_equality::UNEQUAL`, so that a null key matches nothing. The same gather
  follows.

The probe table has 240,000,000 rows, as lineitem at sf40. Its payload has five numeric columns of
36 bytes a row. With **strings** on, it also has a string column of 10 to 25 characters. The build
table has a unique key and two int64 columns. Each probe row matches one build row, and the kept
rows are a random part of the probe.

Each variant probes a hash table of its own. It is built with `nullable_join::YES`, which lets a
probe key be null, as the engine builds it. Both variants start from the same BOOL8 column, one byte
per probe row that is true for a kept row. That column and the hash build are made outside the step.
A run stops when the two variants give other rows or other payload sums.

## How the numbers are produced

A **point** is one build size, one string setting and one selectivity. The grid has build sizes of
60M, 6M, 1M and 0.1M rows, where M is 10^6, and strings off and on. Its selectivities are 0.01,
0.05, 0.1, 0.2, 0.35, 0.5, 0.9 and 0.99. At each point, each variant ran once untimed, then 5 times
(measured). A time is the host clock between two stream syncs around the step.

The **median** of the five times is the figure of a variant. The **ratio** is the median of mask
over the median of copy. A ratio below 1 means that the mask took less time. The **step peak** is
the most memory that the step allocated above what it held at its start. A **block** is the points
of one build size and string setting.

A crossing lies between two points of a block. There, the medians of the two variants are taken as
linear in the selectivity (interpolated from measured). Below the grid they are those of the first
point, and above it those of the last.

The times were stable: at every point and variant, the fastest of the five was within 0.3% of the
median. That spread does not cover the difference between runs: the grid ran once, in one session,
and copy ran before mask at every point. The **margin** of a block at a selectivity is the
difference of the two medians there, without its sign, over the median of copy. This report counts a
variant as faster only by a margin of 5% or more. That bound is a choice of this report, not a
result of the run.

## Results

A row is a selectivity. A column is a block: the build size in M, and strings off or on. A cell is
the ratio (measured).

| selectivity | 60M off | 60M on | 6M off | 6M on | 1M off | 1M on | 0.1M off | 0.1M on |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 0.01 | 14.67 | 10.70 | 15.16 | 10.92 | 16.12 | 11.33 | 16.20 | 11.32 |
| 0.05 | 6.18 | 4.30 | 6.48 | 4.42 | 7.06 | 4.59 | 6.93 | 4.49 |
| 0.1 | 4.02 | 2.81 | 4.21 | 2.88 | 4.58 | 2.97 | 4.48 | 2.89 |
| 0.2 | 2.57 | 1.84 | 2.68 | 1.88 | 2.87 | 1.90 | 2.81 | 1.86 |
| 0.35 | 1.79 | 1.33 | 1.85 | 1.34 | 1.94 | 1.33 | 1.91 | 1.31 |
| 0.5 | 1.42 | 1.09 | 1.45 | 1.09 | 1.50 | 1.07 | 1.48 | 1.06 |
| 0.9 | 0.99 | 0.80 | 0.99 | 0.79 | 0.98 | 0.76 | 0.97 | 0.76 |
| 0.99 | 0.94 | 0.77 | 0.93 | 0.76 | 0.91 | 0.72 | 0.91 | 0.72 |

At a selectivity of 0.01, the mask took 10.7 to 16.2 times as long as the copy. Up to 0.5, the copy
was faster in every block. At 0.99, the ratio was from 0.72 to 0.94.

A row is a block's build size. A cell is the crossing with strings off and with strings on
(interpolated from measured).

| build | strings off | strings on |
| --- | ---: | ---: |
| 60M | 0.88 | 0.58 |
| 6M | 0.88 | 0.58 |
| 1M | 0.87 | 0.56 |
| 0.1M | 0.87 | 0.55 |

Without strings, the crossings were from 0.87 to 0.88. With strings, the crossings were from 0.55 to
0.58.

A row is a selectivity, at a build of 60M rows. A column is a variant and a string setting. A cell
is the median in ms (measured). [Appendix A](#appendix-a-all-points) has every block.

| selectivity | copy off | mask off | copy on | mask on |
| --- | ---: | ---: | ---: | ---: |
| 0.01 | 2.2 | 31.7 | 3.0 | 32.2 |
| 0.05 | 7.2 | 44.3 | 10.8 | 46.3 |
| 0.1 | 13.0 | 52.2 | 19.9 | 56.0 |
| 0.2 | 24.0 | 61.7 | 37.3 | 68.8 |
| 0.35 | 39.7 | 71.0 | 62.5 | 82.8 |
| 0.5 | 55.3 | 78.4 | 87.4 | 95.0 |
| 0.9 | 97.2 | 96.2 | 159.4 | 127.4 |
| 0.99 | 106.6 | 99.9 | 174.8 | 134.0 |

The time of the copy grows with the kept rows. The mask joins all rows at every selectivity. So at
0.01 without strings, the mask took 31.7 ms and the copy 2.2 ms.

A row is a selectivity, at a build of 60M rows. A column is a variant and a string setting. A cell
is the step peak in GiB (measured). The other build sizes have the same peaks, to the byte.

| selectivity | copy off | mask off | copy on | mask on |
| --- | ---: | ---: | ---: | ---: |
| 0.01 | 0.99 | 0.16 | 1.04 | 0.21 |
| 0.05 | 1.39 | 0.70 | 1.64 | 0.94 |
| 0.1 | 2.32 | 1.37 | 3.29 | 1.85 |
| 0.2 | 4.65 | 2.71 | 6.57 | 3.67 |
| 0.35 | 8.14 | 4.72 | 11.50 | 6.40 |
| 0.5 | 11.62 | 6.73 | 16.43 | 9.14 |
| 0.9 | 20.92 | 12.10 | 31.18 | 17.23 |
| 0.99 | 23.01 | 13.30 | 34.30 | 18.95 |

The mask had the lower step peak at every point.

## The mask filters of the fused plans

The selectivity of each mask filter is that of the executor of [the fused-exec
report](fused-exec.md). That executor ran the fused plans with polars on a CPU, at sf40 for TPC-H
and TPC-DS (measured). The plans have 17 mask filters on TPC-H, 32 on TPC-DS and 0 on ClickBench. An
aggregate reads 6, 15 and 0 of them, and a join the others. This run times a join, so it says
nothing about the mask filters that an aggregate reads.

A mask filter that a join reads is **mask faster** when the mask is faster at its selectivity in
every block. It is **copy faster** when the copy is faster in every block. Else it **depends** on
the block.

A row is a benchmark. The first two columns count its mask filters and those that a join reads. The
next columns count the second group by class (interpolated from measured). A least margin is the
smallest margin of the class to its left, over its filters and the blocks.

| benchmark | mask filters | read by a join | mask faster | least margin | copy faster | least margin | depends |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 17 | 11 | 6 | 5.5% | 2 | 6.7% | 3 |
| TPC-DS | 32 | 17 | 4 | 6.0% | 8 | 24.4% | 5 |
| ClickBench | 0 | 0 | 0 | - | 0 | - | 0 |

On TPC-H, the mask filters that depend on the block pass 0.6322 (2 filters) and 0.9324 (1 filter) of
their rows. On TPC-DS, the mask filters that depend on the block pass 0.5899 (2 filters), 0.8999 (1
filter) and 0.9000 (2 filters) of their rows.

## Verdict

On an H100 with cuDF 25.02, the mask was faster only where the filter passes most of its rows.
Without strings, the crossing was from 0.87 to 0.88, and with strings from 0.55 to 0.58
(interpolated from measured). Up to 0.5, the copy was faster in every block, by up to 16.2 times at
0.01. The mask had the lower step peak at every point.

A join reads 11 mask filters of TPC-H and 17 of TPC-DS. The mask was faster for 6 and 4 of them, and
the copy for 2 and 8 (interpolated from measured).

## Glossary

- **mask filter**, **selectivity**, **crossing**: [The question](#the-question).
- **step**, **variants**, **copy**, **mask**, **strings**: [The program](#the-program).
- **point**, **median**, **ratio**, **step peak**, **block**, **margin**: [How the numbers are
  produced](#how-the-numbers-are-produced).
- **mask faster**, **copy faster**, **depends**: [The mask filters of the fused
  plans](#the-mask-filters-of-the-fused-plans).

## Appendix A: all points

A row is a point. The times are medians in ms, and the peaks are step peaks in GiB (measured).

| build | strings | selectivity | copy ms | mask ms | ratio | copy GiB | mask GiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 60M | off | 0.01 | 2.2 | 31.7 | 14.67 | 0.99 | 0.16 |
| 60M | off | 0.05 | 7.2 | 44.3 | 6.18 | 1.39 | 0.70 |
| 60M | off | 0.1 | 13.0 | 52.2 | 4.02 | 2.32 | 1.37 |
| 60M | off | 0.2 | 24.0 | 61.7 | 2.57 | 4.65 | 2.71 |
| 60M | off | 0.35 | 39.7 | 71.0 | 1.79 | 8.14 | 4.72 |
| 60M | off | 0.5 | 55.3 | 78.4 | 1.42 | 11.62 | 6.73 |
| 60M | off | 0.9 | 97.2 | 96.2 | 0.99 | 20.92 | 12.10 |
| 60M | off | 0.99 | 106.6 | 99.9 | 0.94 | 23.01 | 13.30 |
| 60M | on | 0.01 | 3.0 | 32.2 | 10.70 | 1.04 | 0.21 |
| 60M | on | 0.05 | 10.8 | 46.3 | 4.30 | 1.64 | 0.94 |
| 60M | on | 0.1 | 19.9 | 56.0 | 2.81 | 3.29 | 1.85 |
| 60M | on | 0.2 | 37.3 | 68.8 | 1.84 | 6.57 | 3.67 |
| 60M | on | 0.35 | 62.5 | 82.8 | 1.33 | 11.50 | 6.40 |
| 60M | on | 0.5 | 87.4 | 95.0 | 1.09 | 16.43 | 9.14 |
| 60M | on | 0.9 | 159.4 | 127.4 | 0.80 | 31.18 | 17.23 |
| 60M | on | 0.99 | 174.8 | 134.0 | 0.77 | 34.30 | 18.95 |
| 6M | off | 0.01 | 2.1 | 31.4 | 15.16 | 0.99 | 0.16 |
| 6M | off | 0.05 | 6.7 | 43.6 | 6.48 | 1.39 | 0.70 |
| 6M | off | 0.1 | 12.1 | 51.0 | 4.21 | 2.32 | 1.37 |
| 6M | off | 0.2 | 22.2 | 59.6 | 2.68 | 4.65 | 2.71 |
| 6M | off | 0.35 | 36.7 | 67.7 | 1.85 | 8.14 | 4.72 |
| 6M | off | 0.5 | 51.0 | 74.0 | 1.45 | 11.62 | 6.73 |
| 6M | off | 0.9 | 89.4 | 88.4 | 0.99 | 20.92 | 12.10 |
| 6M | off | 0.99 | 98.0 | 91.3 | 0.93 | 23.01 | 13.30 |
| 6M | on | 0.01 | 2.9 | 31.9 | 10.92 | 1.04 | 0.21 |
| 6M | on | 0.05 | 10.3 | 45.6 | 4.42 | 1.64 | 0.94 |
| 6M | on | 0.1 | 19.0 | 54.8 | 2.88 | 3.29 | 1.85 |
| 6M | on | 0.2 | 35.6 | 66.7 | 1.88 | 6.57 | 3.67 |
| 6M | on | 0.35 | 59.5 | 79.6 | 1.34 | 11.50 | 6.40 |
| 6M | on | 0.5 | 83.0 | 90.5 | 1.09 | 16.43 | 9.14 |
| 6M | on | 0.9 | 151.6 | 119.6 | 0.79 | 31.18 | 17.23 |
| 6M | on | 0.99 | 166.2 | 125.9 | 0.76 | 34.30 | 18.95 |
| 1M | off | 0.01 | 1.9 | 30.8 | 16.12 | 0.99 | 0.16 |
| 1M | off | 0.05 | 5.9 | 41.7 | 7.06 | 1.39 | 0.70 |
| 1M | off | 0.1 | 10.5 | 48.0 | 4.58 | 2.32 | 1.37 |
| 1M | off | 0.2 | 19.0 | 54.5 | 2.87 | 4.65 | 2.71 |
| 1M | off | 0.35 | 31.0 | 60.0 | 1.94 | 8.14 | 4.72 |
| 1M | off | 0.5 | 42.8 | 64.0 | 1.50 | 11.62 | 6.73 |
| 1M | off | 0.9 | 74.7 | 73.1 | 0.98 | 20.92 | 12.10 |
| 1M | off | 0.99 | 81.8 | 74.8 | 0.91 | 23.01 | 13.30 |
| 1M | on | 0.01 | 2.8 | 31.3 | 11.33 | 1.04 | 0.21 |
| 1M | on | 0.05 | 9.5 | 43.8 | 4.59 | 1.64 | 0.94 |
| 1M | on | 0.1 | 17.4 | 51.8 | 2.97 | 3.29 | 1.85 |
| 1M | on | 0.2 | 32.4 | 61.6 | 1.90 | 6.57 | 3.67 |
| 1M | on | 0.35 | 53.9 | 71.9 | 1.33 | 11.50 | 6.40 |
| 1M | on | 0.5 | 75.1 | 80.6 | 1.07 | 16.43 | 9.14 |
| 1M | on | 0.9 | 137.3 | 104.4 | 0.76 | 31.18 | 17.23 |
| 1M | on | 0.99 | 150.5 | 109.1 | 0.72 | 34.30 | 18.95 |
| 0.1M | off | 0.01 | 1.9 | 30.4 | 16.20 | 0.99 | 0.16 |
| 0.1M | off | 0.05 | 5.8 | 40.3 | 6.93 | 1.39 | 0.70 |
| 0.1M | off | 0.1 | 10.3 | 46.0 | 4.48 | 2.32 | 1.37 |
| 0.1M | off | 0.2 | 18.6 | 52.3 | 2.81 | 4.65 | 2.71 |
| 0.1M | off | 0.35 | 30.3 | 57.8 | 1.91 | 8.14 | 4.72 |
| 0.1M | off | 0.5 | 41.8 | 61.9 | 1.48 | 11.62 | 6.73 |
| 0.1M | off | 0.9 | 73.0 | 71.1 | 0.97 | 20.92 | 12.10 |
| 0.1M | off | 0.99 | 79.9 | 72.8 | 0.91 | 23.01 | 13.30 |
| 0.1M | on | 0.01 | 2.7 | 30.9 | 11.32 | 1.04 | 0.21 |
| 0.1M | on | 0.05 | 9.4 | 42.3 | 4.49 | 1.64 | 0.94 |
| 0.1M | on | 0.1 | 17.2 | 49.8 | 2.89 | 3.29 | 1.85 |
| 0.1M | on | 0.2 | 32.0 | 59.4 | 1.86 | 6.57 | 3.67 |
| 0.1M | on | 0.35 | 53.2 | 69.7 | 1.31 | 11.50 | 6.40 |
| 0.1M | on | 0.5 | 74.1 | 78.5 | 1.06 | 16.43 | 9.14 |
| 0.1M | on | 0.9 | 135.5 | 102.4 | 0.76 | 31.18 | 17.23 |
| 0.1M | on | 0.99 | 148.5 | 107.1 | 0.72 | 34.30 | 18.95 |

## Appendix B: limits of the run

- **One probe call over all rows.** The engine probes one batch at a time. Here the fixed costs of a
  call count once over 240,000,000 rows. Such costs are the host syncs of `apply_boolean_mask` and
  the size pass of the join. With a probe per batch, each variant pays them once per batch. This run
  does not show which way that moves the crossing.
- **Kept rows are a random part of the probe.** The mask then gathers from rows spread over the
  whole table. A filter on clustered values, such as dates, keeps rows close together. So this run
  is the worst case of the mask, and a clustered filter moves the crossing lower (modelled).
- **A fixed payload width.** The payload is five numeric columns, and one string column with strings
  on. The copy moves the whole payload, so its time grows with the width.
- **The counts take each join as the program's inner join.** A join of a plan that reads a mask
  filter can be of another type that drops a null key, such as a semi join.
- **cuDF 25.02 only.** The engine also builds with cuDF 26.02. Its join needs a run of its own.
- **Copy before mask.** At each point, copy ran before mask. Each variant had its own untimed run
  first.
- **One sample of `hash_build_ms`.** The CSV gives one build of each variant's hash table. Copy's
  table is built first in each block. At 60M rows, it took 9.331 ms, and mask's 5.295 ms. No figure
  of this report uses it.

## Appendix C: the run and the sources

- The run: an H100 80GB HBM3, cuDF 25.02, the run image `peacockdb-run:cudf-25.02` and a pool of 70
  GiB, on 2026-12-22. The grid is the default grid of the program.
- The CSV, as the program wrote it:
  [`h100-cudf-25.02.csv`](../artifacts/mask-join/h100-cudf-25.02.csv). Its columns are in the
  program's README. A test checks that each point has one copy row and one mask row with the same
  rows of the join, `out_rows`. The `out_rows` of a point differ from its selectivity times the
  probe rows by at most 0.001 of the probe rows. The test also checks the grid.
- The mask filters: the fused plans in `llm-wiki/artifacts/fused-plan/<ds>.txt`, and the executor's
  run in `llm-wiki/artifacts/fused-exec/<ds>.txt`.
- `scripts/mask_join/mask_report.py` writes this report.
