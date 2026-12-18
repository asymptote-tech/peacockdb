# prototype-stages — detail

## Routing

- Branch `ENS-prototype-stages` from `ENS-prototype-widths` (`77c021f2`), in a worktree of its own.
- CPU only, all local. Python 3.13, pandas 3.0.6, pyarrow 25.0.1, the venv `prototype-widths`
  used; the sf1 datasets linked in from the main clone. The DPhyp library is the one
  `prototype-widths` built (`PEACOCK_DPHYP_LIB`); the crate did not change.
- 12 cores and 14 GiB, shared with other work on the host: tpcds at `--jobs 1`, tpch at
  `--jobs 1` or 2. Each run in the background with its log outside the repo.

## What was built, and the calls made

- **The gate** (`PartitionedDriver.build_gate_open`, `_is_gated`): under `Fidelity.ENGINE` a
  join lane in build is ready only once every build lane has a batch or is done. The written
  stage's sample made again with the gate is byte for byte (`test_reference_corpus.py`, 3 of 3).
- **Per-lane builds** (`AdaptiveDriver._build_done`): under the switch one entry per lane, None
  for an empty one; the key NDV over the lanes that have one.
- **The observer and the swap.** `AdaptiveDriver(observer=)` is called at each `BuildDone` before
  the stop test; `swap` refuses a scan outside the probe subtree or started, and
  `PartitionedDriver.remap` rebuilds the scan's executors from its recipe over the new mapping
  (refused if a lane already has an executor). A shared source cannot occur: the prototype runs
  trees. `in_flight.InFlight` is the observer.
- **A reader bug found on the way.** `TableSource._piece` slices from a batch's first row group to
  its last, so a pruned batch of groups apart (`[10, 11, 23]`) reads the groups between: 24 such
  batches in FULL's goldens. FULL keeps it (its goldens stay byte for byte); under the switch the
  reader takes the named groups only (`exact_groups`). No ticket: the prototype is not production,
  and the engine's reader takes groups by index.
- **The mark** (`Estimate.defaults`, `estimator.marked`): every `DEFAULT` return goes through one
  place that records the predicate's SQL text; `Estimator.node` merges the children's and the
  node's own. A memory source's estimate is measured and carries none.
- **Rule R** (`rule_r.py`): `RuledStatistics` wraps the sidecar and answers rule 3 in
  `composite_ndv`, which is the one place the estimator asks for a set; it records how each asked
  set resolved while a cluster is priced. A counted subset is found by asking `composite_ndv` for
  each proper subset, so the sidecar is read through `stats.py`'s API only (the table-stats branch
  moves the sidecar to format 3 behind that API). Rule 3's "rows less NULLs" takes the most NULLs
  of the set's columns, as the design's measurement did. Rule 1 and rule 6 read
  `Column.lacking`, set by `_scan` where the sidecar has no NDV for a column.
- **A cluster whose order is the plan's keeps its plan subtree**, as a walled one does: only a
  moved order is disassembled (`reassembled` skips a cluster whose order is None). So `reordered`
  in the `fired` line counts clusters whose oriented tree moved.
- **The guard** prices both plans with the stage's estimator (rule R's statistics, the samples)
  by `cost.plan_cost(…, rounded=True)`, each join's rows and bytes whole. It is per plan; `.ordered.txt`
  prints it once per query, after the clusters.
- **`join_order.solved`**: DPhyp and orientation for one cluster, out of `ordered`'s closure, so
  rule R and condition 3 call it; `ordered` calls it too and FULL is unchanged.
- **Condition 3 compares oriented trees**: a cluster whose orientation alone moves under a
  scaled default is walled too.
- **The samples** are written by a new `testdata/gen_samples.py`, not by `gen_stats.py --sample`
  as the spec has it: the table-stats branch deletes `gen_stats.py` (its counts move into
  `peacockdb analyze`), and a separate script merges with it without conflict. The samples are
  read through `optimizer/samples.py`, not through `stats.py`.
- **The samples' digest is its own input key** (`samples=`), recorded for the stages that read
  them, not folded into `statistics=`: the written stage reads no sample, and folding it in would
  have made every written section stale.
- **The stages write no `.cpu.txt`.** The spec lists `.ordered.txt`, `.survivors.txt` and
  `.costs.txt`; the costs price the stage's run, and its `planned` line is the written stage's
  run read from `written/<mode>.cpu.txt`. Every stage is made over `written`, so its upstream
  digest is the written section's.
