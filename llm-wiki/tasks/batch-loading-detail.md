# batch-loading: detail

The spec is [`batch-loading.md`](batch-loading.md), and the plan is
[`batch-loading-impl.md`](batch-loading-impl.md). This file records what is done and what
remains, so that a new run can resume.

## Commands

Every script runs in the build image, from the repository root, through `scripts/build-test.sh`.
The README of the artifacts folder gives the command and names the script of each report table.
`rerun.sh` runs the tests and every script, and compares each output with its committed copy.

## State

| part | state | script | output |
|---|---|---|---|
| parser | done, test green | `inputs.py`, `tests/test_inputs.py` | none |
| simulator test | done, test green | `tests/test_simulator.py` | none |
| ladder test | done, test green | `tests/test_ladder.py` | none |
| report check test | done, test green | `tests/test_check_report.py` | none |
| chunks and widths | done, test green | `chunks.py`, `tests/test_chunks.py` | none |
| bar, times, 10x needs | done | `times.py` | `out/times.txt` |
| model of one read | done | `read_model.py` | `out/read_model.txt` |
| load parts, small reads | done | `load_parts.py` | `out/load_parts.txt` |
| decoded and distinct bytes | done | `reuse.py` | `out/reuse.txt` |
| execution by operator | done | `execution.py` | `out/execution.txt` |
| batch simulator | done, 22 s | `simulator/run.py` | `out/simulator.txt` |
| chain Q projection | done | `chainq.py` | `out/chainq.txt` |
| ladder | done | `ladder.py` | `out/ladder.txt` |
| DuckDB modes at sf1 | done, about 3 min | `duckdb_modes.py` | `out/duckdb_modes.txt` |
| date order at sf1 | done, test green | `date_order.py`, `tests/test_date_order.py` | `out/date_order.txt` |
| report, design, README | done | | `reports/batch-loading.md`, `designs/batch-loading.md` |
| mechanical check | done, no findings | `check_report.py` | none |
| full rerun on the final tree | `rerun.sh` from an empty `.data/`: exit 0, 14 min; only `duckdb_modes.txt` differs | `rerun.sh` | none |
| fresh reading | read against the sources, as coding-style.md "Check the report before you call it done" asks; every point fixed | none | none |
| prior art | sources read 2026-12-13 | none | report section 8 |
| code on the base commit | read on 135cbe82 | none | report section 5 |

## Notes

- The reads do not fix every column width. On TPC-DS, catalog_sales, catalog_returns and
  store_returns have more columns than independent reads, so the distinct bytes are a range,
  [59.2-62.4] GB. `chunks.distinct_range` enumerates the vertices of the exact solutions.
- Chain Q's per-query bytes come from the prototype's committed cost goldens,
  `scripts/exec_model/testdata/goldens/<bench>/tp1-single.costs.txt`, which
  `scripts/exec_model/run.py` writes. Their `optimized` line is FULL: the final plan, the probe
  plans and the stopped runs.
- The parser reuses the readers of `scripts/calibration/batching_report.py`. A fused tree prints
  a shared read once as `@k <node>`; a bare `@k` line is a later reader and no node.
- The build image has numpy and DuckDB 1.5.4, and no scipy or pytest. Tests use the stdlib
  harness in `scripts/calibration/tests/harness.py`.
- `date_order.py` needs the rust-only test binary of `peacockdb-core` and `libpeacockdb_dphyp.so`
  in `target-img-25.02/`. The README gives the build command. It plans each variant with the
  `plan_goldens` tests over a copy of the goldens, so the repository's goldens do not change.
- DuckDB's sf1 data and the date-order variants go to `.data/` in the artifacts folder, which git
  ignores. DuckDB takes its `tpch` and `tpcds` extensions from `PEACOCK_DUCKDB_EXTENSION_DIR`, the
  image's pinned copies, as `testdata/generate_testdata.sh` does.
- `date_order.py` refuses to run when `target-img-25.02/debug/deps/` holds more than one test
  binary of `peacockdb-core`. Remove the stale ones and run again.
- Chain Q keeps fused plans on the written plan. The report's figures with chain Q assume batch
  steps that run chain Q's plans: the design's stage 4, after chain Q's `gpu-session` and
  `probe-first`.
- The DuckDB times depend on the host. `rerun.sh` prints their difference and does not count it.
  So `out/duckdb_modes.txt` is the one output that does not rerun to its committed copy.
- The full rerun took 14 min from an empty `.data/`: the scripts made the sf1 data first, with
  DuckDB's extensions from the image. With that data already made, it took 10 min.
- The spec gives 42.6 GB and 62.2 GB distinct. The fitted widths replace those figures: 42.4 GB on
  TPC-H and the range [59.2-62.4] GB on TPC-DS.
- The spec gives 1.4x for chain Q alone on TPC-DS. The report gives the range [1.15-1.41]x. The low
  end leaves the fixed cost per read, `a_file`, uncut. That rung runs a fused plan, which gets no
  chain Q, so the report marks it as not reached. The spec stays as written.
- The spec's "section 2" for the chain Q projection is the report's section 3.
- The simulator is not run with narrow decimals: the cache keeps decimals as wide as the scan
  gives them (spec, Decisions).
