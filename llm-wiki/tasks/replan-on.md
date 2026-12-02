# The adaptive loop is on: a stopped run is ordered again and resumed

Kind: production

Status: outline, conditional. Written only if the trigger of `optimizer-port-design.md`, section 9,
opens (see `kept-builds`). Otherwise this task leaves the board.

## What it leaves

The adaptive loop inside `plan_and_run`, with the `replan` knob (7) on in the opt cells, held to the
reference's stop stage.

## Needs

`stop-resume` (19).

## Settled

- `replan` is one of `OptimizerKnobs`' switches, conditional, inside this chain (7; 14, call 11).
- An enabling task's checks: bytes, coverage, at-the-most, parity, sf40 orders (5.1, 9).
- `time-session` runs after this task when it opens (5.4).

## Waits for the figures

- Whether it is needed (the trigger).
- The tolerance and named differences against the stop stage.
- The loop's limit: how many stops a query may take.

## Scope, roughly

`optimizer` (the loop), the opt cells' knobs, every opt golden made again, the sf40 plans, the
log's lines for a stop and a resume.

## Verification bar, roughly

- The enabling checks green over every enabled (query, mode); written goldens unchanged.
- Device equals CPU; the pipeline green, `gpu-tests` by a dispatch.
