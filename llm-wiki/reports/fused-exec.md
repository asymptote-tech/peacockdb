# The fused plans run on a CPU

<!-- scripts/fused_exec/exec_report.py writes this file from report.md.in. Change the template. -->

## The question

Does each fused plan give the answer of every query, and the recorded rows of every node? The
plans are those of [the fused-plan report](fused-plan.md): one plan per benchmark, for TPC-H and
TPC-DS at sf40, and ClickBench at sf10. Each plan reads each table once.

The **executor** runs a plan with polars on a CPU. It follows the plan's passes, chunks, held
rows and masks, and runs each node of the recorded trees. A **recorded tree** is the plan of a
query that the H100 ran in the mode `tp1_single`, with the rows and bytes of each node. The bar
has two parts. Each answer meets DuckDB's answer. Each node gives the rows of its recorded tree.

## How the numbers are produced

An answer **meets DuckDB** when the Rust check `bench_verdict` accepts it against DuckDB's answer.
The same check judges the answers of the H100. The status of each query is in
`fused-exec-status.tsv`, beside the answers.

The executor counts the output rows and bytes of each node. The bytes follow cuDF's layout, as
the recorded bytes do. A **partial aggregate** gives the groups of each batch of its input apart,
and the **final aggregate** above it merges them. A **per-batch node** is a partial aggregate or a
sort with a limit. It gives the sum of the rows of each device batch alone. For the executor, a
device batch is a branch of a union, a stored result, or the unmatched rows of a Left or Full
join. The H100 runs some nodes on several **lanes**, side by side. A union gives each of its
branches a lane of its own.

The **peak** of a pass is the most resident memory of the executor's process in that pass
(measured, sampled every 50 ms). The **modelled peak** is the plan's peak of the same pass on
the H100. It counts bytes in cuDF's layout, and leaves out the scratch memory of the engine.

## Answers

A row is a benchmark. The columns count its queries.

| benchmark | queries | meet DuckDB | wrong |
| --- | ---: | ---: | ---: |
| TPC-H | 22 | 22 | 0 |
| TPC-DS | 79 | 77 | 2 |
| ClickBench | 34 | 34 | 0 |

- TPC-DS q18 and q73: The answer has DuckDB's rows, and rows that tie on every sort key come in another order. The check of the answers pairs the rows of such a query by position (#306). The Rust check holds the answer to DuckDB's with the rows in any order. The H100's answer is wrong by #306 too.

## Rows and bytes of the nodes

A row is a benchmark. The columns count the nodes of all its recorded trees. A node **under a
mask** is a mask filter, or a projection that carries its mask. It reads the rows that the mask
passes and hides. The plan's **share** of a node is the part of its rows that one line brings. A
node **differs from the plan** when it reads or hides other rows than the plan's line gives. A
union whose share from a line is another than the plan's differs too.

| benchmark | nodes | rows differ | bytes differ | under a mask | differ from the plan |
| --- | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 426 | 0 | 2 | 18 | 0 |
| TPC-DS | 3579 | 20 | 96 | 39 | 0 |
| ClickBench | 236 | 1 | 3 | 0 | 0 |

- TPC-H q13, nodes 7 and 8: The rows meet the recording. The H100 counts the bytes of each of its batches alone. In cuDF's layout, each batch rounds the null bits of each column up to a whole byte. A text column takes 4 more bytes per batch. The executor counts the bytes of all the node's rows at once.
- TPC-DS q2, nodes 14, 15, 18, 19, 32, 33, 36 and 37; q5, nodes 6, 7, 11, 12, 13, 20, 21, 29, 30, 31, 34, 38, 39, 47, 48, 49 and 52; q6, nodes 8 and 9; q14, nodes 7, 8, 16, 96 and 176; q23, node 2; q33, nodes 6 and 7; q41, nodes 5 and 6; q54, nodes 27, 31 and 32; q56, nodes 6 and 7; q60, nodes 6 and 7; q66, nodes 6, 7 and 8; q71, nodes 6, 7, 8, 12, 16 and 17; q75, nodes 10, 11, 12, 13, 62, 63, 94 and 95; q76, nodes 5, 6, 7 and 8; q77, nodes 7 and 8; q78, nodes 3, 4, 5 and 6; q80, nodes 6 and 7; q97, nodes 4, 5 and 6: The rows meet the recording. The H100 counts the bytes of each of its batches alone. In cuDF's layout, each batch rounds the null bits of each column up to a whole byte. A text column takes 4 more bytes per batch. The executor counts the bytes of all the node's rows at once.
- TPC-DS q5, node 5; q14, nodes 5, 6, 14, 15, 94, 95, 174 and 175; q33, node 5; q56, node 5; q60, node 5; q66, node 5; q75, nodes 8, 9, 60 and 61; q77, nodes 5 and 6; q80, node 5: The node is above a partial aggregate on lanes, and below the final aggregate. On the H100, each lane sends up its own groups, so a group counts once per lane. The executor merges the lanes at the output of the partial aggregate. So the node has the rows of the final aggregate, and the partial aggregate has its recorded rows.
- ClickBench q24, node 2: The H100 cut the input of this sort with a limit into several batches. The sort keeps at most its limit of rows in each batch. The executor keeps the limit once, over all the input.
- ClickBench q24, nodes 3 and 4: The rows meet the recording. The H100 counts the bytes of each of its batches alone. In cuDF's layout, each batch rounds the null bits of each column up to a whole byte. A text column takes 4 more bytes per batch. The executor counts the bytes of all the node's rows at once.

