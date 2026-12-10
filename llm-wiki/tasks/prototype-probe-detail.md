# prototype-probe — detail

## Routing

- Branch `ENS-prototype-probe` from `ENS-prototype-stages` (`d5cc4f94`), in a worktree of its own.
- CPU only, all local, in the build image (`scripts/build-test.sh`), the DPhyp library
  `target-img-25.02/release/libpeacockdb_dphyp.so` as built before; the crate did not change.
- 8 cores, the host shared with another build: every run at `--jobs 4` or less, in the
  background.

## What was built, and the calls made

- **`probe_first.py`** holds the lost test, the pre-runs, the bound, the pruning and the overlay;
  `stages.py` holds the two workers, `run_probe_first` and `run_stop`, over one `_probed`.
- **The lost test** takes the candidates from the written plan (`Builds.FILTERED`, grouped by
  join) and judges each (scan ordinal, column) by the `Builds.FILTERED_OR_JOINED` candidates of the
  ordered plan, keyed by the scan loader's ordinal, which both plans share once numbered. The
  first reaching build in pre-order is the one named.
- **A pre-run's path** runs from the build side's top down to the cluster's relation root (the
  `MultiJoin` relation whose root it reaches); a candidate whose join is in no cluster reads down
  through wiring, picks and `IS NOT NULL` filters. Each path node records the relation's ordinal
  of each of its columns (a pick renumbers them) and the relation's columns a null-key filter at or
  below it dropped.
- **The pre-run's plan** is the relation root, a `GpuProject` to the columns read only where it
  holds more, a `GpuMergePartitions` to one lane where it has more, and a `GpuUnload`. The columns
  are `SetEstimates.needed` of the relation, the join's keys, and the columns a null-key filter
  above the relation tests, so the figures above that filter can drop its NULLs from the pre-run's
  rows. Its run is under `Fidelity.ENGINE`, priced from the same driver in both widths.
- **The overlay** is keyed by `id` of the nodes of the written plan pruned, reached by the route
  (child positions) from the root to the build side: `remapped_scans` copies only the paths to the
  scans it swaps, so every path node is found again by its position. Each node's figures: rows less
  the NULLs its null-key filters dropped, a projected column's NULL share and NDV (at most the
  rows), an unprojected column's estimate with its NDV capped by the rows, each key set's NDV with
  NULL rows out. `Estimate.key_sets` holds them by the node's own ordinals; `_key_ndv` reads one
  where the join's keys on that side are exactly the set.
- **The NDV at tp4 is the measured NDV capped by the node's rows,** not by each lane's: the
  pre-run is merged to one lane and its figures stand for the node whole. The estimator reads a
  node's NDV whole, never per lane, so a per-lane cap had nothing to read it.
- **Measured estimates carry no default mark.** Under the overlay a node's estimate is the
  measured one; the marks of its children are not merged into it.
- **The second order** is `rule_r.ordering(pruned, …, overlay=)`: the written plan named and
  numbered already, so its nodes are the overlay's. Rule R, the guard (both plans priced with the
  overlay) and q20's condition as O.
- **The estimated cost** (`cost.estimated_cost`): per node not free, whole rows times its row's
  width, whole, into its conf category; the total as the conf's multipliers total a run
  (`RunCost.total`). An unload's row is its input's. The category of a kind is the conf's
  (`CostModel.category_of`, made public).
- **The bound** compares each pre-run's estimated cost with the written plan's, both under the
  samples q20's condition reads. All or none: one pre-run past it and none runs.
- **Reuse.** OPF reuses OF's sections (survivors and costs, its `fired` line with `probes=0`)
  where nothing runs first; stop reuses OPF's where OPF ran nothing first (its `fired` line at
  `probes=0`) and no line of OPF's `.survivors.txt` would stop (`stages.stops`, the replan's own
  test on the whole numbers the line holds). A worker that
  reuses gets the reference's root (`reference.workers(out)`, a `functools.partial`), and its
  section records the reused stage's sections' digest as an input (`READS`), so a moved OF or OPF
  section makes the section again. `costs()` reads the reused section's `optimized`, `probes`,
  `stopped` and `pandas` lines and adds the run's own pre-runs and stopped runs.
