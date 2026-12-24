# build-gate — peak bytes with and without the gate

`RunReport.peak_bytes` over the CPU corpus, per query and mode, with the gate and without it.

## How it was measured

- Each corpus run in `test_support::corpus` ran its plan a second time, in the same process,
  with `build_gate_is_open` answering `true`. That second run is the base: each lane of a join
  sets its build when its own batch arrives.
- The second run came from a temporary local change, which is not in the tree.
- 2094 runs: pbench, tpcds and tpch at sf1, all five modes, each query as written and under
  `opt`. `peaks.tsv` lists them, one line per run.

## Result

- `peak_bytes` is the same with and without the gate in all 2094 runs. No query rises and no
  query falls.
- The answers are the same batches in the same order.

## Why nothing moves

A second pass over the 1254 `tp4-*` runs recorded more for each run. 1248 records are complete,
and 6 are not, because two test threads wrote one line together. In the 1248:
- no join's gate was closed while a lane already held its build batch;
- `steps` and the trace are the same with and without the gate.

Thus the build side of every multi-lane join in the corpus fills or ends every lane in the same
step. The gate holds no batch for longer, so the peak cannot move. At one lane, the gate
opens when the one batch arrives.

The gate closes where the lanes of a build end at different steps.
`executor::driver::tests::gate` builds such plans: builds that arrive at different steps, an
interleave, an empty lane and nested joins. No run of the sf1 corpus gets to that state.

The device benchmark at sf40 is not measured here. Its trees print `peak_bytes=` in the
`--- run ---` trailer.