Above a union, the plan carries the share of each branch up unchanged. A join above the union can
keep another part of each branch's rows, so these shares mark no difference. On TPC-H, 0 of 0 such
shares differ from the plan. On TPC-DS, 39 of 56 such shares differ from the plan, by 0.0464 at
most. On ClickBench, 0 of 0 such shares differ from the plan. The fused-plan script divides the
bytes of a node between its lines by these shares (`Stream.made`), for the modelled peak. A gap here
is a matter of that model, not of the executor.

A **mask filter** writes a mask in place of a copy of its rows. It passes a part of the rows that it
reads, as the GPU test of masks needs.

On TPC-H, 17 mask filters pass from 0.0214 to 0.9999 of the rows that they read, 0.9835 at the
median. On TPC-DS, 32 mask filters pass from 0.0050 to 1.0000 of the rows that they read, 0.1911 at
the median. On ClickBench, no filter writes a mask.

## The plan from the measured sizes

A row is a benchmark. Each pair of columns gives a figure of the plan from the recorded sizes
(modelled), then from the sizes that the executor measured. **Loaded** is the decoded bytes that
the passes read. **Processing** is the output bytes of all operators but the scans, with the
weights of `testdata/cost_model.conf`.

| benchmark | loaded GB | measured | processing GB | measured | peak GiB | measured |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 42.4 | 42.2 | 115.1 | 115.1 | 37.0 | 37.0 |
| TPC-DS | 59.1 | 59.1 | 801.5 | 801.5 | 48.4 | 48.4 |
| ClickBench | 71.5 | 71.5 | 55.8 | 55.8 | 20.2 | 20.2 |

## Memory and time

A row is one run of a benchmark (measured). **Cores** and **RAM** are those of the host.
**Threads** is the polars thread count, and **minutes** is the time of the whole run. The
minutes of a run that resumed after a stop are the sum of its passes. The **base**
is the resident memory before the first pass. The **ratio** of a pass is its peak less the base,
over its modelled peak. A pass of less than 1 GiB modelled has no ratio, since the fixed memory of
the process decides it.

| benchmark | cores | RAM GiB | threads | polars | pyarrow | minutes | peak GiB | base GiB | largest ratio |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 32 | 126 | 32 | 2.2.0 | 25.0.1 | 1 | 37.5 | 0.1 | 1.01 |
| TPC-DS | 32 | 126 | 32 | 2.2.0 | 25.0.1 | 2 | 40.5 | 0.1 | 1.08 |
| ClickBench | 32 | 126 | 32 | 2.2.0 | 25.0.1 | 1 | 57.8 | 0.1 | 2.86 |

Each cluster of a plan keeps its modelled peak within the device budget, at any scale factor. So
the host for a cluster is modelled as the largest measured ratio times the budget, plus the base.

A host for a device cluster whose modelled peak is the budget needs about 177.8 GiB (modelled): 2.86
times the budget of 62.1 GiB, plus a base of 0.1 GiB.

**Repeated groups** are groups that the partial states of several chunks each hold until their
merge. The fused-plan report leaves them out of the peak, and gives a bound. A row gives the bytes
that the states keep above their merged bytes, in the pass with the modelled peak (measured), and
that bound.

| benchmark | pass | measured GiB | bound GiB |
| --- | ---: | ---: | ---: |
| TPC-H | 7 | 2.2 | 9.4 |
| TPC-DS | 21 | 0.0 | 1.7 |
| ClickBench | 1 | 1.2 | 23.2 |

