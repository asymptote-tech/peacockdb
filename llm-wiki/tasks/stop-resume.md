# The driver stops at a build far off its estimate and hands finished builds on

Kind: production

Status: outline, conditional. Written only if the trigger of `optimizer-port-design.md`, section 9,
opens (see `kept-builds`). Otherwise this task leaves the board.

## What it leaves

A driver that stops a run at a build more than twice off its estimate, keeps the builds that
finished, and hands them to a plan ordered again with those builds measured: the prototype's stop
variant (5.3) in the engine.

## Needs

`kept-builds` (18).

## Settled

- The stop variant's definition: OPF stopped at a build more than twice off its estimate, ordered
  again with the stopped builds measured, the builds kept (5.3).
- Its figures come from `prototype-probe`'s stop stage.

## Waits for the figures

- Whether it is needed (the trigger).
- The stop threshold as the engine applies it, and which builds count as finished.
- How a stopped run and its resumed plan appear as plans of one section.

## Scope, roughly

The driver's stop point and its report, the hand-over of kept builds to the next plan, the
section's text for a stopped run, tests on both backends.

## Verification bar, roughly

- Stopped and resumed answers equal the written answer, on both backends.
- With the stop off, every golden unchanged.
- The pipeline green, `gpu-tests` by a dispatch.
