# Lost builds first are on in the opt cells, held to stage OPF

Kind: production

Status: outline. Its details are written from `prototype-probe`'s figures (stage OPF, its named
differences, q20's condition), once that task is done.

## What it leaves

`probe_first` on in the opt cells, the opt goldens made again, held to stage OPF of the reference
(`optimizer-port-design.md`, section 5.3); q20's condition 2 if it was chosen (4.3); the trigger of
tasks 18–20 read and written into `llm-wiki/artifacts/probe-first-on/` (section 9).

## Needs

`probe-first` (16).

## Settled

- An enabling task: turns its rule on in the opt cells, regenerates the opt goldens, passes the
  bytes, coverage, parity and sf40 orders checks, and may fix its rule's code (9).
- "At the most": opt over written per query and mode against OPF, within its tolerance or among its
  named differences; a floor on pre-runs, so a rule that never fires is red (5.1).
- Parity: the decision log and the ordered plan text against OPF's committed reference (5.1).
- The sf40 plans and decision logs, with the digest of the sf1 sections they were made beside (5.1).
- If condition 2 is chosen, OPF applies it and drops 3, and q2 and q16 are listed against the
  bound (4.3).
- Device equals CPU, by a green dispatch of the pipeline (5.1).

## Waits for the figures

- The tolerance and the named differences of stage OPF.
- The floor on pre-runs.
- Which of q20's conditions is in force at this point.
- Whether the trigger opens: the stop variant's saving against OPF and whether kept device state is
  the cheapest cure.

## Scope, roughly

The opt cells' knobs; every `.opt.cpu.txt`, `.opt.cost.txt` and decision log made again; the sf40
plans under `goldens/<ds>.sf40/`; OPF's named-difference list and its test; the artifact with the
trigger's reading.

## Verification bar, roughly

- Bytes, coverage, at-the-most and parity checks green over every enabled (query, mode).
- Written goldens unchanged.
- The sf40 orders check green; differences from sf1 reported.
- The trigger's reading written, with its reason.
- The pipeline green on the final commit, `gpu-tests` by a dispatch.
