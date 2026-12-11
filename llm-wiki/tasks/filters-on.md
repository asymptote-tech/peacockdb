# Filters in flight are on in the opt cells, held to stage F

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

The enabling task of `filters` (`optimizer-port-design.md`, section 9): it turns `filters` on in
the opt cells' knobs, regenerates every opt golden, and holds the result to stage F of the
reference. It closes #16.

## What it leaves

- `filters` on in the `opt` variant; every `.opt.cpu.txt`, `.opt.cost.txt` and decision log made
  again at all five modes, pbench included.
- The "At the most" check (5.1): per query and mode, opt over written in the engine against stage
  F's ratio within the tolerance `prototype-widths` measured, or among stage F's named differences;
  and a floor on fired filters, so a rule that never fires is red.
- Stage F's named-differences list filled, with the test that each listed one still differs.
  `estimator` (9) found none in stage F's node lines, mark counts or OF's guard. From `estimator`:
  stage F's survivors are compared without a build's estimated rows (`estimated=`), which print
  with the order on (`join-order`).
- The sf40 orders check's first files: written and opt sf40 plans and decision logs per dataset
  and mode, and the digest of the sf1 sections they were made beside (5.1).
- The rule's fixes, if the opt cells show any.

## Needs

`filters` (6).

## Settled

- The bytes check: `opt <= 1.10 x written` per (query, mode), no exception list (5.1).
- Coverage: one opt section per enabled (query, mode) (5.1).
- Device equals CPU, done only with a green dispatch of the pipeline on the final commit (5.1).
- `OptimizerKnobs::default()` and the CLI's default stay off (5.2).
- #16 closes as a join-to-scan special case, by decision (section 13).

## Waits for the figures

- Stage F's ratios and tolerance per (query, mode), which make the "At the most" oracle.
- The floor on fired filters, from stage F's counts.
- Which queries enter the named differences, with their causes.
- The CI minutes the regenerated opt cells add, against the tiers `opt-identity` named.

## Scope, roughly

The `opt` variant's knobs; the regenerated opt goldens; the "At the most" and floor checks and
their red tests; `testdata/goldens/<ds>.sf40/`; `llm-wiki/artifacts/filters-on/` (sf40 ratios and
orders reported, not judged); the pages' sentences on what is on.

## Verification bar, roughly

Bytes, coverage, "At the most", floor and sf40 digest checks green; every written golden unchanged;
the pipeline green on the final commit, `gpu-tests` by a dispatch.
