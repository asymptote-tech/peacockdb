# mask-join: choices the spec leaves open

The terms are those of the spec, [`mask-join.md`](mask-join.md), and of the report,
[`mask-join.md`](../reports/mask-join.md). Each entry gives the choice, then the reason.

## The program

- **The timed code is the code of the committed run.** `src/main.cpp`, `src/variants.*`,
  `src/data.*` and `src/report.*` are byte for byte those that made the CSV. So is
  `CMakeLists.txt`.
- **The defaults are the committed run's grid**: build sizes of 60M, 6M, 1M and 100000 rows, and
  eight selectivities from 0.01 to 0.99. The run passed these as flags. A run with no flag now
  repeats it. This changes `Options`, `usage()` and the host test of the defaults, and no step.
- **`build.sh` builds in the tree's build image, through `scripts/build-test.sh --cudf 25.02`.**
  The image is then the one whose inputs label matches the tree. `--cudf` is explicit because
  `PEACOCK_CUDF` can name 26.02, and the program needs the `hash_join` of 25.02. The build goes to
  `build/` beside the source, which its own `.gitignore` leaves out.
- **The binary keeps the name `mask_bench`**, the name of the program that wrote the CSV.
- **Each variant builds a hash table of its own**, both with `nullable_join::YES`. One table for
  both would change `hash_build_ms` and `resident_bytes`, so the code stays as it ran.

## The CSV and its checks

- **The CSV is `h100-cudf-25.02.csv`.** Its name gives the device and the cuDF version, so a run
  with cuDF 26.02 goes beside it. Its content is the program's output, byte for byte.
- **The out rows of a point may be off by 0.001 of the probe rows.** The expected count is the
  selectivity times the probe rows. The kept rows are random, and their binomial spread at 240M rows
  is about 3e-5 of the probe rows. The check finds a fault in `keep` that both variants share, which
  the program's own guard does not see.
- **`problems` names every break, a line each.** The grid, the variants of each point and the out
  rows are separate lines. So one fault does not hide another.

## The report

- **A crossing is interpolated linearly in the selectivity between the two points around it.**
  The report tags it as interpolated. A block with no crossing, or with more than one, stops the
  report: no sentence fits it.
- **A mask filter is classed by the variant that is faster in every block.** That variant must be
  faster at the filter's selectivity by a margin of 5% or more. Otherwise it depends on the block.
  The bound is chosen, not measured. The grid ran once, in one session, and copy always ran first,
  so the spread between runs is unknown.
  The medians are interpolated, and below 0.01 or above 0.99 the median of the nearest point holds.
  Of the mask filters that a join reads, three of TPC-H and two of TPC-DS are above 0.99, and one of
  TPC-DS is below 0.01.
- **Each class gives its least margin in the masks table.** A reader then sees how near 5%
  the closest filter of the class is.
- **The reader of a mask filter comes from the fused plan's text.** It is the next node past the
  projections above the filter. At the end of a line, it is the sink: `as=state` is an aggregate,
  `as=finish` and a held line's `stops=<node>` are a join. `masks.py` of the fused-plan script
  writes a mask filter only for a hash join or an aggregate, so these are all the cases. Any other
  text stops the script, and so does a filter on two lines of a plan or twice in a run.
- **The selectivity of a mask is the executor's**: its rows read less those it hides, over the
  rows read, from `llm-wiki/artifacts/fused-exec/<ds>.txt`. The fused-exec report gives the same
  figures, rounded.
- **The fused-plan report states the crossings in its template.** `test_committed.py` holds each
  string setting's range there to that of the run. A new run turns it red until the template
  follows.
- **Interpolated figures have one tag in both reports**: "(interpolated from measured)".
- **Appendix B has the six limits of the spec and a seventh.** The seventh is the inner join of
  the counts. Their facts come from the program's code.

## The limits of the program

- **Where each limit is written.** The report's Appendix B has these limits:
  - `hash_build_ms` is one sample, and copy runs before mask.
  - The payload width is fixed, and the probe is one call.
  - The result is for cuDF 25.02, and the kept rows are random.
  - The counts take each join as the program's inner join.

  The README says that `run.sh` keeps only stdout. So a run goes in tmux or under nohup.
- **What the grid and the checks cover.** The grid has build sizes of 1M and 100000 rows. These
  are near the TPC-DS dimension tables at sf40, such as the 73049 rows of date_dim. The grid also
  has the selectivities 0.1 and 0.35. The CSV check covers the kept count. The README gives all
  parts of `resident_bytes`.

## Departures from the scope

- **`llm-wiki/build-test.md`** has a rule that the mask-join report follows its run, the fused
  plans and the executor's outputs. A change of the fused-plan or fused-exec outputs now needs
  `mask_report.py` again, or the cost-report job is red.
- **`llm-wiki/tasks/tasks.md`** changes in the task's state only: chain R already has the task.

## The pipeline

Run 52375938888 on `b355c545` is green with `gpu-tests`. On the L40S, `gpu_tests::` passes 748 in
16 s and `test_gpu_corpus` passes 1178 in 1097 s. The `gpu-tests` job takes 22 minutes.
