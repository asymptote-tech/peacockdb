# The prototype runs lost builds first, and a stop

Kind: production

Lost builds run first carry the prototype's whole gain over an order that saw no build: tpcds q13
at `tp1-single` falls to 0.570 of written against 0.984 without the pre-run's pruning, q17 at
`tp4-single` from 0.854 to 0.167 (`optimizer-port-design.md`, section 2). It was measured on 25
queries at tp4 and never at the row-group and sized modes. This task adds it to the prototype as
design section 4.2 gives it, over stage OF of `prototype-stages`, and commits stage OPF of the
reference, the bound and the stop's figures. `probe-first`, `probe-first-on` and `time-session` are
specified from them, and `kept-builds`, `stop-resume` and `replan-on` open or leave the board by
them.

| stage | variant | modes | held to it |
|---|---|---|---|
| OPF | O, lost builds run first with their pruning and bound, O again, filters in flight | five | `probe-first`, `probe-first-on` |
| stop | OPF stopped at a build more than twice off its estimate, ordered again with the stopped builds measured, the builds kept | five | the trigger (design, section 9) |

## Lost builds first

Design section 4.2, steps 1 to 7, on OF's ordered plan, behind the switch:
- **Candidates** are the written plan's `Builds.FILTERED` builds, taken in ascending order of their
  lowest loader ordinal; that order numbers the pre-runs. A (scan, key column) is reached if a
  `Builds.FILTERED_OR_JOINED` build of the ordered plan reaches it; a candidate with one unreached
  pair is lost, and if one is, every candidate runs first.
- **A pre-run** is a copy of the build subtree from below its wiring, projected to every column of
  its output the estimator reads when it orders the cluster, run as its own plan with no replan, and
  priced in engine widths into the query's cost; the build runs again in the main plan. The
  prototype's probe today is the whole build side (`dynamic_filters.py:159-162`).
- **Its pruning.** Its `KeySummary` prunes, at plan time, every scan its candidate reaches on the
  written plan, under the filter's rules; the main tree takes the result as planned mappings under
  the batch rule of `prototype-stages` and is not re-sized. In-flight survivors intersect them.
- **Its figures.** Rows, NULL shares, and the NDV of every projected column and of every key set the
  cluster's edges read overwrite the estimates from the build's coalesce down to the cluster's
  relation, through wiring, picks and the null-key filter, as measured figures of `Estimate`, not
  by patching `Estimator.node`. At four lanes a lane's NDV is the measured NDV capped by that lane's
  rows. The cluster is ordered again over the pruned scans, with rule R, the guard and q20's
  condition.

## The bound and q20's condition

- **The measure.** A plan's estimated cost is the sum over its nodes of the conf weight
  (`cost_model.conf`) times estimated rows times row width in engine widths, each term rounded as
  `prototype-widths` rounds before the sum, by one new function beside `cost.plan_cost`. A pre-run
  is not run when its estimated cost passes a fraction of the written plan's, and its query keeps
  OF's order and filters. The window design section 4.2 quotes in pandas bytes, [7.87 %, 11.36 %),
  was taken over the written run's measured cost; it is derived again in this measure.
- **Condition 2,** a candidate whose estimate carries `prototype-stages`' default mark counts as
  lost. Measured on q20 in pandas bytes: 1.080 at tp1, 1.048 at tp4; it also probes tpch q2 and
  q16. It is not run if `prototype-stages` chose condition 1, the sampled `LIKE`, which clears the
  mark.
- **The choice,** each over both benchmarks at five modes, within OPF:
  - with `prototype-stages`' condition, the fraction among the corpus's estimated shares that makes
    OPF's summed cost least, ties to the lowest;
  - with condition 2 in place of condition 3, the same, among the fractions that admit q20 and
    exclude q16 at every mode, and only if q20 is then within 1.10 of written at every mode.

  The second is taken if its summed cost of every query but q20 is less; otherwise the first.
- **Probes that do not pay** at the chosen fraction are listed by name, as tpch q2 (0.557 of written
  against 0.460 at tp1, 0.560 against 0.501 at tp4 in pandas bytes) and tpcds q3 at tp4 (+1.4 %).

## The stop