- **A query whose pre-runs leave O's plan reuses OF's run** (tpcds q3 at the four-lane modes:
  its pre-run keeps every row group and the order made again is O's), its pre-runs paid on
  `probes`. Its run would differ from OF's only in the estimates its observer records, the
  overlay's; for q3 those `.survivors.txt` sections are OF's byte for byte (checked before the
  change, and every committed OPF section stayed byte for byte after it). Stop does not decide
  from that section: after pre-runs it runs again, its observer estimating with the overlay, so
  OF's estimates never stand in for the overlay's.
- **The stop** runs the stage's planner (`StagePlanner`) through `run_adaptive` at
  `DEFAULT_THRESHOLD`: the replan orders with `ordering` and the overlay, carries the mappings
  filters in flight swapped (`driver.mappings`, `_swapped`, `remapped_scans`), and a build lane
  that got nothing is None in the memory source's frames. `run_adaptive` lost its refusal of
  `Fidelity.ENGINE` for this. Each stopped driver is priced into `stopped`. The `fired` line adds
  `stops=N`; filters and pruned are summed over every run's observer.
- **The candidate pre-runs are numbered from 1** by ascending lowest loader ordinal, as the spec
  has it and as `multi-plan-runs.md` numbers the engine's, so the two engines' pre-run `k` is the
  same build.

## Departures

- **A column's NDV at four lanes is capped by the node's rows, not by each lane's**, against
  `optimizer-port-design.md`, section 4.2, item 5 ("clamped per lane at tp4"): the estimator holds
  one estimate per node and none per lane, so there is no per-lane NDV to cap. Stated in
  optimizer.md's "Lost builds first (OPF)".
- **Stop does not resume OPF's run at the first `BuildDone` it stops at** (the spec's "reuses OPF's
  run up to the first `BuildDone` it stops at"). It reuses OPF's whole section where OPF ran nothing
  first and no build would stop, and otherwise runs the query again from its start, pre-runs
  included, at `DEFAULT_THRESHOLD`; after any pre-run it always runs again. The prototype keeps no
  run mid-flight to resume, and its run is deterministic, so the run up to the stop is OPF's and
  its priced bytes on `stopped` are what a resume would price (tpcds q25 at the four-lane modes,
  run where it had been reused, gave its section byte for byte). After pre-runs OPF's survivors may
  be OF's, estimated without the overlay, so stop does not decide from them. Stated in
  optimizer.md's "The stop".

## Run log

- **Tests first, each seen red:** `test_cost.py` (the estimated cost), `test_default_mark.py`,
  `test_cardinality.py` (the overlay and key sets), `test_rule_r.py` (the overlay through the
  order and the guard), `test_replan.py` (the engine's fidelity, the carried mappings, the stop
  test on a survivors line, a key holding spaces), `test_probe_first.py` (the spec's five, the
  module missing), `test_reference.py` (pre-runs and stopped runs priced, a reused section, a
  reused section that moved). Mutations seen red after green: the replan's carried mappings
  dropped, the stop test at `>=`, the null-key filter's NULLs kept in the figures, the bound's
  admission at `<`.
- **Corpus runs**, `run.py --reference`, four workers:
  - OPF at an infinite bound over both benches, 650 sections, 159 s: 29 sections lost, all
    tpcds; no query over 1.10.
  - The bound chosen from those shares (`artifacts/prototype-probe/bound.md`), then OPF made again
    with `--query` for the six tpcds queries that probe, 30 sections: q3 at `tp1-rowgroup` is now
    kept out, its section OF's. The same 30 made once more after a rendering change (an NDV
    printed whole, not truncated): every section byte for byte, only `inputs.txt`'s code digest
    moved.
  - stop over both benches, 650 sections, 884 s, two failed: tpcds q59 at the tp1 modes, where a
    build's key is an expression whose name holds spaces (`x.d_week_seq2 - Int64(52)`) and
    `stops` split the survivors line on them. Fixed to read the line's last three fields, with a
    test; the resumed run made the two.
