# A build's keys prune the scans its join probes, in the same run, on the written plan

Kind: production

Status: outline. Its figures, bounds and test lists are written after `prototype-stages` (task 2b),
from its stage figures; until then this file fixes the scope.

The first rule of the port (`optimizer-port-design.md`, sections 3.3 and 4.1): at each `BuildDone`
the observer reads the build's `KeySummary`, prunes the row groups of every unstarted scan its join
probes, and hands the driver the survivors. It runs on the written plan, dark: the opt cells keep
every rule off, and only this task's tests turn it on.

## What it leaves

- The candidate, lift, NULL and survival rules of the prototype (`dynamic_filters.py`), ported to
  `optimizer` as a `RunObserver` over GpuNodes: which builds are candidates, how far a filter lifts
  through the probe side to a scan, which scans and key columns it reaches, which row groups
  survive.
- Survivors from the footer: each row group's minimum, maximum and NULL count against the build's
  range, NULL presence and up to 50 values, read through `table-stats`' footer range reader and
  cache, converted to `i128` by `key-stats`' functions.
- The decision log's filter lines: per filter its scan by loader ordinal, its survivors, the build
  that reached it (design section 3.4); the run output's observer total.
- The observer plugged into every door that runs with it: the opt cell's entry, the benchmark's opt
  arm, `plan_and_run`'s observer input.
- From `estimator` (9): stage F's survivors are compared without a build's estimated rows
  (`estimated=`), which print with the order on (`join-order`).

## Needs

`prototype-stages` (2b: stage F and its named differences), `key-stats` (5), `table-stats` (8);
through them `build-gate` (4) and `opt-identity` (3).

## Settled

- In flight on both plans, one pass; the prototype's rounds are the schedule's own (4.1).
- The override's refusals and the batch rule are the driver's, from `build-gate` (3.3).
- A failed `KeySummary` is an error in a corpus or benchmark run (3.2); the production fallback is
  `probe-first`'s.
- Survivors keep every group with a matching row: absent, truncated, NaN, decimal-scale and
  absent-NULL-count footers each get a crafted file; lifts stop at limits (section 11).
- Pruned equals unpruned over every join type, side and NULL; device equals CPU, run text and
  decision log byte for byte (section 11, 5.1).
- Dark-rule check: the CPU corpus with `filters` on, in tests only, answers against written and
  bytes under the bar; nothing from that run is committed (5.1).

## Waits for the figures

- Stage F's survivors per (query, mode) as the parity oracle, and its named differences: which
  scans the engine's schedule starts where the prototype's does not.
- Whether any stage-F query exceeds 1.10 of written, and its condition if one is proposed.
- The list of queries and modes for the device tests (the largest pruning, the empty lanes, the
  interleaves).

## Scope, roughly

`optimizer` (the observer, the rules, the log lines), `test_support` (the opt cell's entry with the
observer, a test switch to turn `filters` on), the corpus tests, `architecture.md` and
`build-test.md` sentences on run-time filters.

## Verification bar, roughly

Invariance with every switch off; the dark-rule run green; parity of survivors with stage F outside
its named differences; device equals CPU; the pipeline green, `gpu-tests` by a dispatch.
