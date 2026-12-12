# The prototype runs the engine's filters and order, stage by stage

Kind: production

The engine's filters and order are another composition than the prototype's FULL
(`scripts/exec_model/optimizer/pipeline.py:66-135`): filters in flight in one pass, an order with
rule R and a guard, q20's condition, no replan (`optimizer-port-design.md`, sections 3.3, 3.5, 4.1,
4.3). This task adds that composition to the prototype, behind the switch `prototype-widths` made,
and commits three stages of the reference over its written stage. `filters`, `filters-on`,
`estimator`, `clusters`, `join-order` and `order-on` are specified from them.

| stage | variant | modes | held to it |
|---|---|---|---|
| F | filters in flight on the written plan | five | `filters`, `filters-on` |
| O | order, rule R, guard, q20's condition | `tp1-single` | the `order`-alone cell |
| OF | O, then filters in flight | five | `order-on` |

Each stage is a worker for `run.py`'s `generate` (`run.py:205`) under `--reference --stage`, its
denominator the written stage's and its answer held as `prototype-widths` holds it; `run_adaptive`
runs with `threshold=math.inf`. A run is reused only for the same plan text, mode, and filters in
flight on or off.

## Filters in flight in the prototype's driver

Today a filter's build runs before everything, as a probe plan read free (`pipeline.py:78-90`); the
engine cannot do that. Behind the switch, the prototype's driver does what design section 3.3 gives
the engine:
- **The build gate.** A join's lanes set their build only once every lane has a batch or is done,
  held as one entry per lane. Today `BuildDone` waits for a batch on every lane
  (`engine/adaptive.py:146`), the scatter drops empty outputs (`partitioned_driver.py:319-322`), so
  tpch q2 at `tp4-sized` never fires; and `_build_done` raises when a lane has left build
  (`adaptive.py:162-163`), as over a `GpuInterleave`, on 18 plan lines of tpcds at each four-lane
  mode. The gate changes step order only: the written stage, made again on its sample with the
  gate, is byte for byte, with a test.
- **The observer** on `AdaptiveDriver`, called at each `BuildDone` with the build's `KeySummary`
  (`dynamic_filters.py:85-92`).
- **The swap.** A driver call that replaces the mapping of a scan that has not started, on every
  lane (lane drivers are built at init, `partitioned_driver.py:97-99`). A shared source, a started
  scan or a scan outside the join's probe region is skipped and recorded with its reason. A scan
  reached by several builds keeps the intersection of their survivors. The batch rule:
  re-partition for the single and row-group modes, keep the batches less the dropped groups for
  sized; no survivors keeps the lanes with empty mappings.
- **One pass.** Builds are admitted as `Builds.FILTERED_OR_JOINED` (design, section 4.1); `_pass` is
  not used.

Which scans have started at a `BuildDone` is the schedule's. `scripts/exec_model/design.md` states
the prototype's `PartitionedDriver` schedule against the engine's (the smallest height first,
leftmost, every lane), each difference named; the survivors file prints, per `BuildDone`, every
scan of its region with started or not, so `filters-on`'s parity reads the engine's schedule
against it first.

## Order, rule R and the guard

- **Rule R,** rules 1 to 8 of design section 3.5, over the prototype's sidecar and its counted
  sets; rule 3's 0.98 test compares rounded rows. A walled cluster keeps its written order and
  orientation, and the reference names its first lacking table, column or set.
