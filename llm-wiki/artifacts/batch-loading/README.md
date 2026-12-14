# batch-loading: scripts and outputs

These scripts make every measured or modelled number of the report
[`reports/batch-loading.md`](../../reports/batch-loading.md) and of its design. Cited numbers name
their source in the report. Each script writes one file under `out/`. The scripts read only
committed inputs:

- `testdata/benchmark-results/h100-80gb-hbm3/` and `testdata/benchmark-results/duckdb-cpu128/`;
- `testdata/calibration/h100-80gb-hbm3/`;
- the prototype's cost goldens, `scripts/exec_model/testdata/goldens/`.

The two sf1 experiments also need the repository's sf1 data under `testdata/tpch.sf1/` and
`testdata/tpcds.sf1/`, which `testdata/generate_testdata.sh` makes. The data that they make goes to
`.data/`, which git ignores.

## Commands

Run each command from the repository root. Each runs in the build image's `/opt/venv`:

```sh
scripts/build-test.sh -- bash -c \
  'cd llm-wiki/artifacts/batch-loading && python3 times.py > out/times.txt'
```

| report table | script | output |
|---|---|---|
| 1, the question and the bar; 6.1 | `times.py` | `out/times.txt` |
| 2.2, the model of one read; 6.3, the fixed cost | `read_model.py` | `out/read_model.txt` |
| 2.3, the simulator's check; 7.1, byte limits | `simulator/run.py` | `out/simulator.txt` |
| 3, the projection of chain Q | `chainq.py` | `out/chainq.txt` |
| 4, the uncertainty | `read_model.py`, `reuse.py`, `simulator/run.py`, `chainq.py`, `ladder.py` | their outputs |
| 6.2, the parts of the load time; 6.3, small reads | `load_parts.py` | `out/load_parts.txt` |
| 6.4, decoded against distinct bytes; 6.5, the pool | `reuse.py` | `out/reuse.txt` |
| 6.6, the execution time | `execution.py` | `out/execution.txt` |
| 7.2, date order at sf1 | `date_order.py` | `out/date_order.txt` |
| 7.3, DuckDB in three modes | `duckdb_modes.py` | `out/duckdb_modes.txt` |
| 9, the ladder; 7.3, half the bar | `ladder.py` | `out/ladder.txt` |
| design section 8, the stages | `ladder.py` | `out/ladder.txt` |

`inputs.py` reads the committed results and `chunks.py` fits the decoded width of each column. The
other scripts use both.

The outputs match the inputs of the commit that adds them. A change to any input above, or to the
engine's planner for `out/date_order.txt`, changes them, and they must be made again.

In the build image, DuckDB takes its `tpch` and `tpcds` extensions from
`PEACOCK_DUCKDB_EXTENSION_DIR`, so the sf1 data needs no network.

`date_order.py` also needs the engine's test binary and the DPhyp library, built once:

```sh
scripts/build-test.sh -- bash -c 'cargo test --locked --features rust-only -p peacockdb-core \
  --lib --no-run && cargo build --locked --release -p peacockdb-dphyp'
```

## Checks

- `tests/`: the tests of the parser, the width fit, the date-order query list, the simulator, the
  ladder and the report check. Run one with
  `python3 tests/test_inputs.py`.
- `check_report.py`: the mechanical check of the report and the design. Links resolve, numbers
  trace to `out/`, and no term comes before its definition. No sentence is longer than 25 words,
  and no paragraph has more than 6 sentences.
- `rerun.sh`: runs the tests and every script, and compares each output with its committed copy.
  The DuckDB times depend on the host, so their difference is printed and not counted as a fault.
  A script that fails marks the run as failed, and the later scripts and the check still run.

```sh
scripts/build-test.sh -- bash -c 'cd llm-wiki/artifacts/batch-loading && ./rerun.sh'
```
