# A device time of a join after a copy and after a mask

Kind: measurement

## Why

[`fused-plan.md`](fused-plan.md) defines the **mask filter**. The **selectivity** of a filter is the
part of its input rows that it passes. The fused-plan report
([`fused-plan.md`](../reports/fused-plan.md), "Masks") says that a mask removes a copy and adds work
to the join. The model cannot say which wins in time. A device must time the same join after a
filter that copies and after a mask, at several selectivities.

This task puts that measurement in the tree: the program, one committed run on an H100, and a short
report. The run exists. This task commits it, checks it, and writes what it gives.

## The program

The **mask-join program** times one **step** on the device, in two variants:

- **copy**: `cudf::apply_boolean_mask` over the whole probe table, then `hash_join::inner_join` on
  the kept rows, then a gather of the probe and build payloads. The engine's Filter
  (`cpp/src/operators/filter.cpp`) and its join (`cpp/src/operators/join_session.cpp`) do the same.
- **mask**: `cudf::bools_to_mask` makes the dropped rows' keys null, then the same join with
  `null_equality::UNEQUAL` on all rows, then the same gather.

Both variants probe a hash table built with `nullable_join::YES`, as the engine's two-argument
constructor builds it. The hash build is outside the step. Both variants start from the same BOOL8
column, made outside the step. The variants' output rows and payload sums must agree, or the run
stops.

The program's source exists outside the tree: `CMakeLists.txt`, `build.sh`, `run.sh`, `README.md`,
`src/{options,report,data,variants,main}` and `tests/host_tests.cpp`. The human gives its location.
The code that times the step does not change, because the committed run came from it. Other
changes follow `coding-style.md`.

## The committed run

One run on an H100 with cuDF 25.02, in the run image `peacockdb-run:cudf-25.02`. The grid:

- probe rows: 240,000,000 (lineitem at sf40);
- build rows: 60,000,000, 6,000,000, 1,000,000 and 100,000;
- a string payload column: off and on;
- selectivity: 0.01, 0.05, 0.1, 0.2, 0.35, 0.5, 0.9 and 0.99;
- 1 warm-up and 5 timed runs per variant and point.

The run's CSV has 128 rows, one per variant and point. Its columns are in the program's
`README.md`. It goes into the tree unchanged. Its run log does not: it holds paths of the host.

## The checks

A test reads the committed CSV and checks:

- each point has one `copy` row and one `mask` row, with the same `out_rows`;
- `out_rows` is within 0.001 × probe rows of selectivity × probe rows;
- the grid is the one above.

The program's host tests (`tests/host_tests.cpp`) run in CI. They need no device.

## The report

`llm-wiki/reports/mask-join.md`, at most two pages, under
["Writing reports"](../coding-style.md#writing-reports). A script writes it from a template and the
CSV, as `scripts/fused_exec/exec_report.py` does. It gives:

- per build size and string setting: the median time of each variant, the ratio mask over copy,
  and the step peak of each variant, by selectivity;
- the selectivity where the two variants take the same time, for each build size and string
  setting;
- the masks of the fused plans, with their selectivities from
  [`fused-exec.md`](../reports/fused-exec.md), read against those results;
- the limits of the run, in an appendix: one probe call over all rows, kept rows chosen at random,
  a fixed payload width, cuDF 25.02 only, copy timed before mask at each point, and one sample of
  `hash_build_ms`.

The fused-plan report's "Masks" section and verdict then state the result and link to this report.
They no longer ask for the measurement.

## Scope

- New: `cpp/benchmarks/mask_join/`, the program, standalone, like the other programs of
  `cpp/benchmarks/`. No other file under `cpp/` changes.
- New: `scripts/mask_join/` with its `tests/`: the CSV check and the report script.
- New: `llm-wiki/artifacts/mask-join/`, the CSV; `llm-wiki/reports/mask-join.md`.
- `scripts/fused_plan/report.md.in`, and `llm-wiki/reports/fused-plan.md` written again from it.
- `.github/workflows/pipeline.yml`: a step that runs the tests of `scripts/mask_join/`, and a step
  in the cuDF 25.02 job that builds the program and runs its host tests.
- `llm-wiki/build-test.md`: the rows and the counts of the new tests.
- `llm-wiki/tasks/`: this spec, its `-impl` and `-detail` files, and chain R in `tasks.md`.
- Code: no file under `peacockdb-core/`, `peacockdb-ffi/`, `scripts/exec_model/` or
  `scripts/fused_exec/` changes.
- Component-level API: none.

## Constraints

- No device run. The committed run is the only one.
- Committed files hold no path of a host and no name of a person.

## Done when

- The program, the CSV, the checks and the report are on `ENS-mask-join`, and CI is green.
- The fused-plan report states the result of the measurement.
- The report passes the checks of "Writing reports".

## Later tasks

- The same run with cuDF 26.02, and with a probe of one batch's rows.
- The fused-plan script writes a mask only where the measured result says it pays.

## Glossary

- **mask filter**: see [`fused-plan.md`](fused-plan.md).
- **selectivity**: see [Why](#why).
- **mask-join program**, **step**, **copy**, **mask**: see [The program](#the-program).