- **The guard** prices both plans by `cost.plan_cost` (`optimizer/cost.py:53-55`, the joins' C_out),
  rounded as `prototype-widths` rounds, and keeps the written plan where the ordered one is dearer.
- **The default mark.** `Estimate` gains the predicates it holds at a default selectivity (the
  `DEFAULT` returns of `estimator.py:24-123`), carried up through `Estimator.node`; `selectivity`
  returns a bare float today (`:31-34`). A measured figure clears it. `prototype-probe` reads it.

## q20's condition

Under O, tpch q20 is 1.22 over written at tp1 and 1.17 at tp4; its `part` build is estimated at
40,000 rows and is 2,127. Design section 4.3's conditions 1 and 3 are tried here, each over both
benchmarks at every stage's modes:
- **Condition 1, a sampled `LIKE`.** `testdata/gen_stats.py --sample` writes
  `testdata/stats/<bench>.sf1.samples`: a section per string column, its NULL share in parts per
  million, then its values one per line, backslash-escaped, a NULL as `\N`; value i of 1,024 is row
  `floor(i · rows / 1,024)`, row groups in file order, and a table under 1,024 rows gives every
  row. The samples are among the reference's inputs (`prototype-widths`). `LIKE` is the sample's
  matching share of its non-NULL values, at least 1/2,048, times one less the NULL share; `NOT LIKE`
  is one less that share, times the same. A `LIKE` between two columns stays 0.2 (rule 6). If
  chosen, `estimator` carries it: `analyze` counts the sample and the estimator reads it.
- **Condition 3, a wall where the order rests on a default.** A cluster keeps its written order
  where the estimate of one of its relations carries the default mark and the cluster's order
  differs when that relation's defaults, all together, are a tenth of what they are or ten times it,
  at most one. With the mark alone it would wall tpch q9's `LIKE '%green%'`, among others.

The narrower is the one that gives up less of the summed saving of every other query over OF's five
modes, in engine bytes, ties to the one that changes fewer queries. The narrower is chosen if it
brings q20 within 1.10 of written under O and at every mode under OF, else the other if it does.
Condition 2, a build resting on a default counted as lost, is `prototype-probe`'s. If neither does,
the task is `blocked` with the figures and a proposed condition.

## What it commits

Per stage under `scripts/exec_model/testdata/reference/<bench>/<stage>/`, per mode, one section per
query, every figure a rounded integer:
- `.ordered.txt`: per cluster, its relations by loader ordinal and table, rule R's verdict
  (reordered, or walled with the first lack), the composite sets asked for and not found (rule 8),
  q20's condition and whether it fired, the guard's verdict with both costs, and the order as a join
  tree over the ordinals; then per node of the plan, in the order its text prints it, the rows, per
  output column the NDV and the NULL share in parts per million, the width in bytes, and the default
  mark's predicates; the plan text where it differs from the written stage's.
- `.survivors.txt`: per `BuildDone`, the build by its loaders' ordinals, its key column, its
  estimated and true rows, whether anything outside the builds and their joins has started in the
  whole plan (the stop's test, `adaptive.py:108-119`), and per scan of its region the ordinal,
  started or not, its survivors or the reason it was skipped.
- `.costs.txt`: the four lines `prototype-widths` gives, and a `fired` line: filters fired,
  scans pruned, clusters reordered, clusters walled, guard reverts.

`opt-identity` owns the engine's decision log; each task that holds a field of these files against
the engine adds that field to the log (`estimator` the per-node figures and the mark, `clusters`
the walls and their lacks, `join-order` the orders and the guard's costs, `filters-on` the
survivors and the skips), and parity compares field by field.

`differences.txt` per stage, kept by hand (query, mode, node, scan or cluster, cause), starts empty
here. The engine first shows these stages in `filters-on` and `order-on`; each of those adds what
the engine does otherwise and owns the test that each listed one still differs.

**Drift.** The order is made at plan time and needs no run: a dataset-matrix test orders every
tpch and tpcds plan golden under the switch, at `tp1-single` for O and at five modes for OF, and
compares clusters, verdicts and orders with `O/tp1-single.ordered.txt` and `OF/<mode>.ordered.txt`,
so a prototype change that moves an order is red until the reference is made again.

## The figures

`llm-wiki/artifacts/prototype-stages/`:
- each stage's ratio per query and mode against written, and its totals beside design section 2's
  pandas figures; a query whose ratios in engine bytes and in pandas bytes (`.costs.txt`'s
  `pandas` line) lie on two sides of 1.0 is named for a second look at section 4.4's decisions,
  which are not re-run;
- each stage's `fired` counts summed per bench and mode, for the floors of design section 5.1;
- conditions 1 and 3: q20 per mode, the saving each gives up per query, the queries each changes,
  the one chosen;
- the schedule's differences from the engine's.

## Scope

- `engine/adaptive.py`, `engine/partitioned_driver.py` (gate, observer, swap) and a new
  `optimizer/stages.py`, `optimizer/rule_r.py`, the guard, `estimator.py` and `cardinality.py`
  (the mark), `testdata/gen_stats.py` (the sample), all behind the switch; `run.py`'s stage list.
- Tests in `scripts/exec_model/tests/`: the gate with lanes that finish at different steps, an empty
  lane and a `GpuInterleave`; the swap's skips and intersection; rule R's eight rules; the guard;
  the mark through `Estimator.node`; both conditions on q20 and q9; the drift test; each stage on
  one query per bench and mode, byte for byte on a re-run; a default run's files unchanged. CI lists
  and `build-test.md` counts as `prototype-widths` names them.
- `scripts/exec_model/README.md`, `scripts/exec_model/optimizer.md`, `scripts/exec_model/design.md`
  (the gate, the swap, the schedule).

## Constraints

- FULL, its goldens and `cost_report.html`, and every generated file outside
  `scripts/exec_model/testdata/reference/`, stay byte for byte; `testdata/stats/<bench>.sf1.samples`
  is new.
- Every stage's answer is held as `prototype-widths` holds the written one.
- No query of any stage over 1.10 of written: one that is goes to the artifacts with its figure and
  a proposed condition, and the task is `blocked` until it is decided, since the engine would be
  held to it.
- About two of today's whole runs; CPU only.

## Verification bar

- F and OF at five modes and O at `tp1-single`, for tpch and tpcds, committed and byte for byte on
  the sample.
- q20 within 1.10 of written under the chosen condition; no query of any stage over 1.10.
- The figures above in the artifacts.
- The prototype's tests and the pipeline's dataset-matrix and cost-report jobs green.

## Signoff

Solved under its constraints: FULL and the written stage byte for byte; no query of any stage over
1.10 of written, the most tpcds q24 under OF at `tp4-single`, 1.060; q20 at 1.000 under condition 1,
the narrower. Departures, none of them a shortcut or bandaid:
- The samples are `testdata/gen_samples.py`'s, recounted byte for byte in dataset-matrix.
- The gate's interleave case is tpcds q66 at `tp4-single` run whole; its failure is an empty lane.
- The observer reduces a build's frames to its `KeySummary`; the guard prints once per query; the
  samples are an input of their own; F reads them; no stage writes a `.cpu.txt`.
- `run_adaptive` refuses ENGINE or an observer at a finite threshold; `prototype-probe` lifts it.