OPF's main run at `threshold=DEFAULT_THRESHOLD` (2.0, `optimizer/replan.py:30`). At a `BuildDone`
the observer runs first, then the stop test: a build more than twice off its estimate, while only
builds have started, stops the run. The builds made become memory sources, free; the plan is ordered
again with them measured, with rule R, the guard and q20's condition (`replan.py:95` calls bare
`ordered` today), and run with filters in flight. The stopped run is priced, as `run.py` prices
FULL's (`run.py:247-254`). Stop is not held by any task. Its figure is the trigger's: the saving
beyond OPF, as a share of OPF's summed cost over five modes, per bench.

## What it commits

- `scripts/exec_model/testdata/reference/<bench>/OPF/<mode>`: `.ordered.txt` in `prototype-stages`'
  format, with per query the candidates, the reached pairs and the build reaching each, the lost
  verdict, each pre-run's plan text, its estimated cost against the bound, its pruning and its
  measured figures, and the second order; `.survivors.txt`; `.costs.txt`, pre-runs on its
  `probes` line, its `fired` line counting pre-runs too. `stop/<mode>.costs.txt`, stopped runs on
  its `stopped` line, its `fired` line counting stops; stop reuses OPF's run up to the first
  `BuildDone` it stops at, read from OPF's `.survivors.txt` (estimated and true rows, and whether
  only builds have started).
- `differences.txt` for OPF, empty here; `probe-first-on` fills it and owns its test, as
  `prototype-stages` gives the others.

## The figures

`llm-wiki/artifacts/prototype-probe/`:
- OPF's ratio per query and mode against written, and its `fired` counts per bench and mode;
- the queries whose OPF ratio in engine bytes and in pandas bytes lie on two sides of 1.0, named
  for a second look as `prototype-stages` names its own;
- the estimated shares per candidate and mode, the fraction chosen and the window it lies in;
- condition 2's effect per query, and the condition each stage carries;
- the probes that do not pay;
- design section 2's figures beside this task's (q13, q17, q29, q85, q15, q64, the tp4 probes),
  each difference named;
- the stop's share per bench against the trigger's 2 %.

## Scope

- A pre-run module beside `optimizer/stages.py`, the lost test, the overlay as measured `Estimate`,
  the estimated cost and the bound, the stop worker, `optimizer/replan.py`; `run.py`'s stage list;
  all behind the switch.
- Tests in `scripts/exec_model/tests/`: all or none; a pair reached through a weaker build; a
  pre-run's plan-time pruning with a non-inner join in the cluster; the overlay through a tp4 build
  behind a null-key filter; the bound's admission; the stop's reorder on a planted miss; OPF and
  stop on one query per bench and mode, byte for byte on a re-run. CI lists and `build-test.md`
  counts as `prototype-widths` names them.
- `scripts/exec_model/README.md` and `scripts/exec_model/optimizer.md`: the stages and the bound.

## Constraints

- FULL, its goldens and `cost_report.html`, and every generated file outside
  `scripts/exec_model/testdata/reference/`, stay byte for byte.
- Every stage's answer is held as `prototype-widths` holds the written one.
- No query of OPF over 1.10 of written: one that is goes to the artifacts with its figure and a
  proposed condition, and the task is `blocked` until it is decided.
- Runs only where a pre-run or a stop changes the plan; the rest reuse OF's. Under one of today's
  whole runs; CPU only.

## Verification bar

- OPF and stop at five modes for tpch and tpcds, committed and byte for byte on the sample.
- The pruning as section 2 measured it: tpcds q13 at `tp1-single`, `store_sales` from 24 row groups
  to 6; q85, `web_sales` from 6 to 2. q13's and q17's ratios within 5 % of section 2's, or the
  difference named.
- q20 within 1.10 of written under OPF's condition at every mode; no query of OPF over 1.10.
- The figures above in the artifacts.
- The prototype's tests and the pipeline's dataset-matrix and cost-report jobs green.

## Signoff

Solved under its constraints: no OPF query over 1.10 of written, q20 at 1.000; q13 and q85 pruned
24→6 and 6→2; q17 at 0.167 as section 2, q13 at 0.410 against 0.570 by section 2's reader. The
bound is q85's share, 0.6801 %, inside a window to 1.0385 %; a port takes a value inside it. The
stop saves under 0.6 % in either bench, so the trigger stays shut. Departures, none of them a
shortcut or bandaid:
- An NDV at four lanes is capped by the node's rows: the estimator holds no per-lane estimate.
- The stop reuses OPF's whole section where no pre-run ran and nothing stops, else runs again.
- A query whose pre-runs leave O's plan reuses OF's run and pays its pre-runs.
