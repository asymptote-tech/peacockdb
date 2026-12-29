# The join order is on in the opt cells, with filters in flight, held to stages O and OF

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

The enabling task of `join-order` (`optimizer-port-design.md`, sections 5.1, 5.2 and 9): `order` on
in the `opt` cells beside `filters`, every opt golden made again and held to stage OF, and one cell
with `order` alone held to stage O. It closes #20.

## What it leaves

- `order` on in the `opt` variant; a new variant with `order` alone, one opt cell at `tp1-single`
  (5.2); every opt golden and decision log regenerated at five modes, pbench included.
- "At the most" against stage OF, and against stage O for the `order`-alone cell; the floor on
  reordered clusters added to the floor on fired filters (5.1).
- Stages O and OF's named-differences lists filled, with their tests.
- The HyperLogLog pass: one CI pass at sf1 that reads the HyperLogLog sidecars, opt over written
  only (3.5, 5.2).
  `estimator` (9) lists each node whose figures differ between the exact and the HyperLogLog
  sidecars in `llm-wiki/artifacts/estimator/`; the mark-count parity of stages O and OF holds by
  the same naming of columns.
- Parity in the opt cells, pointed at stage OF, with "At the most" and the floor. Parity, pbench's
  rule included, runs only with exactly `filters` on. Once `order` is on, it stops, and no test goes
  red for it. `test_support/stage_f.rs` compiles in stage F alone.
- The whole sf40 orders check (5.1):
  - the generator of the sf40 plans and decision logs, and their file format under
    `testdata/goldens/<ds>.sf40/`;
  - the digest of the sf1 node lines they are made beside, and its CI test;
  - the sf40 data on a local disk for the generator.

  Ratios and orders that differ from sf1's are reported in `llm-wiki/artifacts/order-on/`. From
  `estimator` (9): the sf40 samples, `testdata/stats/<bench>.sf40.samples`, written by
  `peacockdb analyze` beside the sf40 sidecars and committed with the first sf40 plans the order is
  on for.
- The planning budget checked on sf40: each count of the sf40 plans against the limit that
  `join-order` set from sf1 (section 6). A count over its limit changes the limit here.
- A replacement for `filters-on`'s node-line check, which holds only while no rule moves a plan.
  The digest calls that check's function, `test_support::planned_node_lines`.
- q20's condition 1 on with the order, held within the bar (4.3).
- From `clusters` (11):
  - the statistics in the device opt cells, and the HyperLogLog pass in CI;
  - one null-key test from three: that of `filters` (`optimizer/filters/candidates.rs`), the
    finder's, and `can_be_null`, which the order reaches through `wired_join`;
  - one loader-ordinal function from three: `filters`' `LoaderOrdinals::written`, the finder's,
    and the carried ordinals.
- From `join-order` (12):
  - the device cases, where no device was available there;
  - the text at `tp4-sized`. The prototype keeps the written plan's batches at every mode
    (`EM/optimizer/pipeline.py:42`), so a loader that the engine sizes again differs from stage
    OF's. This task measures and names those differences;
  - the null-key filter of a new join at four lanes, `wired_join`'s against the prototype's, in
    the OF parity;
  - the end-to-end, join-fixture and whole-plan suites with `order` on (design section 5.1,
    "Answers");
  - the sf40 plans held to the planning bounds, and the refused written plans that fit ordered at
    sf40 listed;
  - the floor on reordered clusters, read from the `cluster` facts' verdicts.

## Needs

`filters-on` (7), `join-order` (12).

## Settled

- The bytes check, coverage, device equals CPU, done only with a green dispatch (5.1).
- `OptimizerKnobs::default()` and the CLI's default stay off (5.2).
- #20 closes; not a logical rule (section 13).
- The risk that sf40 picks orders sf1 never priced is shown by the sf40 orders check (5.4).

## Waits for the figures

- Stages O and OF's ratios and tolerance per (query, mode), and their named differences.
- The floor on reordered clusters.
- Which queries the HyperLogLog pass orders differently from the exact counts (q17, q25 and q29
  by the prototype's figures).
- The CI minutes the pass and the regenerated cells add.

## Scope, roughly

The variants' knobs and the `order`-alone cell in the registry; regenerated opt goldens; the
checks and their red tests; the HyperLogLog pass in `pipeline.yml`; the sf40 generator, its digest
test and `testdata/goldens/<ds>.sf40/`; the pages' sentences on what is on.

## Verification bar, roughly

Bytes, coverage, "At the most" against O and OF, floors and sf40 digest green; the HyperLogLog pass
green; every written golden unchanged; the pipeline green on the final commit, `gpu-tests` by a
dispatch.
