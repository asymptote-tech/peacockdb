# The stop against the trigger

Stage stop of the reference (`scripts/exec_model/testdata/reference/<bench>/stop/<mode>.costs.txt`):
OPF run at `DEFAULT_THRESHOLD` (2.0). At a `BuildDone` the observer, then the stop test: a build
more than twice off its estimate while only builds have started stops the run; the builds made
become memory sources, free, and the plan is ordered again as O orders it, with them and the
pre-runs' figures measured, and run with filters in flight. The stopped runs are priced on the
`stopped` line and in `optimized`. A query that ran nothing first and none of whose OPF builds would
stop keeps OPF's run; after pre-runs it runs again.
Every answer is DuckDB's; `differences.txt` lists nothing for either bench.

**The trigger's figure** is the saving beyond OPF as a share of OPF's summed cost over five modes,
engine bytes: **tpch −0.090 %, tpcds +0.370 %**, both under the 2 % trigger (design section 9).
Per mode: tpch −0.113 %, −0.108 %, −0.080 %, −0.079 %, −0.081 %; tpcds +0.326 %, −0.035 %,
+0.479 %, +0.374 %, +0.509 % (`tp1-single`, `tp1-rowgroup`, `tp4-single`, `tp4-rowgroup`,
`tp4-sized`). The trigger's first condition fails in both benches, so kept-builds, stop-resume and
replan-on leave the board.

**The figure is robust.** Counting only the queries the stop helps, each at its saving and none
at its loss, tpcds saves 0.516 % of OPF and tpch 0.000 %; with every pre-run's bytes kept free as
well (0.064 % of OPF in tpcds, none in tpch) tpcds reaches 0.580 %, under 0.6 %.

The stop's work is mostly the same work in two runs: a stop whose replan keeps the order costs
OPF's, its stopped run's bytes taken off the final run (tpch q12, 1.000 of OPF at every mode). It
costs most where the replan moves an order to a worse one: tpcds q21 at 1.41–1.68 of OPF, q40 at
1.26 at the four-lane modes. It saves most on q64 (0.885–0.926, but 1.004 at `tp1-rowgroup`)
and q85 at tp4 (0.940). No query of stop is over 1.10 of written; the most is tpcds q24 at the
four-lane modes, 1.057–1.060, OF's and OPF's figure already.

## Totals and the stopped queries

| bench | OPF, engine bytes | stop, engine bytes | saving beyond OPF | trigger | queries stopped (of five modes) |
|---|---|---|---|---|---|
| tpch | 65070463355 | 65129022590 | -0.090% | 2 % | 28 of 240 |
| tpcds | 138732906235 | 138219765919 | +0.370% | 2 % | 241 of 410 |

