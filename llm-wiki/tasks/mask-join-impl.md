# mask-join: the steps

Spec: [`mask-join.md`](mask-join.md). Decisions it leaves open go to
[`mask-join-detail.md`](mask-join-detail.md).

## Files

The program is C++20 and CUDA against libcudf 25.02, in `cpp/benchmarks/mask_join/`. It builds
alone, with its own `CMakeLists.txt`, and nothing under `cpp/` builds it.

| file | what it gives | main names |
|---|---|---|
| `src/options.{hpp,cpp}` | the command line: the grid and the pool | `Options`, `parse_options`, `usage` |
| `src/report.{hpp,cpp}` | the CSV line of a point and the summary | `Row`, `csv_line`, `summary` |
| `src/data.{hpp,cu}` | the synthetic tables, made on the device | `make_build`, `make_probe_payload` |
| `src/variants.{hpp,cpp}` | the step of each variant, and its checksum | `run_step`, `make_join`, `checksum` |
| `src/main.cpp` | the pool, the timing loop and the guard | `measure`, `run` |
| `tests/host_tests.cpp` | the host tests: options and report, no device | |
| `build.sh`, `run.sh` | the build in the build image, and the run in the run image | |

The scripts are Python 3.13 with the standard library alone, in `scripts/mask_join/`, as plain
modules that import each other by name.

| file | what it gives | main names |
|---|---|---|
| `points.py` | the CSV read into blocks, the spec's checks, the crossings | `read_rows`, `problems`, `blocks`, `GRID` |
| `plan_masks.py` | each mask of a fused plan: its reader and its selectivity in the executor's run | `masks`, `readers`, `selectivities` |
| `mask_report.py` | the report, from the CSV, the plans and the executor's runs | `render_report`, `Run`, `main` |
| `report.md.in` | the report's text, with its figures left open | |

The committed run is `llm-wiki/artifacts/mask-join/h100-cudf-25.02.csv`, and the report is
`llm-wiki/reports/mask-join.md`.

## Steps

Each step starts with its tests: the host tests for the program, and
`scripts/mask_join/tests/test_<file>.py` for the scripts.

- [x] The program in the tree. Its default grid is the committed run's grid. `build.sh` runs in the
  tree's build image through `scripts/build-test.sh`.
- [x] The CSV in `llm-wiki/artifacts/mask-join/`, byte for byte.
- [x] The checks of the CSV, and the crossings of each block.
- [x] The masks of the fused plans: reader and selectivity.
- [x] The report's template, its script and its checks.
- [x] The fused-plan report: the result and the link, from its template.
- [x] The CI steps, and the path filters of the report and the CSV.
- [x] `build-test.md`: the rows and the counts.
