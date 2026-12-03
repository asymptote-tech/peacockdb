# One GPU session at sf40 times the written and optimized plans against the chain's base

Kind: measurement

Status: outline. Its details are written from `prototype-probe`'s figures and the state of the
chain after `probe-first-on` (and `replan-on`, if it opens); it waits as `blocked(approved to
build)` until the session is approved.

## What it leaves

Time and peak device memory per query at sf40 `tp1_single` over the device list (47 tpch, 77
tpcds), in three arms, with the paired statistic of `optimizer-port-design.md`, section 5.4; the
optimized sf40 answers in `gpu-result.opt.txt`, met against DuckDB's; the figures in
`llm-wiki/artifacts/time-session/`. It measures only; cures are `port-close`'s.

## Needs

`probe-first-on` (17), or `replan-on` (20) if it opens; `multi-plan-runs`' opt arm and statistic;
`gpu-session`'s variant table, so a rule can be turned off by name.

## Settled

- Three arms: the written plan of the chain's base (the commit before `df-guards`, a second
  binary), the written plan, the optimized plan (5.4).
- Each round plans, pre-runs and runs; a warm-up round of every arm dropped; the leading arm
  alternates; ten rounds (5.4).
- Worse: the median over rounds of the per-round ratio of `plan_us + run_us` over 1.10 and at
  least 9 of 10 ratios over 1; `device_us` and the written arm's spread beside it (5.4).
- A query over the bar is found by turning the rules off one at a time in the same session (5.4).
- The CLI's budgeted mode is timed on the same list in the same session (5.4).
- Queries refused written at sf40 (q17, q25, q29) are reported opt-only (3.2).
- The device's high-water mark is measured here; CI has only the accountant's figure (5.1).

## Waits for the figures

- The rounds and the hours (more than four by the committed figures), and the list after the chain.
- The driver that alternates the base binary with the chain's, and how each is prefilled.
- Which rules are on, and so which switches the one-at-a-time search turns.

## Scope, roughly

The two-binary driver; the benchmark runs of the three arms and the CLI's mode; the report's page
and csv rows for the pairs; the artifact; a written query over 1.10 against the base bisected to a
chain commit before it is named.

## Verification bar, roughly

- Every arm's tree and the opt answers committed or in the artifact; the sf40 answers equal
  DuckDB's.
- The worse list, the opt-only list and each over-the-bar query's rule named.
- GPU only for the session; the rest CPU.
