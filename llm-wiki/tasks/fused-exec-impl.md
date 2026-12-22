# fused-exec: the steps

Spec: [`fused-exec.md`](fused-exec.md). Decisions it leaves open go to
[`fused-exec-detail.md`](fused-exec-detail.md).

## Files

All code is Python 3.13 with polars 2.2.0 and pyarrow, the packages of the build image. It is in
`scripts/fused_exec/`, as plain modules that import each other by name. It imports the modules of
`scripts/fused_plan/` by name, and the plan reader of `scripts/exec_model/plans/` as a package. No
module name repeats one of `scripts/fused_plan/`.

| file | what it gives | main names |
|---|---|---|
| `engine_types.py` | the types of the plan text, and how a frame holds each | `EngineType`, `parse_type`, `value_of` |
| `exprs.py` | the expressions of a node, compiled to polars, with their types | `compile_expr`, `convert`, `Scope`, `MASK` |
| `joins.py` | a join node of each type, with its residual filter | `Join`, `own_output` |
| `aggregates.py` | a partial, merging or final aggregate, grouping sets included | `Aggregate` |
| `operators.py` | the other nodes, and the operator of any node | `build_operator`, `KEEPERS` |
| `recorded.py` | the recorded trees, read as plan text | `Recorded`, `recorded`, `preorder` |
| `schemas.py` | the sf1 plan a tree matches, and the types of each node | `derived_schemas`, `sf1_match` |
| `measure.py` | the rows and bytes of a node's output | `Tally` |
| `chunks.py` | the row groups and columns of each chunk, and its rows from the file | `chunk_groups`, `read_chunk` |
| `engine.py` | one run of a plan text: its passes, lines and streams | `Batch`, `QueryRun` |
| `watch.py` | the resident memory of a pass, and the guard | `Watch` |
| `answer_text.py` | an answer in DuckDB's format | `render_answers` |
| `outputs.py` | the sizes file, the status file and the comparison | `sizes_text`, `statuses_text` |
| `plan_figures.py` | the loaded bytes, processing and peak of a plan over some trees | `plan_figures` |
| `execute.py` | the one command per benchmark | `execute`, `main` |
| `exec_report.py` | `<ds>.txt` and the report, from the committed files | `write_comparison`, `render_report` |
| `causes.py` | the causes of the report's differences, each with its check | `Cause`, `NodePlace` |
| `report.md.in` | the report's text, with its figures left open | |

The Rust side is `peacockdb-core/src/test_support/fused_exec_status.rs`, the verdict
`BenchAnswer::FusedExec` in `duckdb_oracle.rs`, and the test
`peacockdb-core/tests/test_cpu_corpus/fused_exec.rs`.

## Steps

Each step starts with its tests, in `scripts/fused_exec/tests/test_<file>.py`. The engine tests
plan small recorded trees with the fused-plan script, over parquet tables that the tests write.

- [x] The build image: polars and its runtime in `docker/venv.lock`, `docker/pins.env` and their
  tests.
- [x] Types, expressions, joins, aggregates and the other operators.
- [x] The trees, and the type of each node. Where the tree matches, the type is the sf1 copy,
  checked against the derived type. Elsewhere it is the derived type.
- [x] The engine: passes, chunks, scans, held rows, replays, drains, finishes, masks and shares.
  Also the end rows of Left and Full joins, and the refusal of an applied drop.
- [x] Rows and bytes per node, and the memory and time of each pass.
- [x] The outputs, and `execute.py`.
- [x] The Rust check of the answers, and its status file.
- [x] The plan's figures over measured sizes.
- [x] The CI step, and the path filters of the outputs.
- [ ] The runs: TPC-H and TPC-DS at sf40, ClickBench at sf10.
- [x] The report's template and its checks.
- [ ] The statuses set by the Rust check, `<ds>.txt`, and the report.
- [x] `build-test.md`: the rows and the counts.