- **q13's ratio, 0.410 against section 2's 0.570, is the reader's.** A one-off run of OPF's plan
  with `store_sales` read 13–23 in place of the six survivors prices at 0.570 exactly; it is not
  committed (`artifacts/prototype-probe/opf.md`).
- **Checked byte for byte with `cmp`:** every tracked file under `testdata/reference/` and
  `testdata/goldens/` (FULL, `written`, F, O, OF) against the branch's base, 155 files, none moved.
- **The cheap tier:** 670 tests, all green (`test_reference.py` once red mid-run, on stop's
  sections while the stop run was writing them; green over the finished reference).
- **The dataset tier, locally:** its nine files, 25 tests, all green, `test_reference_probe.py`
  among them.
- **Second pass, tests first, each seen red:** `test_reference.py`, a stop over a planted OPF
  section where no build would stop (nothing runs, OPF's costs reused, `stops=0`; the branch was
  there already, so red on its test inverted) and a reused section priced under another conf
  refused by name (`cost_report.read_run`, now the one parser of a priced run, `reference._priced`
  through it); `test_reference_probe.py`, tpcds q3 at
  `tp4-single` reusing OF's run and paying its pre-run, and the samples' outcome per mode (tpch
  q2 reuses OF at OPF and stops only at the four-lane modes); `test_reference_stages.py`'s order
  test over OPF's plan-time lines (`probe_first.planned`, the lost verdict, the pre-run plan and
  the share against the bound), red on its import first.
- **The order test, red on a planted drift with no regeneration:** the lost test's reach taken
  from filtered builds only makes tpch q2 lost at its five modes, and the test names those five
  sections; restored, green.
- **OPF made again with `--query`** for tpcds q3 q13 q17 q25 q29 q85 after OF's reuse for q3:
  every section byte for byte, only `inputs.txt`'s code digest moved. The 155 tracked files under
  `testdata/reference/` and `testdata/goldens/` against the branch's base: none moved.
- **After the second pass:** the cheap tier 672 tests, all green; `test_reference_probe.py`,
  `test_reference_stages.py` and `test_reference_corpus.py` 9 tests, all green.
- **Third pass:** stop reuses OPF's run only where OPF ran nothing first (`probes=0`); a test with
  OPF at `probes=1` and no stopping line, red while stop reused, green once it runs. Stop made
  again with `--query` for tpcds q3 q13 q17 q25 q29 q85, 30 sections: every `.costs.txt` byte for
  byte, only `inputs.txt`'s code digests moved. tpcds q25 at the four-lane modes, which ran three
  pre-runs and stops nowhere, now runs where it reused, to the same section.
- **Fourth pass:** pre-runs numbered from 1 (`test_pre_runs_are_numbered_from_one_by_their_lowest_loader`,
  red at 0 and 1, then green); OPF made again with `--query` for tpcds q3 q13 q17 q25 q29 q85, 30
  sections: only `.ordered.txt` moved, and only in its `pre-run` numbers; `.costs.txt`,
  `.survivors.txt` and every stop file byte for byte, `inputs.txt`'s code digests aside.
- **FULL through the rewritten `run_adaptive`:** `run.py` in its default mode for tpcds q16 (one
  replan) and q64 (eight) at `tp1-single` into a temporary `--out`: their sections of
  `.costs.txt`, `.cpu.txt`, `.optimizer.txt`, `.plandiff.txt` and `.optimizer.md` equal the
  committed goldens byte for byte.
- Fourth pass, tests: the cheap tier 674 of 674; `test_reference_probe.py` 3/3 and
  `test_reference_stages.py` 3/3.