[Appendix A](#appendix-a-passes) gives the peak and the ratio of each pass.

## Verdict

2 queries do not meet DuckDB's answer, for the causes above. 101 nodes differ from the recording or
the plan, for the causes above. The largest peak of a pass was 57.8 GiB, on ClickBench. A host for a
device cluster whose modelled peak is the budget needs about 177.8 GiB (modelled): 2.86 times the
budget of 62.1 GiB, plus a base of 0.1 GiB.

## Glossary

- **executor**, **recorded tree**: [The question](#the-question).
- **meets DuckDB**, **partial aggregate**, **final aggregate**, **per-batch node**, **lanes**,
  **peak**, **modelled peak**:
  [How the numbers are produced](#how-the-numbers-are-produced).
- **under a mask**, **differs from the plan**, **share**, **mask filter**:
  [Rows and bytes of the nodes](#rows-and-bytes-of-the-nodes).
- **loaded**, **processing**: [The plan from the measured sizes](#the-plan-from-the-measured-sizes).
- **cores**, **RAM**, **threads**, **minutes**, **base**, **ratio**, **repeated groups**:
  [Memory and time](#memory-and-time).

## Appendix A: passes

A row is one pass of a plan (measured). **Peak GiB** is the peak of the pass, **modelled GiB** is
its modelled peak, and **ratio** is defined in [Memory and time](#memory-and-time).

| benchmark | pass | table | chunks | seconds | peak GiB | modelled GiB | ratio |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| TPC-H | 1 | region | 1 | 0 | 0.2 | 0.0 | - |
| TPC-H | 2 | nation | 1 | 0 | 0.2 | 0.0 | - |
| TPC-H | 3 | supplier | 1 | 0 | 0.3 | 0.3 | - |
| TPC-H | 4 | customer | 1 | 1 | 2.6 | 3.4 | 0.73 |
| TPC-H | 5 | orders | 3 | 8 | 12.9 | 16.5 | 0.78 |
| TPC-H | 6 | part | 1 | 1 | 10.3 | 11.4 | 0.89 |
| TPC-H | 7 | lineitem | 9 | 46 | 37.5 | 37.0 | 1.01 |
| TPC-H | 8 | partsupp | 1 | 5 | 9.6 | 10.3 | 0.93 |
| TPC-DS | 1 | catalog_page | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 2 | web_site | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 3 | reason | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 4 | call_center | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 5 | warehouse | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 6 | ship_mode | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 7 | time_dim | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 8 | web_page | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 9 | promotion | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 10 | store | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 11 | household_demographics | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 12 | income_band | 1 | 0 | 0.2 | 0.0 | - |
| TPC-DS | 13 | date_dim | 1 | 0 | 0.3 | 0.1 | - |
| TPC-DS | 14 | item | 1 | 0 | 0.4 | 0.2 | - |
| TPC-DS | 15 | customer | 1 | 0 | 0.8 | 1.7 | 0.37 |
| TPC-DS | 16 | web_returns | 1 | 0 | 1.7 | 3.4 | 0.46 |
| TPC-DS | 17 | catalog_returns | 1 | 0 | 3.2 | 6.2 | 0.51 |
| TPC-DS | 18 | store_returns | 1 | 1 | 5.5 | 11.2 | 0.48 |
| TPC-DS | 19 | inventory | 1 | 2 | 10.0 | 21.3 | 0.46 |
| TPC-DS | 20 | web_sales | 2 | 12 | 19.2 | 29.5 | 0.65 |
| TPC-DS | 21 | catalog_sales | 4 | 23 | 40.5 | 48.4 | 0.83 |
| TPC-DS | 22 | customer_address | 1 | 9 | 35.1 | 41.4 | 0.84 |
| TPC-DS | 23 | customer_demographics | 1 | 1 | 32.0 | 29.5 | 1.08 |
| TPC-DS | 24 | store_sales | 8 | 82 | 36.5 | 45.5 | 0.80 |
| ClickBench | 1 | hits | 17 | 59 | 57.8 | 20.2 | 2.86 |

## Appendix B: sources

- The answers: `testdata/goldens/<ds>.sf<N>/fused-exec-result.txt`. The statuses are beside them.
- Each node beside its recorded rows and bytes: `llm-wiki/artifacts/fused-exec/<ds>.txt`.
- The measured sizes, the passes and the run: `llm-wiki/artifacts/fused-exec/<ds>.sizes.txt`.
- The executor: `scripts/fused_exec/`. `scripts/fused_exec/exec_report.py` writes this report.