- **The `fired` line** of a stage replaces the goldens' rule counts with the spec's five
  (`filters pruned reordered walled reverts`); `filters` counts candidates whose keys were applied,
  `pruned` scans whose mapping a swap narrowed.

## Departures from the spec

- `testdata/gen_samples.py` in place of `gen_stats.py --sample` (above).
- No `.cpu.txt` per stage (above).
- The guard's verdict is printed once per query, not per cluster: it is the plan's.
- The samples' digest is an input of its own (`samples=`), not part of the statistics' content.
- A cluster whose order DPhyp leaves as the plan has it keeps its plan subtree (above); the spec
  is silent on it.
- Condition 1, chosen, is read by F's estimates too (design section 4.3: "in every stage's
  estimates"), so F's sections record the samples' digest.
- `test_rule_r.py` (toy tables) runs in the cheap tier and its corpus half,
  `test_rule_r_corpus.py`, in dataset-matrix; `test_reference_stages.py` holds the samples and the
  drift test together.
- The gate's corpus case is tpcds q66 at `tp4-single`, in dataset-matrix. Its plan holds a
  `GpuInterleave`, so the spec's interleave case is what it tests, beside its empty build
  lanes; the mock interleave case, which no change to the gate turned red, is gone.
- `estimator.selectivity` is gone: once `cardinality` read `marked` (the share and the mark in one
  pass), nothing outside the tests called it. The eight model tests of `test_estimator.py` read
  `marked`'s share instead of going with it.
- The observer is handed each lane's build frames and reduces them to a `KeySummary` itself, where
  the spec has it called with the `KeySummary`: a join can have several candidates, each keyed on
  its own build column, and the frames by lane are also what a stop's extraction takes.

## Second pass

- **`RuledStatistics` wrapped once.** A stage hands `decided` statistics already under rule 3, and
  `ordering` wrapped them again, so the key sets rule 3 resolved were recorded in the inner
  wrapper and left out of `asked`. `ordering` now wraps bare statistics only. Sections made again
  with `--query`: tpch q7 and tpcds q15, q24, q85, O at `tp1-single` and OF at all five modes
  (24 sections). Their `.ordered.txt` gained `asked` lines, orders unchanged; the 52
  `.costs.txt` and `.survivors.txt` files are byte for byte what they were.
- **The gate on the corpus.** tpcds q66 at `tp4-single`: four of its eight joins have a build
  lane that emits no batch; with `_is_built` back at `all(self.emitted[…])` the run gets four
  `BuildDone`s, with it eight. q33, q56, q60 at `tp4-single` and q33, q2 at `tp4-sized` keep a
  `BuildDone` per join even without the gate, which is why q33 could not serve.
- **`run_adaptive` refuses** `Fidelity.ENGINE` or an observer with a finite threshold: a replan
  keeps neither the lanes held as None nor the swapped mappings.
- **One of each.** `engine_plan.preorder` replaces the copies in `stages.py`, `in_flight.py`,
  `rule_r.py`, `names.py`, `engine_nodes.py` and five tests; `whole` moved to `cost.py` (which
  `join_order` imports, so it could not import back); `cost.join_bytes` and `plan_cost` take the
  samples and `rounded`, and `rule_r`'s own C_out is gone. The drift test holds every `.ordered.txt`
  section, the guard's figures included, byte for byte after it.
- `gen_samples.py` rounds `null_ppm` by `whole`: the same bytes for both benches. A dataset test
  writes the samples again and compares them byte for byte.
- The six long module docstrings are at most ten lines; `adaptive.py`'s per-event text moved to
  `BuildDone`, `BuildExceeds` and `extraction`.
- Tests: the cheap tier 651 (59 files), dataset-matrix 23, all green here; `test_reference.py`
  16 with every section over its present inputs.

## Third pass

- **Every stage writes `.ordered.txt` and `.survivors.txt`.** F's `.ordered.txt` is made at plan
  time over the written plan (`ordering(..., reorder=False)`): each cluster `written`, its
  relations and q20's condition, no set asked (nothing is solved), no guard line, no plan text;
  then the per-node lines. O's `.survivors.txt` comes from the observer with `filtering=False`:
  each `BuildDone` with its estimated and true rows, every scan `untouched`. The drift test holds
  F at all five modes too.