| bench | mode | query | stops | OPF / written | stop / written | stopped runs / written | stop / OPF |
|---|---|---|---|---|---|---|---|
| tpcds | tp1-single | q3 | 1 | 0.875 | 0.875 | 0.025 | 1.000 |
| tpcds | tp1-rowgroup | q3 | 1 | 0.877 | 0.877 | 0.007 | 1.000 |
| tpcds | tp4-single | q3 | 1 | 0.637 | 0.637 | 0.003 | 1.000 |
| tpcds | tp4-rowgroup | q3 | 1 | 0.637 | 0.637 | 0.003 | 1.000 |
| tpcds | tp4-sized | q3 | 1 | 0.637 | 0.637 | 0.003 | 1.000 |
| tpcds | tp1-single | q4 | 6 | 0.366 | 0.366 | 0.268 | 1.000 |
| tpcds | tp1-rowgroup | q4 | 6 | 0.395 | 0.395 | 0.288 | 1.000 |
| tpcds | tp4-single | q4 | 5 | 0.263 | 0.263 | 0.193 | 1.000 |
| tpcds | tp4-rowgroup | q4 | 5 | 0.263 | 0.263 | 0.193 | 1.000 |
| tpcds | tp4-sized | q4 | 5 | 0.263 | 0.263 | 0.193 | 1.000 |
| tpcds | tp1-single | q6 | 1 | 0.037 | 0.039 | 0.022 | 1.050 |
| tpcds | tp1-rowgroup | q6 | 1 | 0.037 | 0.039 | 0.022 | 1.050 |
| tpcds | tp4-single | q6 | 1 | 0.034 | 0.035 | 0.017 | 1.028 |
| tpcds | tp4-rowgroup | q6 | 1 | 0.032 | 0.032 | 0.006 | 1.000 |
| tpcds | tp4-sized | q6 | 1 | 0.033 | 0.034 | 0.016 | 1.029 |
| tpcds | tp1-single | q8 | 2 | 0.227 | 0.227 | 0.037 | 1.000 |
| tpcds | tp1-rowgroup | q8 | 2 | 0.227 | 0.227 | 0.037 | 1.000 |
| tpcds | tp4-single | q8 | 1 | 0.175 | 0.175 | 0.002 | 1.000 |
| tpcds | tp4-rowgroup | q8 | 1 | 0.175 | 0.175 | 0.002 | 1.000 |
| tpcds | tp4-sized | q8 | 1 | 0.175 | 0.175 | 0.002 | 1.000 |
| tpcds | tp1-single | q10 | 2 | 0.683 | 0.683 | 0.049 | 1.000 |
| tpcds | tp1-rowgroup | q10 | 2 | 0.683 | 0.683 | 0.049 | 1.000 |
| tpcds | tp4-single | q10 | 2 | 0.595 | 0.595 | 0.044 | 1.000 |
| tpcds | tp4-rowgroup | q10 | 2 | 0.595 | 0.595 | 0.044 | 1.000 |
| tpcds | tp4-sized | q10 | 2 | 0.595 | 0.595 | 0.044 | 1.000 |
| tpcds | tp1-single | q11 | 3 | 0.359 | 0.359 | 0.223 | 1.000 |
| tpcds | tp1-rowgroup | q11 | 3 | 0.377 | 0.377 | 0.232 | 1.000 |
| tpcds | tp4-single | q11 | 3 | 0.243 | 0.243 | 0.150 | 1.000 |
| tpcds | tp4-rowgroup | q11 | 3 | 0.243 | 0.243 | 0.150 | 1.000 |
| tpcds | tp4-sized | q11 | 3 | 0.243 | 0.243 | 0.150 | 1.000 |
| tpcds | tp1-single | q13 | 4 | 0.344 | 0.344 | 0.341 | 1.000 |
| tpcds | tp1-rowgroup | q13 | 4 | 0.344 | 0.355 | 0.352 | 1.033 |
| tpcds | tp4-single | q13 | 3 | 0.331 | 0.342 | 0.336 | 1.031 |
| tpcds | tp4-rowgroup | q13 | 3 | 0.331 | 0.342 | 0.336 | 1.031 |
| tpcds | tp4-sized | q13 | 3 | 0.331 | 0.342 | 0.336 | 1.031 |
| tpcds | tp1-single | q16 | 2 | 1.010 | 1.000 | 0.991 | 0.990 |
| tpcds | tp1-rowgroup | q16 | 2 | 1.010 | 1.000 | 0.991 | 0.990 |
| tpcds | tp4-single | q16 | 2 | 1.011 | 1.000 | 0.993 | 0.989 |
| tpcds | tp4-rowgroup | q16 | 2 | 1.011 | 1.000 | 0.993 | 0.989 |
| tpcds | tp4-sized | q16 | 2 | 1.011 | 1.000 | 0.993 | 0.989 |
| tpcds | tp1-single | q17 | 1 | 0.160 | 0.160 | 0.125 | 1.000 |
| tpcds | tp1-rowgroup | q17 | 1 | 0.160 | 0.160 | 0.125 | 1.000 |
| tpcds | tp4-single | q17 | 1 | 0.164 | 0.164 | 0.146 | 1.000 |
| tpcds | tp4-rowgroup | q17 | 1 | 0.164 | 0.164 | 0.146 | 1.000 |
| tpcds | tp4-sized | q17 | 1 | 0.154 | 0.154 | 0.136 | 1.000 |
| tpcds | tp1-single | q19 | 1 | 0.164 | 0.164 | 0.144 | 1.000 |
| tpcds | tp1-rowgroup | q19 | 1 | 0.164 | 0.164 | 0.144 | 1.000 |
| tpcds | tp4-single | q19 | 1 | 0.130 | 0.130 | 0.116 | 1.000 |
| tpcds | tp4-rowgroup | q19 | 1 | 0.130 | 0.130 | 0.116 | 1.000 |
| tpcds | tp4-sized | q19 | 1 | 0.130 | 0.130 | 0.116 | 1.000 |
| tpcds | tp1-single | q21 | 1 | 0.016 | 0.022 | 0.001 | 1.415 |
| tpcds | tp1-rowgroup | q21 | 1 | 0.016 | 0.023 | 0.001 | 1.406 |
| tpcds | tp4-single | q21 | 2 | 0.018 | 0.030 | 0.028 | 1.678 |
| tpcds | tp4-rowgroup | q21 | 2 | 0.018 | 0.030 | 0.028 | 1.678 |
| tpcds | tp4-sized | q21 | 1 | 0.018 | 0.026 | 0.001 | 1.456 |
| tpcds | tp1-single | q23 | 2 | 0.621 | 0.621 | 0.182 | 1.000 |
| tpcds | tp1-rowgroup | q23 | 2 | 0.623 | 0.623 | 0.187 | 1.000 |
| tpcds | tp4-single | q23 | 1 | 0.622 | 0.622 | 0.187 | 1.000 |
| tpcds | tp4-rowgroup | q23 | 1 | 0.622 | 0.623 | 0.187 | 1.000 |
| tpcds | tp4-sized | q23 | 1 | 0.622 | 0.622 | 0.187 | 1.000 |
| tpcds | tp1-single | q24 | 5 | 0.736 | 0.736 | 0.387 | 1.000 |
| tpcds | tp1-rowgroup | q24 | 4 | 0.736 | 0.736 | 0.385 | 1.000 |
| tpcds | tp4-single | q24 | 4 | 1.060 | 1.060 | 0.550 | 1.000 |
| tpcds | tp4-rowgroup | q24 | 4 | 1.057 | 1.057 | 0.549 | 1.000 |
| tpcds | tp4-sized | q24 | 4 | 1.060 | 1.060 | 0.550 | 1.000 |
| tpcds | tp1-single | q25 | 1 | 0.128 | 0.128 | 0.091 | 1.000 |
| tpcds | tp1-rowgroup | q25 | 1 | 0.128 | 0.128 | 0.091 | 1.000 |
| tpcds | tp1-single | q29 | 1 | 0.212 | 0.212 | 0.178 | 1.000 |
| tpcds | tp1-rowgroup | q29 | 1 | 0.212 | 0.212 | 0.178 | 1.000 |
| tpcds | tp4-single | q29 | 1 | 0.216 | 0.216 | 0.198 | 1.000 |
| tpcds | tp4-rowgroup | q29 | 1 | 0.254 | 0.254 | 0.236 | 1.000 |
| tpcds | tp4-sized | q29 | 1 | 0.216 | 0.216 | 0.198 | 1.000 |
| tpcds | tp1-single | q30 | 1 | 0.902 | 0.879 | 0.233 | 0.975 |
| tpcds | tp1-rowgroup | q30 | 1 | 0.902 | 0.879 | 0.233 | 0.975 |
| tpcds | tp4-single | q30 | 1 | 0.925 | 0.911 | 0.236 | 0.984 |
| tpcds | tp4-rowgroup | q30 | 1 | 0.925 | 0.911 | 0.236 | 0.984 |
| tpcds | tp4-sized | q30 | 1 | 0.925 | 0.911 | 0.236 | 0.984 |
| tpcds | tp1-single | q31 | 2 | 0.296 | 0.296 | 0.178 | 1.000 |
| tpcds | tp1-rowgroup | q31 | 2 | 0.293 | 0.293 | 0.174 | 1.000 |
| tpcds | tp4-single | q31 | 2 | 0.210 | 0.210 | 0.128 | 1.001 |
| tpcds | tp4-rowgroup | q31 | 2 | 0.210 | 0.210 | 0.128 | 1.001 |
| tpcds | tp4-sized | q31 | 2 | 0.210 | 0.210 | 0.128 | 1.001 |
| tpcds | tp1-single | q32 | 1 | 0.203 | 0.203 | 0.012 | 1.000 |
| tpcds | tp1-rowgroup | q32 | 1 | 0.205 | 0.205 | 0.012 | 1.000 |
| tpcds | tp4-single | q32 | 1 | 0.518 | 0.518 | 0.001 | 1.000 |
| tpcds | tp4-rowgroup | q32 | 1 | 0.517 | 0.517 | 0.001 | 1.000 |
| tpcds | tp4-sized | q32 | 1 | 0.517 | 0.517 | 0.001 | 1.000 |
| tpcds | tp1-single | q33 | 1 | 0.170 | 0.170 | 0.012 | 1.001 |
| tpcds | tp1-rowgroup | q33 | 1 | 0.170 | 0.174 | 0.012 | 1.024 |
| tpcds | tp4-single | q33 | 1 | 0.134 | 0.136 | 0.005 | 1.015 |
| tpcds | tp4-sized | q33 | 1 | 0.134 | 0.136 | 0.005 | 1.015 |
| tpcds | tp1-single | q34 | 2 | 0.593 | 0.621 | 0.594 | 1.047 |
| tpcds | tp1-rowgroup | q34 | 2 | 0.593 | 0.621 | 0.594 | 1.047 |
| tpcds | tp4-single | q34 | 2 | 0.597 | 0.629 | 0.610 | 1.053 |
| tpcds | tp4-rowgroup | q34 | 2 | 0.597 | 0.629 | 0.610 | 1.053 |
| tpcds | tp4-sized | q34 | 2 | 0.597 | 0.629 | 0.610 | 1.053 |
| tpcds | tp1-single | q35 | 1 | 0.605 | 0.605 | 0.108 | 1.000 |
| tpcds | tp1-rowgroup | q35 | 1 | 0.605 | 0.605 | 0.099 | 1.000 |
| tpcds | tp4-single | q35 | 1 | 0.536 | 0.536 | 0.095 | 1.000 |
| tpcds | tp4-rowgroup | q35 | 1 | 0.536 | 0.536 | 0.095 | 1.000 |
| tpcds | tp4-sized | q35 | 1 | 0.536 | 0.536 | 0.095 | 1.000 |
| tpcds | tp1-single | q37 | 2 | 0.098 | 0.098 | 0.061 | 1.000 |
| tpcds | tp1-rowgroup | q37 | 2 | 0.098 | 0.098 | 0.061 | 1.000 |
| tpcds | tp4-single | q37 | 2 | 0.116 | 0.116 | 0.058 | 1.000 |
| tpcds | tp4-rowgroup | q37 | 2 | 0.116 | 0.116 | 0.058 | 1.000 |
| tpcds | tp4-sized | q37 | 2 | 0.116 | 0.116 | 0.058 | 1.000 |
| tpcds | tp1-single | q38 | 2 | 0.653 | 0.653 | 0.306 | 1.000 |
| tpcds | tp1-rowgroup | q38 | 2 | 0.621 | 0.621 | 0.290 | 1.000 |
| tpcds | tp4-single | q38 | 2 | 0.513 | 0.513 | 0.242 | 1.000 |
| tpcds | tp4-rowgroup | q38 | 2 | 0.513 | 0.513 | 0.242 | 1.000 |
| tpcds | tp4-sized | q38 | 2 | 0.513 | 0.513 | 0.242 | 1.000 |
| tpcds | tp1-single | q39 | 1 | 0.022 | 0.022 | 0.010 | 1.000 |
| tpcds | tp1-rowgroup | q39 | 1 | 0.024 | 0.024 | 0.012 | 1.000 |
| tpcds | tp4-single | q39 | 1 | 0.025 | 0.025 | 0.012 | 1.000 |
| tpcds | tp4-rowgroup | q39 | 1 | 0.024 | 0.024 | 0.012 | 1.000 |
| tpcds | tp4-sized | q39 | 1 | 0.025 | 0.025 | 0.012 | 1.000 |
| tpcds | tp1-single | q40 | 1 | 0.060 | 0.060 | 0.027 | 1.008 |
| tpcds | tp1-rowgroup | q40 | 1 | 0.060 | 0.060 | 0.027 | 1.008 |
| tpcds | tp4-single | q40 | 1 | 0.059 | 0.075 | 0.021 | 1.257 |
| tpcds | tp4-rowgroup | q40 | 1 | 0.059 | 0.075 | 0.021 | 1.257 |
| tpcds | tp4-sized | q40 | 1 | 0.059 | 0.075 | 0.021 | 1.257 |
| tpcds | tp1-single | q41 | 1 | 1.000 | 1.000 | 0.310 | 1.000 |
| tpcds | tp1-rowgroup | q41 | 1 | 1.000 | 1.000 | 0.310 | 1.000 |
| tpcds | tp4-single | q41 | 1 | 1.000 | 1.000 | 0.312 | 1.000 |
| tpcds | tp4-rowgroup | q41 | 1 | 1.000 | 1.000 | 0.312 | 1.000 |
| tpcds | tp4-sized | q41 | 1 | 1.000 | 1.000 | 0.312 | 1.000 |
| tpcds | tp4-single | q48 | 2 | 0.333 | 0.333 | 0.333 | 1.001 |
| tpcds | tp4-rowgroup | q48 | 2 | 0.333 | 0.333 | 0.333 | 1.001 |
| tpcds | tp4-sized | q48 | 2 | 0.333 | 0.333 | 0.333 | 1.001 |
| tpcds | tp1-single | q50 | 1 | 0.564 | 0.564 | 0.559 | 1.000 |
| tpcds | tp1-rowgroup | q50 | 1 | 0.564 | 0.564 | 0.559 | 1.000 |
| tpcds | tp1-single | q54 | 5 | 0.623 | 0.588 | 0.579 | 0.943 |
| tpcds | tp1-rowgroup | q54 | 5 | 0.623 | 0.588 | 0.579 | 0.943 |
| tpcds | tp4-single | q54 | 5 | 0.731 | 0.704 | 0.701 | 0.964 |
| tpcds | tp4-rowgroup | q54 | 5 | 0.731 | 0.704 | 0.701 | 0.964 |
| tpcds | tp4-sized | q54 | 5 | 0.731 | 0.704 | 0.701 | 0.964 |
| tpcds | tp1-single | q56 | 3 | 0.145 | 0.145 | 0.063 | 1.003 |
| tpcds | tp1-rowgroup | q56 | 1 | 0.144 | 0.144 | 0.050 | 1.000 |
| tpcds | tp4-single | q56 | 1 | 0.105 | 0.105 | 0.036 | 1.000 |
| tpcds | tp4-rowgroup | q56 | 1 | 0.105 | 0.105 | 0.036 | 1.000 |
| tpcds | tp4-sized | q56 | 1 | 0.105 | 0.105 | 0.036 | 1.000 |
| tpcds | tp1-single | q58 | 2 | 0.027 | 0.027 | 0.026 | 1.000 |
| tpcds | tp1-rowgroup | q58 | 2 | 0.027 | 0.027 | 0.026 | 1.000 |
| tpcds | tp4-single | q58 | 2 | 0.034 | 0.034 | 0.032 | 1.000 |
| tpcds | tp4-rowgroup | q58 | 2 | 0.034 | 0.034 | 0.032 | 1.000 |
| tpcds | tp4-sized | q58 | 2 | 0.034 | 0.034 | 0.032 | 1.000 |
| tpcds | tp1-single | q60 | 1 | 0.185 | 0.185 | 0.015 | 1.000 |
| tpcds | tp1-rowgroup | q60 | 3 | 0.187 | 0.187 | 0.023 | 1.004 |
| tpcds | tp4-single | q60 | 1 | 0.148 | 0.146 | 0.004 | 0.987 |
| tpcds | tp4-sized | q60 | 1 | 0.148 | 0.146 | 0.004 | 0.987 |
| tpcds | tp1-single | q61 | 2 | 0.082 | 0.082 | 0.046 | 1.002 |
| tpcds | tp1-rowgroup | q61 | 2 | 0.082 | 0.082 | 0.079 | 1.002 |
| tpcds | tp4-single | q61 | 3 | 0.064 | 0.065 | 0.062 | 1.003 |
| tpcds | tp4-rowgroup | q61 | 3 | 0.065 | 0.065 | 0.062 | 1.003 |
| tpcds | tp4-sized | q61 | 3 | 0.064 | 0.065 | 0.062 | 1.003 |
| tpcds | tp1-single | q64 | 9 | 0.498 | 0.461 | 0.458 | 0.926 |
| tpcds | tp1-rowgroup | q64 | 9 | 0.506 | 0.508 | 0.505 | 1.004 |
| tpcds | tp4-single | q64 | 9 | 0.538 | 0.476 | 0.472 | 0.885 |
| tpcds | tp4-rowgroup | q64 | 9 | 0.561 | 0.511 | 0.508 | 0.911 |
| tpcds | tp4-sized | q64 | 9 | 0.538 | 0.476 | 0.472 | 0.885 |
| tpcds | tp1-single | q65 | 1 | 0.337 | 0.337 | 0.327 | 1.000 |
| tpcds | tp1-rowgroup | q65 | 1 | 0.361 | 0.361 | 0.351 | 1.000 |
| tpcds | tp4-single | q65 | 1 | 0.328 | 0.328 | 0.320 | 1.000 |
| tpcds | tp4-rowgroup | q65 | 1 | 0.325 | 0.325 | 0.318 | 1.000 |
| tpcds | tp4-sized | q65 | 1 | 0.314 | 0.314 | 0.306 | 1.000 |
| tpcds | tp1-single | q68 | 1 | 0.632 | 0.633 | 0.618 | 1.001 |
| tpcds | tp1-rowgroup | q68 | 1 | 0.634 | 0.635 | 0.621 | 1.001 |
| tpcds | tp4-single | q68 | 1 | 0.633 | 0.633 | 0.621 | 1.000 |
| tpcds | tp4-rowgroup | q68 | 1 | 0.633 | 0.633 | 0.621 | 1.000 |
| tpcds | tp4-sized | q68 | 1 | 0.633 | 0.633 | 0.621 | 1.000 |
| tpcds | tp1-single | q69 | 2 | 0.604 | 0.603 | 0.068 | 0.999 |
| tpcds | tp1-rowgroup | q69 | 2 | 0.604 | 0.603 | 0.068 | 0.999 |
| tpcds | tp4-single | q69 | 2 | 0.508 | 0.508 | 0.056 | 1.000 |
| tpcds | tp4-rowgroup | q69 | 2 | 0.508 | 0.508 | 0.056 | 1.000 |
| tpcds | tp4-sized | q69 | 2 | 0.508 | 0.508 | 0.056 | 1.000 |
| tpcds | tp1-single | q71 | 1 | 0.234 | 0.234 | 0.216 | 1.000 |
| tpcds | tp1-rowgroup | q71 | 1 | 0.234 | 0.234 | 0.216 | 1.000 |
| tpcds | tp4-single | q71 | 1 | 0.188 | 0.188 | 0.181 | 1.000 |
| tpcds | tp4-rowgroup | q71 | 1 | 0.188 | 0.188 | 0.181 | 1.000 |
| tpcds | tp4-sized | q71 | 1 | 0.188 | 0.188 | 0.181 | 1.000 |
| tpcds | tp1-single | q73 | 2 | 0.617 | 0.617 | 0.587 | 1.000 |
| tpcds | tp1-rowgroup | q73 | 2 | 0.617 | 0.617 | 0.587 | 1.000 |
| tpcds | tp4-single | q73 | 2 | 0.627 | 0.627 | 0.605 | 1.000 |
| tpcds | tp4-rowgroup | q73 | 2 | 0.627 | 0.627 | 0.605 | 1.000 |
| tpcds | tp4-sized | q73 | 2 | 0.627 | 0.627 | 0.605 | 1.000 |
| tpcds | tp1-single | q74 | 3 | 0.372 | 0.372 | 0.232 | 1.000 |
| tpcds | tp1-rowgroup | q74 | 3 | 0.399 | 0.399 | 0.246 | 1.000 |
| tpcds | tp4-single | q74 | 3 | 0.269 | 0.269 | 0.166 | 1.000 |
| tpcds | tp4-rowgroup | q74 | 3 | 0.269 | 0.269 | 0.166 | 1.000 |
| tpcds | tp4-sized | q74 | 3 | 0.269 | 0.269 | 0.166 | 1.000 |
| tpcds | tp1-single | q75 | 1 | 0.421 | 0.421 | 0.208 | 1.000 |
| tpcds | tp1-rowgroup | q75 | 1 | 0.421 | 0.421 | 0.208 | 1.000 |
| tpcds | tp4-single | q75 | 1 | 0.389 | 0.389 | 0.192 | 1.000 |
| tpcds | tp4-rowgroup | q75 | 1 | 0.389 | 0.389 | 0.192 | 1.000 |
| tpcds | tp4-sized | q75 | 1 | 0.389 | 0.389 | 0.192 | 1.000 |
| tpcds | tp4-single | q79 | 1 | 0.630 | 0.630 | 0.622 | 1.000 |
| tpcds | tp4-rowgroup | q79 | 1 | 0.630 | 0.630 | 0.622 | 1.000 |
| tpcds | tp4-sized | q79 | 1 | 0.630 | 0.630 | 0.622 | 1.000 |
| tpcds | tp1-single | q80 | 3 | 0.072 | 0.072 | 0.036 | 1.001 |
| tpcds | tp1-rowgroup | q80 | 2 | 0.071 | 0.071 | 0.035 | 1.000 |
| tpcds | tp4-single | q80 | 2 | 0.075 | 0.075 | 0.026 | 1.001 |
| tpcds | tp1-single | q81 | 1 | 0.873 | 0.843 | 0.432 | 0.966 |
| tpcds | tp1-rowgroup | q81 | 1 | 0.883 | 0.853 | 0.437 | 0.967 |
| tpcds | tp4-single | q81 | 1 | 0.887 | 0.867 | 0.377 | 0.978 |
| tpcds | tp4-rowgroup | q81 | 1 | 0.887 | 0.867 | 0.377 | 0.978 |
| tpcds | tp4-sized | q81 | 1 | 0.887 | 0.867 | 0.377 | 0.978 |
| tpcds | tp1-single | q82 | 2 | 0.130 | 0.130 | 0.059 | 1.000 |
| tpcds | tp1-rowgroup | q82 | 2 | 0.130 | 0.130 | 0.059 | 1.000 |
| tpcds | tp4-single | q82 | 2 | 0.164 | 0.164 | 0.055 | 1.000 |
| tpcds | tp4-rowgroup | q82 | 2 | 0.164 | 0.164 | 0.055 | 1.000 |
| tpcds | tp4-sized | q82 | 2 | 0.164 | 0.164 | 0.055 | 1.000 |
| tpcds | tp1-single | q83 | 1 | 0.225 | 0.225 | 0.159 | 1.000 |
| tpcds | tp1-rowgroup | q83 | 1 | 0.225 | 0.225 | 0.159 | 1.000 |
| tpcds | tp4-single | q83 | 1 | 0.292 | 0.292 | 0.219 | 1.000 |
| tpcds | tp4-rowgroup | q83 | 1 | 0.292 | 0.292 | 0.219 | 1.000 |
| tpcds | tp4-sized | q83 | 1 | 0.292 | 0.292 | 0.219 | 1.000 |
| tpcds | tp1-single | q84 | 1 | 0.993 | 0.989 | 0.041 | 0.996 |
| tpcds | tp1-rowgroup | q84 | 1 | 0.993 | 0.989 | 0.041 | 0.996 |
| tpcds | tp4-single | q84 | 1 | 0.994 | 0.992 | 0.020 | 0.998 |
| tpcds | tp4-rowgroup | q84 | 1 | 0.993 | 0.992 | 0.020 | 0.998 |
| tpcds | tp4-sized | q84 | 1 | 0.994 | 0.992 | 0.020 | 0.998 |
| tpcds | tp1-single | q85 | 2 | 0.518 | 0.499 | 0.458 | 0.964 |
| tpcds | tp1-rowgroup | q85 | 2 | 0.518 | 0.499 | 0.458 | 0.964 |
| tpcds | tp4-single | q85 | 2 | 0.453 | 0.426 | 0.381 | 0.940 |
| tpcds | tp4-rowgroup | q85 | 2 | 0.453 | 0.426 | 0.381 | 0.940 |
| tpcds | tp4-sized | q85 | 2 | 0.453 | 0.426 | 0.381 | 0.940 |
| tpcds | tp1-single | q87 | 2 | 0.661 | 0.661 | 0.298 | 1.000 |
| tpcds | tp1-rowgroup | q87 | 2 | 0.631 | 0.631 | 0.283 | 1.000 |
| tpcds | tp4-single | q87 | 2 | 0.519 | 0.519 | 0.239 | 1.000 |
| tpcds | tp4-rowgroup | q87 | 2 | 0.519 | 0.519 | 0.239 | 1.000 |
| tpcds | tp4-sized | q87 | 2 | 0.519 | 0.519 | 0.239 | 1.000 |
| tpcds | tp1-single | q90 | 2 | 1.013 | 0.964 | 0.482 | 0.952 |
| tpcds | tp1-rowgroup | q90 | 2 | 1.013 | 0.964 | 0.482 | 0.952 |
| tpcds | tp4-single | q90 | 2 | 1.014 | 0.969 | 0.484 | 0.956 |
| tpcds | tp4-rowgroup | q90 | 2 | 1.014 | 0.969 | 0.484 | 0.956 |
| tpcds | tp4-sized | q90 | 3 | 1.014 | 0.963 | 0.962 | 0.950 |
| tpcds | tp1-single | q94 | 1 | 0.993 | 0.993 | 0.984 | 1.000 |
| tpcds | tp1-rowgroup | q94 | 1 | 0.993 | 0.993 | 0.984 | 1.000 |
| tpcds | tp4-single | q94 | 1 | 0.992 | 0.992 | 0.986 | 1.000 |
| tpcds | tp4-rowgroup | q94 | 1 | 0.992 | 0.992 | 0.986 | 1.000 |
| tpcds | tp4-sized | q94 | 1 | 0.992 | 0.992 | 0.986 | 1.000 |
| tpch | tp4-single | q2 | 1 | 0.482 | 0.482 | 0.289 | 1.000 |
| tpch | tp4-rowgroup | q2 | 1 | 0.482 | 0.482 | 0.289 | 1.000 |
| tpch | tp4-sized | q2 | 1 | 0.482 | 0.482 | 0.289 | 1.000 |
| tpch | tp1-single | q10 | 1 | 0.900 | 0.900 | 0.573 | 1.000 |
| tpch | tp1-rowgroup | q10 | 1 | 0.884 | 0.884 | 0.562 | 1.000 |
| tpch | tp4-single | q10 | 1 | 0.914 | 0.914 | 0.538 | 1.000 |
| tpch | tp4-rowgroup | q10 | 1 | 0.902 | 0.902 | 0.531 | 1.000 |
| tpch | tp4-sized | q10 | 1 | 0.914 | 0.914 | 0.538 | 1.000 |
| tpch | tp1-single | q12 | 1 | 1.000 | 1.000 | 0.506 | 1.000 |
| tpch | tp1-rowgroup | q12 | 1 | 1.000 | 1.000 | 0.506 | 1.000 |
| tpch | tp4-single | q12 | 1 | 1.000 | 1.000 | 0.346 | 1.000 |
| tpch | tp4-rowgroup | q12 | 1 | 1.000 | 1.000 | 0.346 | 1.000 |
| tpch | tp4-sized | q12 | 1 | 1.000 | 1.000 | 0.346 | 1.000 |
| tpch | tp1-single | q18 | 1 | 0.406 | 0.406 | 0.216 | 1.000 |
| tpch | tp1-rowgroup | q18 | 1 | 0.558 | 0.558 | 0.504 | 1.000 |
| tpch | tp4-single | q18 | 1 | 0.511 | 0.511 | 0.231 | 1.000 |
| tpch | tp4-rowgroup | q18 | 1 | 0.523 | 0.523 | 0.251 | 1.000 |
| tpch | tp4-sized | q18 | 1 | 0.511 | 0.511 | 0.231 | 1.000 |
| tpch | tp1-single | q21 | 3 | 0.705 | 0.719 | 0.448 | 1.021 |
| tpch | tp1-rowgroup | q21 | 3 | 0.705 | 0.719 | 0.448 | 1.021 |
| tpch | tp4-single | q21 | 3 | 0.627 | 0.637 | 0.417 | 1.015 |
| tpch | tp4-rowgroup | q21 | 3 | 0.627 | 0.637 | 0.417 | 1.015 |
| tpch | tp4-sized | q21 | 3 | 0.627 | 0.637 | 0.417 | 1.015 |
| tpch | tp1-single | left-join-fixed | 1 | 1.000 | 1.000 | 0.031 | 1.000 |
| tpch | tp1-rowgroup | left-join-fixed | 1 | 1.000 | 1.000 | 0.031 | 1.000 |
| tpch | tp4-single | left-join-fixed | 1 | 1.000 | 1.000 | 0.013 | 1.000 |
| tpch | tp4-rowgroup | left-join-fixed | 1 | 1.000 | 1.000 | 0.013 | 1.000 |
| tpch | tp4-sized | left-join-fixed | 1 | 1.000 | 1.000 | 0.013 | 1.000 |
