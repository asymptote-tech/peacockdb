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
- The sf40 orders check made again with the order on; ratios and orders that differ from sf1's
  reported in `llm-wiki/artifacts/order-on/` (5.1). From `estimator` (9): the sf40 samples,
  `testdata/stats/<bench>.sf40.samples`, written by `peacockdb analyze` beside the sf40 sidecars
  and committed with the first sf40 plans the order is on for.
- q20's condition (1 or 3) on with the order, held within the bar (4.3).
- From `clusters` (11):
  - the statistics in the device opt cells, and the HyperLogLog pass in CI;
  - one null-key test from two: that of `filters` (`optimizer/filters/candidates.rs`) and the
    finder's;
  - one loader-ordinal function from two: `filters`' `LoaderOrdinals::written` and the finder's.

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
- Which queries the HyperLogLog pass orders differently from the exact counts (2 tpcds queries by
  the prototype's figures).
- The CI minutes the pass and the regenerated cells add.

## Scope, roughly

The variants' knobs and the `order`-alone cell in the registry; regenerated opt goldens; the
checks and their red tests; the HyperLogLog pass in `pipeline.yml`; `testdata/goldens/<ds>.sf40/`;
the pages' sentences on what is on.

## Verification bar, roughly

Bytes, coverage, "At the most" against O and OF, floors and sf40 digest green; the HyperLogLog pass
green; every written golden unchanged; the pipeline green on the final commit, `gpu-tests` by a
dispatch.
