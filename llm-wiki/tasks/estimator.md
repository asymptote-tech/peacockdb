# The engine estimates rows and cost as the reference does, and nothing reads it yet

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

The order needs a cardinality and a cost for every node of a GpuNode tree
(`optimizer-port-design.md`, sections 3.5, 4.4 and 12). This task ports the prototype's estimator
(`estimator.py`, `cardinality.py`, `cost.py`) to `optimizer::estimate`, equal to the reference's
per-node estimates, and exposes the per-statistic lookup rule R reads. Nothing plans by it in this
task.

## What it leaves

- The estimate and cost API over GpuNodes: rows, NULL shares, NDV and width per node; C_out in
  bytes; the conf weight; every figure rounded to whole rows or bytes where the reference rounds
  (3.4).
- The per-statistic lookup over `table-stats`' catalog and the footer: rules 1–6 of section 3.5
  (base-table keys, keys that are no base column, sets of one table's keys with the 0.98 test, keys
  of several tables, width, filter columns), each answering the figure or the first lacking
  statistic.
- The default mark: an estimate carries the predicates it holds at a default selectivity.
- Overlays for measured builds, the input `probe-first` writes pre-run figures through (4.2, step
  5).
- The non-refusing sizing pass: `estimate` without the budget check (3.2).
- Rule 8: a set asked and not found goes to the decision log, so `analyze --asked` can count it.
- q20's condition 1 (a sampled `LIKE`), if `prototype-stages` chooses it (4.3).

## Needs

`prototype-stages` (2b: the per-node estimates of stage O, the default mark, the q20 choice),
`table-stats` (8).

## Settled

- Composite keys come from the sidecar's sets; a product larger than the table is never evidence
  of a key (3.5, rule 3).
- A string without a mean length counts its offset, 4 bytes (3.5, rule 5).
- LIKE, two-column, computed and aggregate predicates take 0.2 and are no lack (3.5, rule 6).
- Parity with the prototype: per-node estimates compared with the stage's committed reference,
  outside its named differences (5.1).
- #19 narrows; #294, #295, #297, #304 and #321 stay open as the prototype left them (section 13).

## Waits for the figures

- Stage O's per-node estimates as the parity oracle, and their named differences (the 9 queries
  whose sizes differ, or others).
- Whether condition 1 is chosen; if so, the sample's format and how `analyze` counts it.
- Which estimates differ between exact and HyperLogLog counts, for the HyperLogLog pass of
  `order-on`.

## Scope, roughly

`optimizer::estimate` (new), the lookup, the overlay type; `planner`'s sizing pass without the
budget; `analyze` for the sample if chosen; the decision log's "asked" lines; parity tests against
`scripts/exec_model/testdata/reference/`.

## Verification bar, roughly

Per-node estimates equal to the reference at every mode outside the named differences; every
golden unchanged; the pipeline's CPU jobs green.
