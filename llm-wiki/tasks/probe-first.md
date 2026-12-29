# Lost builds run first inside `plan_and_run`, prune at plan time, and stay dark

Kind: production

Status: outline. Its details are written from `prototype-probe`'s figures (stage OPF, the bound,
q20's condition 2 if chosen), once that task is done.

## What it leaves

The lost test, the pre-runs with their pruning, bound and failure rule, inside `plan_and_run`
(`optimizer-port-design.md`, section 4.2); the opt cells and the benchmark's opt arm moved onto the
door; the CLI's statistics and its failure rule. `probe_first` stays off in the opt cells: the rule
is dark, run on in tests only.

From `estimator` (9): the conf weight (`estimated_cost`, `cost.py:70-83`), read only by the
pre-run bound, with how production reads `cost_model.conf` (parsed today only in `test_support`),
its oracle OPF's `pre-run … written=` lines; the overlay of measured builds
(`probe_first.py:193-224`), whose only writer this is, keyed to nodes across a rebuild by loader
ordinals, and in `optimizer::estimate` what reads it: an overlaid node's figures in place of its
estimate before its parent reads them, no mark at a measured node, a join's key NDV read from a
measured key set; the mark-count parity of stage OPF.

## Needs

`prototype-probe` (2c), `order-on` (13), `gpu-session` (15); through them `build-gate`'s observer,
`key-stats`' `KeySummary`, `table-stats`' catalog, `multi-plan-runs`' sections of several plans and
`run_plans`.

## Settled

- The sequence: order, rule R, guard; the lost test; if it fires, every candidate runs first, each
  as its own plan; the main run with filters in flight, always (4.2).
- Candidates, reached and lost by (scan, key column) on the ordered plan; all or none (4.2, 1–3).
- A pre-run prunes at plan time every scan its candidate reaches on the written plan, under the
  filter's rules; the main tree carries the result as planned mappings, not re-sized (4.2, 4).
- A pre-run's rows, NULL shares and NDVs overwrite the estimates from the build's coalesce down to
  the cluster's relation; the cluster is ordered again over the pruned scans (4.2, 5).
- No device state is kept; every pre-run's batches are dropped before the next `begin_plan` (4.2,
  7).
- `Failures::{Fail, FallBack}`: an error in a corpus or benchmark run, a logged fallback in
  production; a failed pre-run runs the order made with nothing measured (3.2).
- The CLI's statistics: `--stats`, the default sidecar lookup only with a rule on, one owner of the
  `.hll.json`/`.json` order, a stale table logged and, under `Fail`, an error (3.2, 3.5). From
  `estimator` (9): the dataset's samples passed into `PlanStatistics` beside the catalog; `None`
  silently drops q20's condition 1, a `LIKE` then keeping the default.
- `probe_first` is refused without `order` and `filters` (7). The dark-rule check of 5.1.

## Waits for the figures

- The bound's fraction, in the estimated measure and engine widths (4.2, 6).
- Whether q20's condition 2 is chosen, and with it whether condition 3 is dropped (4.3).
- Which queries probe at which modes; the named differences of stage OPF.
- Whether a probe that does not pay (q2 at some modes) is listed by name.

## Scope, roughly

`optimizer` (the lost test, the pre-run plans, the overlay of measured figures, the second order),
the door, the failure rule, the CLI's statistics and failure flags; the opt cells and the opt arm
on the door; the log's lines for pre-runs, prunes and fallbacks; `architecture.md` and
`build-test.md` where they describe the door, the CLI and runs of several plans.

## Verification bar, roughly

- Invariance: with `probe_first` off every golden byte for byte.
- Dark rule on in tests: answers equal written, bytes under the bar, device equals CPU.
- A non-inner join in the cluster, a tp4 build behind a NULL-key filter, a planted failure red in
  the corpus and a logged fallback in the CLI, a stale sidecar in both.
- The pipeline green on the final commit, `gpu-tests` by a dispatch.