- F's `.ordered.txt` at all five modes, and OF's again, were written from what each decides at
  plan time, the call the worker and the drift test make, without the runs; O was run again
  whole for both benches (48 and 82 runs, about six minutes at `--jobs 2`, 0 failed), both its new
  file and its order lines. OF's sections that moved: tpch q7 and tpcds q15, q85 at all five modes,
  their `asked` lines only. Every `.costs.txt`, `.survivors.txt`, `.cpu.txt` and
  `differences.txt` that was committed before (70 files) is byte for byte; O's `inputs.txt` moved
  in the code digest only.
- `asked` lists a set's columns in schema order (`Statistics.columns`), as `table-stats.md`'s
  decision log line does: 4 of the 7 committed sets moved (orders, customer,
  customer_demographics, web_returns).
- A test reaches the `skipped <reason>` line of `.survivors.txt` through `render_survivors`.
- Tests: the cheap tier 655 (59 files), dataset-matrix 23, all green here.

## For the next stage

- `run_adaptive` (`replan.py`) refuses `Fidelity.ENGINE` or an observer at a finite threshold;
  OPF's stop needs that lifted, with the lanes held as None and the swapped mappings kept through
  the replan.
- `rule_r.ordering` takes no `known=` for measured figures yet.

## Run log

- Process slip: `in_flight.py` was written before its tests; the tests were then checked by
  mutation (each goes red with its rule removed). `rule_r.py` was written right after its test
  file, before a red run; checked by mutation the same way (the slack at 1.0, rule 1, rule 6 and
  the bounded case each turn a test red).
- The gate's interleave test passes without the gate too (the mock's lanes finish together); the
  uneven-lanes and empty-lane tests are the ones that go red without it.
- A float equality in the sampled-`LIKE` test (`100 · 1/3 · 0.75`) failed on the last bit; held
  to 1e-9 since.
- The first sweep of the optimizer tests ran the corpus-tier files too and was stopped; the
  cheap files ran alone after. `test_call_cost_measured.py` fails here for want of the sf40
  record, which is not fetched on this host.
- Plan-time orders of every golden under no condition, condition 1 and condition 3 (tpch 6–14 s
  per mode, tpcds 148–328 s per mode for the three together): rule R walls tpch q5 at every mode
  and nothing of tpcds; the guard reverts tpcds q54 at every mode and q52 at the `tp4-*` modes.
  Condition 1 changes the plans of tpch q20 and q9 (q9 at three modes) and nothing of tpcds;
  condition 3 changes tpch q2, q9, q18, q20, q21 and tpcds q4, q11, q23, q34, q64, q73, q74, q91.
- The conditions' runs (stage O at `tp1-single`, OF at the modes each condition changes, with and
  without it; 168 runs, about 80 minutes beside other work on the host): q20 1.000 under either,
  from 1.146–1.194 without. Condition 1 gives up 5.8 MB of other queries' saving (q9 alone),
  condition 3 10.8 GB (q9, q18, q21 walled; tpcds q64 walled, 1.023 over written at
  `tp4-rowgroup`). Condition 1
  chosen; figures in `llm-wiki/artifacts/prototype-stages/conditions.md`.
- A `pkill -f` whose pattern was in its own command line killed the shell running it; and a
  `pgrep -f` wait matched its own `bash -c`, so it waited on itself. Patterns bracketed since.
- The stages, each `run.py --reference --stage S --bench B --jobs 1`, 0 failed, every answer
  DuckDB's: tpch F 240 runs in 5,972 s (beside the conditions' runs and another job on the
  host), O 48 in 330 s, OF 240 in 2,387 s; tpcds F 410 in 5,369 s, O 82 in 344 s, OF 410 in
  3,889 s (F and OF of tpcds in parallel). 18,291 s in all, about 1.8 of the written stage's
  10,031 s, plus the conditions' runs.
- No query of any stage over 1.10 of written; the most is tpcds q24 under OF at the four-lane
  modes, 1.060. Figures in `llm-wiki/artifacts/prototype-stages/stages.md`.
- `test_reference_corpus.py`'s default-run test failed once while stage runs were writing under
  the reference (it lists the reference before and after); green with nothing else running.
- The samples of the stage test: tpch q2 and tpcds q1, the cheapest whose filters fire and whose
  order moves.
- The samples test was shown red by an edit to the tpch samples, a few seconds long, while tpch
  q7's sections were being made again; the stale test, green after, shows they recorded the
  restored samples' digest.
