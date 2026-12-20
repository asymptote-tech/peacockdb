# fused-plan: the steps

Spec: [`fused-plan.md`](fused-plan.md). Decisions it leaves open go to
[`fused-plan-detail.md`](fused-plan-detail.md).

## Files

All code is Python 3.13 with numpy, the packages of the build image. It is in
`scripts/fused_plan/`, as plain modules that import each other by name.

| file | what it gives | main names |
|---|---|---|
| `trees.py` | the recorded trees and today's passes | `Node`, `Query`, `read_queries`, `planned`, `fused_run` |
| `columns.py` | per node, its columns, each with its base column and if it can be null | `Column`, `output_columns`, `NOT_NULL` |
| `widths.py` | rows of a row group, fitted widths, ranges | `Widths`, `nnls`, `vertices` |
| `sizes.py`, `clickbench.sf10.sizes.tsv` | the measured sizes of the row groups of hits, in place of a fit | `MeasuredTable`, `parse` |
| `measure_sizes.py` | makes that file from `hits.parquet`, and compares it with the recorded scans | `measure`, `run` |
| `join_session.py` | what a build side takes beside its rows | `session_bytes`, `build_bytes` |
| `flow.py` | a tree cut into streams and stored results | `Flow`, `Stream`, `Stored` |
| `masks.py` | which filters become masks, and the bytes | `reader_takes_mask`, `choose_masks` |
| `cost.py` | processing, and rows handed to joins and aggregates | `processing`, `rows_handed` |
| `memory.py` | what one query holds in each state, and the step from one state to the next | `QueryMemory`, `Step` |
| `passes.py` | what one pass reads: union, runs of equal column sets, chunks, bytes | `Tables`, `Read` |
| `drop.py` | the early drop of rows that no query of a pass needs | `early_drop`, `copied`, `Drop`, `DROP_BELOW` |
| `cluster.py` | one pass over a set of queries: who is fed, who is held, the peak | `Cluster`, `Pass`, `Hold` |
| `planner.py` | the search inside a cluster, and the clusters | `plan_cluster`, `plan_benchmark` |
| `text.py` | the text plan, written and read back | `render`, `parse` |
| `check.py` | the checker over a text plan and the trees | `problems` |
| `figures.py` | every figure of the report and the page | `Benchmark` |
| `page.py`, `page.css` | the one HTML page: a summary, and a section per benchmark | `render_page` |
| `report.py`, `report.md.in` | the report, its numbers filled into the prose | `render_report` |
| `run.py` | the one command | `plans`, `write` |

`check.py` shares only `trees.py`, `columns.py`, `widths.py`, `join_session.py`, the weights of
`cost.py`, `DROP_BELOW` of `drop.py` and the parser of `text.py` with the planner. It works out paths, builds, memory and masks again, from the text of the
plan and from the trees.

## Steps

Each step starts with its tests, in `scripts/fused_plan/tests/test_<file>.py`. The tests of the
rules use small trees written by hand in the recorded format (`tests/small_trees.py`).

1. `trees.py`: depth, children, rows and bytes of a node. A name with a comma or a bracket is in
   backticks. A failed section is left out. Only section `all` gives the `reads=` line.
2. `columns.py`: a column through a projection, a join projection and an alias. A column of the side
   that an outer join fills with nulls can be null.
3. `widths.py`: an exact fit. Two columns that are always read together give a range for one of
   them, and one value for both.
4. `flow.py`: where a path ends, and the build sides on it. A semi join gives its rows at the end.
   `session_bytes` gives the values of `src/plan/join.rs`.
5. `masks.py`: one test per row of the mask table, and the projection that costs more than it saves.
6. `cost.py`: the recorded bytes of a query come back exactly with no mask.
7. `memory.py`, `passes.py` and `cluster.py`: ready and waiting scans. A build stays to its last
   reader. Chunks stop at a change of the column set. The peak of a small tree is counted by hand.
8. `planner.py`: one pass where a scan is ready, hold when it fits, read again when it does not.
   Also the query that leaves, the tie, the query that comes back, and the one that never fits.
9. `text.py` and `check.py`: the plan survives a round trip. The checker refuses each kind of broken
   plan: a scan fed twice or never, an early probe, a forbidden mask, a peak over the budget.
10. `figures.py`, `page.py`, `report.py`, `run.py`, then the test that the committed outputs equal
    new ones. It also runs the checker on both benchmarks.
11. The CI step, the path filter of `pipeline.yml`, and the rows of `build-test.md`.

## Checks before the end

- The whole suite in the image, with its run time.
- The full command in less than two minutes.
- Passes per large table against an estimate made with no memory limit.
- The report against "Writing reports": sentence length, links, terms before use.
