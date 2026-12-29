# estimator — detail

## Routing

- Branch `ENS-estimator`. CPU only, through `scripts/build-test.sh`; the sf1 datasets linked in.
- A file written from inside the build image must sit under the worktree: the image mounts it and
  nothing beside it (an `--out` outside it fails with `Permission denied`). Scratch output goes to
  the ignored `target-img-25.02/`.

## Run log

- **Parity on the first full run:** every node line of stage F at the five modes in both benches,
  every mark count and every OF guard equal, the refused sets equal; counts in
  `artifacts/estimator/`. The target was then shown able to fail: the default selectivity moved
  from 0.2 to 0.21 turned tpch at `tp1-single` red with 67 differences, and its own cases plant a
  figure, a mark count, C_out, a missing node and a one-sided refusal.
- **pbench's samples:** written by `peacockdb analyze testdata/pbench.sf1 --exact` and compared
  with what `gen_samples.py` wrote for the same data before the script was removed: equal byte for
  byte. The sidecar `analyze` wrote beside them equals the committed one.
- **The sweep** is clean over the three benches, with and without the samples; the HyperLogLog
  rendering estimates every plan the exact one does.
- **Invariance:** the plan goldens are in `--lib`, green; the opt cells, which now carry the
  samples, equal their written goldens in `test_cpu_corpus`.
- **Cases added after the first full run, each seen red first:** a `differences.txt` line exempting
  only its own `Kind@<post-order>` node (three cases red while a listed query hid all its
  differences); a width that is not finite or is negative found unsound; a group of no rows without
  statistics leaving the bounds unknown (bounds 3 to 7 before the flag); `analyze` writing nothing
  when a table cannot be sampled (the sidecar was written before); a commented-out parity line
  refused by the CI guard. The cases that hold existing behaviour (the refusals and lacking columns,
  the whole-table figures, the scan of no group, C_out over nested-loop and cross joins) went red
  under one planted change each, which was then reverted.
- **Cases added after that, each seen red first:** two scratch directories of one name apart;
  a listed node of a section no estimate compared (refused on both sides, or not in F) reported;
  a trailing `#` comment refused by the CI guard; `analyze`'s error the sampler's exactly. The
  exact post-order places of a branching tree, which already held, went red under a walk planted
  right to left, which the sweep's permutation check accepts. `stats`' own `scratch` is numbered
  the same way; none of its names repeats today, so it gained no case.
- **A sink's width:** an unload declares no columns, so its width is 0 though it carries its
  input's; the case went red under a width planted for columns without a field.
- **`hll-against-exact.tsv` made again** from the target's printed rows by the README's command:
  byte for byte the committed file.

- **The final run, on the final tree, CPU, through `scripts/build-test.sh`:** both builds,
  `rust-only` with and without `test-support`, without a warning; `--lib` 1424 passed and 2
  ignored; `test_estimate_parity` 29; `test_cpu_corpus` 3574; `cli` 5; `test_corpus_goldens` 68,
  `test_cost_model` 3, `test_golden_format` 41, `test_crate_privacy` 1; cost-report 57 and 62;
  `test_reference_stages.py` 2, with `PEACOCK_DPHYP_LIB` the release `libpeacockdb_dphyp.so`.

## Decisions

- **Where the types live.** The estimate's types (`Estimator`, `Estimate`, `Column`, `Lineage`,
  `Figures`, `Bound`, `EquiJoin`, `Resolution`, `Ask`, `Inputs`) are declared in `optimizer/mod.rs`
  with `pub(crate)` delegates, the work in `optimizer/estimate/`; no re-export. `whole` is
  `optimizer::whole`, which `stats`' samples also use for `null_ppm`.
- **Node addressing.** An estimate is read by the node's index in a preorder walk, children left
  to right, which is the order stage F prints. Nothing is keyed by pointer.
- **The first pass runs with no class**, which is the prototype's estimate before its classes
  exist; the second joins the first pass's equi-join edges between base columns.
- **The mark's text** is the plan text's (`plan_text::expr_text_naming`), each column named as
  the node's input names it, `@<index>` only where names collide; AND and OR chains are refolded
  left-deep first, so a conjunction's text is the same however DataFusion nested it. Parity
  compares counts only, as the spec says.
