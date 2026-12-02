# Device state survives a plan change, so a measured build need not run twice

Kind: production

Status: outline, conditional. Written only if the trigger of `optimizer-port-design.md`, section 9,
opens after `probe-first-on`: the stop variant saves at least 2 % of OPF's summed cost over the
five modes in either bench, and kept device state is the cheapest cure, with the reason in
`llm-wiki/artifacts/probe-first-on/`. Otherwise this task leaves the board and its figures go into
that file.

## What it leaves

Device state that outlives a plan: a finished build's batches kept across `end_plan` and read by a
later plan through a `GpuMemorySource`.

## Needs

`probe-first-on` (17); the trigger open.

## Settled

- Until this task no device state is kept: every pre-run's batches are dropped before the next
  `begin_plan`, with a test (4.2, 7).
- The risk it brings: kept handles alias another plan's table; the guard is ids monotone per
  executor and a kept batch read after a new plan errors (11).

## Waits for the figures

- Whether it is needed at all (the trigger).
- Which builds are kept, for how long, and the device memory they may hold.
- How a kept build is named in a plan's text, records and goldens.

## Scope, roughly

`executor` and `cpp/` (handles that survive `end_plan`, their release), a new source node in
`plan`, the session's lifetime of kept state; tests of aliasing and release.

## Verification bar, roughly

- Invariance with the kept state unused.
- Aliasing refused, a kept batch read after a new plan an error, every kept handle released.
- Device equals CPU; the pipeline green, `gpu-tests` by a dispatch.
