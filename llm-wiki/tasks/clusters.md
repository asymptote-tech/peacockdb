# The engine finds the reorderable join clusters and their walls as the reference does

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

Before DPhyp can order anything, the tree is cut into clusters of joins that may move, with the
walls between them, the conflicts a non-inner join brings, and rule R deciding which clusters keep
the written order (`optimizer-port-design.md`, sections 3.1, 3.5, 4.4 and 8). This task ports that
over GpuNodes, with the cluster text equal to the reference's. No order changes yet.

## What it leaves

- `optimizer::cluster`: cluster, edge and tree types; relations numbered by the seed tree's loader
  ordinal, a relation of several loaders taking the lowest (3.1).
- Walls and one-row cross joins (#320); conflict detection (TES) as the prototype's
  `conflicts.py`; an unknown join type is a wall, with a test (8).
- Rule R over `estimator`'s per-statistic lookup: a cluster with a lacking statistic keeps its
  order and orientation whole, and the decision log names the first lacking table, column or set
  (3.5).
- `unwire`, the inverse of `wiring-split`'s `wired_join` (off a join: merge, emit, coalesce, the
  `IS NOT NULL` filter), and the lasting test of 3.1: every hash join of the three benchmarks at
  three modes, taken off and wired again, gives an identical tree. The `plan` delegates for
  `co_partitioned`, `drop_null_keys_below_shuffle` and `can_be_null` that it calls.
- One case per shape of section 8: NOT IN's rewrite, promoted `IS NOT DISTINCT FROM`,
  `__rowmarker__`, a limited scan, mark joins, interleaves, grouping sets and DISTINCT, empty sides;
  each states what it does to the cluster and to the lift.
- The decision log's cluster lines: relations, the wall and its first lacking statistic.
- From `estimator` (9): the statistics reach `optimize` here, which `plan_optimized` drops until
  then. The cluster text holds without the `asked` lines and rule R's set walls, which come with
  `join-order` (12).

## Needs

`estimator` (9), `wiring-split` (10); stage O's clusters from `prototype-stages` (2b).

## Settled

- Clusters, walls, TES and one-row cross joins are kept from the prototype by decision (4.4).
- Rule R's measured cost on the committed sidecars (3.5) and its acceptance on data without a
  composite list (section 14, call 12).
- Parity: cluster text against the stage's committed reference (5.1).
- A test runs rule R over HyperLogLog counts (3.5).

## Waits for the figures

- Stage O's cluster text per (query, mode) and its named differences.
- Which clusters rule R walls under exact and under HyperLogLog counts, as the oracle.

## Scope, roughly

`optimizer::cluster` (new), `plan` (`unwire` and delegates), the decision log's lines, the
section 8 cases, parity tests; `architecture.md` on clusters.

## Verification bar, roughly

Cluster text equal to the reference outside its named differences; the re-wire test at every hash
join; the section 8 cases green; every golden unchanged; the pipeline's CPU jobs green.
