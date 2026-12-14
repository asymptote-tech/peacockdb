# batch-loading: implementation plan

The spec is [`batch-loading.md`](batch-loading.md). This plan maps each part of the spec to the
file that holds it. [`batch-loading-detail.md`](batch-loading-detail.md) records what is done.

## The artifacts folder

`llm-wiki/artifacts/batch-loading/` holds one script per group of figures, and each script writes
one output file under `out/`. Every script reads only committed inputs:
`testdata/benchmark-results/h100-80gb-hbm3/`, `testdata/calibration/h100-80gb-hbm3/`, the
DuckDB results in `testdata/benchmark-results/duckdb-cpu128/`, and the prototype in
`scripts/exec_model/`. The sf1 data that the experiments make stays out of git.

| spec section | script | output |
|---|---|---|
| report 1, 6 (time split, 10× needs) | `times.py` | `out/times.txt` |
| report 2 (parser, width fit) | `inputs.py`, `chunks.py`, checked by `tests/` | none |
| report 2, 6 (model of one read, fixed cost) | `read_model.py` | `out/read_model.txt` |
| report 6 (load parts, small reads) | `load_parts.py` | `out/load_parts.txt` |
| report 6 (decoded, distinct, re-reads, fit) | `reuse.py` | `out/reuse.txt` |
| report 6 (execution by operator, outliers) | `execution.py` | `out/execution.txt` |
| report 2, 7 (batch simulator) | `simulator/` | `out/simulator.txt` |
| report 2, 3 (chain Q projection) | `chainq.py`, from the prototype's cost goldens | `out/chainq.txt` |
| report 7 (date order at sf1) | `date_order.py` | `out/date_order.txt` |
| report 7 (DuckDB modes at sf1) | `duckdb_modes.py` | `out/duckdb_modes.txt` |
| report 9 (ladder) | `ladder.py` | `out/ladder.txt` |
| report check | `check_report.py` | none |

`README.md` names the command for each table. `rerun.sh` reruns every script and compares each
output with its committed copy. `tests/test_simulator.py` checks the simulator's groups and the
order of its policies' load times. `tests/test_ladder.py` checks the rule for chain Q's load time.

## The report

`llm-wiki/reports/batch-loading.md` follows the spec's 11 sections in order. Section 5 cites code
on the base commit by file and line. Section 8 cites each source with a link and the date read.
The appendices hold sources, versions, full tables and the glossary.

## The design

`llm-wiki/designs/batch-loading.md` covers the batch planner, the column cache and its host tier,
and the load manager with prefetch. It also covers memory and failure, the batch report, the
interfaces, the meeting points with chain Q, and the stages.

## Links and board

One line in `reports/query-batching.md` and one in `designs/query-fuser.md` link to the report.

## Checks

`check_report.py` checks the report and the design. Links resolve, and numbers trace to an output
file. Terms come after their definitions, and sentences stay within 25 words.