- **Rule 3 over the tree's own scans.** `resolution` answers for columns some scan of the tree
  reads: their whole-table rows and NULLs come from that scan's footers. A column the catalog
  lacks, or one with no whole-table figures, resolves unknown. Every set rule 3 is asked about in
  a join is of scanned columns, so nothing is lost.
- **The asks** are recorded only between `record_asks` and `asks`, first resolution kept, in the
  order first asked, columns in the file's schema order from the footer
  (`FooterCache::flat_columns`).
- **The samples file**: one with no heading is a file of no column, not an error; a value before
  any heading, or an escape other than the four, is an error naming the line. A `LIKE` whose
  pattern is not a literal, and every ILIKE, keeps the default and its mark.
- **The renderer** (`test_support::estimated_plans`) plans exactly as the plan goldens do, with
  the written knobs, and returns lines, mark counts, C_out, unsound figures and the estimate's
  time, so the parity target, the sweep and the HyperLogLog list share it. Its `pub` signature
  names no engine type.
- **The tests' toy datasets** are written as parquet and counted by `analyze` itself, where the
  prototype wrote its sidecars by hand: the estimate reads them through the catalog and the
  footer cache as production will.
- **Dead code.** `mod estimate`, `Estimator` and its `impl` allow `dead_code` only without
  `test-support`, whose parity renderer calls them. What DPhyp's trees ask (`estimates`,
  `equi_join`, `typed`, `shaped`, `key_ndv`, `resolution`, the asks) has no caller before
  `join-order`, and those eight methods carry a plain `allow(dead_code)` with that reason; without
  it the `test-support` build warns on each.
- **C_out reads no tree.** `new` keeps each join's preorder place and output fields, and
  `join_bytes()` prices them from the estimates, so no tree can be passed that is not the one
  estimated. A tree DPhyp orders is priced by an `Estimator` of its own.
- **Named differences** are read as `reference.py` reads them, four fields to a line; a
  `Kind@<post-order>` line exempts that node of the engine's tree alone, found through
  `EstimatedTree::posts`, its line and mark count, and the node must still differ. `scan`,
  `cluster` and `answer` lines are other stages' and the answer's.

## Departures from the spec

- **No re-exports.** *Scope* names `optimizer/mod.rs`' re-exports; the layout allows none, so the
  estimate's types are declared in `optimizer/mod.rs` and `Estimator`'s methods delegate to
  `optimizer/estimate/` (*Decisions*).
- **Files outside *Scope*:** `plan_text/mod.rs` and `plan_text/expr_text.rs`, the column naming the
  mark's text needs; `peacockdb/src/main.rs`, `analyze`'s help naming the samples;
  `peacockdb/tests/cli.rs`, `analyze`'s samples held to the committed file; the tickets #16, #20,
  #73, #141 and #146, which named #19 as the estimate's absence; the board's row 13, the sf40
  samples handed to it.
- The sweep and the HyperLogLog list ride in the parity target, which already plans every sf1
  query, rather than in targets of their own.

## Own mistakes

- **The estimate's core was written before its `--lib` cases**, which were then ported from the
  prototype and passed on their first run but one. That one was the test's own value: an asked
  set of `f` and `d` is bounded (11 × 89 values within 1,000 rows), not unknown. The cases'
  power to fail was shown afterwards instead, through the parity target's planted change.
- `pub(super)` throughout `optimizer/estimate/`, which the layout forbids
  (`visibility::nothing_is_pub_super`); made `pub(crate)`.
- An `--out` path outside the worktree for the image's `analyze`; see *Routing*.
- `loop_join`, a test helper no case called, warned in the `--lib` build, which was first reported
  clean; a nested-loop C_out case now calls it.
- Two values in the later cases were the tests' own mistakes: NaN rows hold one problem, not two
  (an NDV against NaN rows compares false), and the toy's sidecar is `toy.sf1.json`.

## What a later merge must recheck

- Any change to the planner's trees moves stage F's node lines only if the reference is made
  again: the parity target compares the engine's plans with the committed reference, so a plan
  change and its reference move together.
- The `--lib` count in `build-test.md` is 1,426 here; a merge that adds lib tests adds to it.
