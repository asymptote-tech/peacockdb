# The engine orders a join cluster by DPhyp and rebuilds it over GpuNodes, dark

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

The order itself (`optimizer-port-design.md`, sections 3.1, 3.2, 4.3, 4.4 and 6): each cluster
`clusters` admits is enumerated by `peacockdb_dphyp::solve`, oriented, and disassembled back into a
GpuNode tree wired by `wiring-split`'s functions; the guard keeps the written plan where the ordered
one prices dearer. `planner::plan_optimized` runs it with `order` on; the opt cells keep it off.

## What it leaves

- `optimizer::order`: the DPhyp call through the crate the prototype calls (not ported), with the
  same numbering, edge order and tie rule (3.1); C_out in bytes and the pair budget of 10,000 (4.4).
- Orientation (its term's open question is #294) and disassembly: the lanes of a new join by
  relation mask, the one-lane root, the hash restored where a node above reads it, where a residual
  goes, the root's output schema and names (3.1).
- Sizes: the seed tree sized, ordered, and sized again; the budget checked once, on the tree that
  will run (3.1, 3.2).
- The fallback: any error before the main run discards the ordered tree and runs the written one,
  logged; the optimizer returns errors and never panics (3.2).
- The guard (3.5, rule 7) and q20's condition 3, logged, unless `prototype-stages` chooses 1 (4.3).
- The planning budget in counts: DPhyp pairs, footer reads and estimator calls, set from sf1
  plans (section 6). `order-on` checks them on sf40 plans.
- `test_conflicts` ported: every order the TES admits, on every shape, against the written answer.
- The decision log's order lines: the order chosen, the guard's verdict, estimated rows per build.
- From `estimator` (9): the seed tree sized for ordering without the budget (3.2); DPhyp run with
  the estimate's ask recorder on, which brings the `asked` lines and rule R's set walls, tpch q5's
  the reference's one; which of the per-node figures and marks the decision log carries (3.4),
  this being the first task that estimates while planning; a build's estimated rows (`estimated=`),
  printed with the order on; the mark-count parity of stage O by the estimate's naming of columns.
- From `clusters` (11):
  - the `asked` lines and step 3 of rule R, with tpch q5's `walled lineitem(l_orderkey, l_suppkey)`;
  - rule R over HyperLogLog counts with step 3: q7 is not walled under rule 3's 0.98 slack (3.5);
  - the verdicts `reordered`, `kept` and `walled`, the fallback, the guard and stage O's text;
  - the chosen order in the `cluster` fact, and whether the fact carries the condition;
  - the hash a node above a cluster reads (`_reads_hash`, `_hash_joined_on`, `multijoin.py`);
  - a delegate for each wiring function it calls;
  - DPhyp's numbering, `-` last (`numbering`, `join_order.py`);
  - the shapes' answers under a new order, and `test_conflicts.py:218-236` ported;
  - the written order kept at the two one-row walls, `test_multijoin.py:479` and `:493`.

## Needs

`clusters` (11); stage O's orders from `prototype-stages` (2b).

## Settled

- Where the order is made: the GpuNode tree, between translation and validation (3.1).
- Determinism: every cost rounded before it is compared, inside the cost callback too (3.4).
- A refused written plan whose order fits is a gain, listed apart (3.2).
- The dark-rule check: the CPU corpus with `order` on, in tests only (5.1).
- A new order over GpuNodes has never been run; this task runs it first (3.1).

## Waits for the figures

- Stage O's orders and ordered plan text per query at `tp1-single`, and their named differences
  (the 18 of 868 loaders whose sizes differ, or others).
- q20's choice between conditions 1 and 3, with its cost on every other query.
- The planning budget's counts.

## Scope, roughly

`optimizer::order` (new): enumeration call, orientation, disassembly, guard, condition 3;
`planner::plan_optimized` and the pipeline's fallback; the decision log's lines; the ported
conflict tests; `architecture.md` and `build-test.md` on ordering.

## Verification bar, roughly

Ordered plan text and log equal to stage O outside its named differences; the dark-rule run
green (answers against written, bytes under the bar); the conflict tests green; every golden
unchanged; the pipeline's CPU jobs green.
