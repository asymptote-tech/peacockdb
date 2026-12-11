# Stage OPF against the written stage

Stage OPF of the reference (`scripts/exec_model/testdata/reference/<bench>/OPF/`): O, the builds O's
order lost run first under the bound (`bound.md`), their pruning and measured figures, O again over
them, then filters in flight; OF's run where nothing runs first, and where the pre-runs leave O's
plan, paying them. Made by the prototype under `Fidelity.ENGINE` with q20's first condition. Every
answer is DuckDB's, and `differences.txt` lists nothing for either bench. A ratio is the stage's
priced run over the written stage's, in engine bytes (`.costs.txt`'s `optimized` over `planned`,
pre-runs included) or in pandas' bytes (its `pandas` line over the written stage's). A cell in bold
differs from OF's, given beside it.

**No query of OPF is over 1.10 of written.** Over 1.00 are OF's own, unchanged: tpcds q16 and q90
at every mode (1.010–1.014) and q24 at the four-lane modes (1.057–1.060). tpch q20 is 1.000 at
every mode. tpch runs nothing first, so its OPF is OF's section for section.

**The pruning section 2 measured:** tpcds q13, `store_sales` from 24 row groups to 6 (13–17 and
23); q85, `web_sales` from 6 to 2 (2 and 3); both at every mode (`.ordered.txt`'s `pruned` lines).

**No query's engine bytes and pandas' bytes lie on two sides of 1.0 under OPF**: the second look
`prototype-stages` started from (tpcds q52 under O) is not OPF's, which runs OF's plan for q52.

## Beside design section 2

Section 2 measured with the FULL prototype's own compositions, in pandas' bytes; the same here
(`pandas`), with FULL's committed goldens (`testdata/goldens/tpcds/<mode>.costs.txt`, `optimized`
over `planned`) beside.

- **q13 at `tp1-single`: 0.410 of written, against section 2's 0.570** (28 % lower, outside 5 %);
  without the pre-run (OF) 0.984, section 2's 0.984. The difference is the reader: section 2's
  FULL reads a pruned batch from its first row group to its last, so `store_sales`' survivors
  13–17 and 23 read 13–23, eleven groups; under the switch the reader takes the six named
  (`prototype-stages`, `exact_groups`). OPF's plan run with that batch spanned, 13–23, prices at
  0.570 exactly (a one-off run, not committed). At `tp4-single` 0.398.
- **q17 at `tp4-single`: 0.167, section 2's 0.167**; without the pre-run 0.854, section 2's 0.854.
  At `tp1-single` 0.166.
- **The builds probed.** At `tp1-single` OPF probes 11 builds in 5 queries, against section 2's 8
  in 4: q25's three as well. Section 2's lost test read FULL's order (`join_order.ordered`, nothing
  known), which reaches every pair of q25 at tp1; O's order (rule R's) joins `store_sales` to the
  `store_returns`–`catalog_sales` build on their three keys before its own date filter, so
  `ss_sold_date_sk` is unreached. O's order loses it with rule R's statistics or without, and with
  the sampled `LIKE` or without, so it is the order's procedure and not its figures. At tp4 both
  orders lose q25, as section 2 has it.
- **To FULL** (OPF's ratio over FULL's): section 2 has lost builds first bring q13, q29 and q85
  within 5 % of FULL at tp1 and q17 to 1.05; here q13 0.724, q17 0.532, q29 0.408, q85 1.055. The
  three below 1 read pruned batches with gaps that FULL's reader spans: q17 `store_sales` 13, 14
  and 23 and `catalog_sales` 6–8, q29 `store_sales` 6 and 23 and `catalog_sales` 2–9; q85's
  `web_sales` survivors, 2 and 3, have no gap, and it stays 5.5 % over FULL. The gap is storage
  reads alone, 5,416,864 bytes, every other category within 3 KB, and it is two reads exactly:
  `customer_demographics#2`'s row group 9, 4,248,080 bytes, and a second `date_dim` read,
  1,168,784 bytes (73,049 rows of `d_date_sk` and `d_year`). OPF's order joins `date_dim` late, so
  the in-flight build at `customer_demographics#2` holds 2 rows and leaves it groups 8 and 9;
  FULL's second-pass build there has the date join in it, holds 1 row and leaves group 8 alone
  (its `cpu.txt`: 4,248,220 bytes, group 8's). And OPF runs the date build again in the main plan,
  where FULL reads its run-first build back from memory.
- **q15 and q64**, which have no lost build, section 2 left at 1.17 and 1.16 of FULL at tp1: here
  q15 1.173 and q64 0.798, OF's figures both (OPF runs nothing first for them). q64 under OF is
  below FULL already, from O's rule R and sampled `LIKE` (`prototype-stages`), not from this stage.
- **The tp4 probes.** Section 2: six queries probe at tp4 (q3, q13, q17, q25, q29, q85), q64 stays
  1.19 and q25 1.07 of FULL, and q3's probe saves nothing (+1.4 %). Here the same six probe at
  every four-lane mode; at `tp4-single` q25 1.067, q64 0.815 (OF's), q3 +1.4 % over OF in pandas'
  bytes (`bound.md`), q13 0.726, q17 1.043, q29 1.032, q85 1.084.
- **Totals over the same 82 tpcds queries, pandas' bytes:** at `tp1-single` OPF 0.395 of written
  against section 2's 0.453 and FULL's 0.452 (0.873 of FULL); at `tp4-single` 0.361 against FULL's
  0.392 (0.921). tpch: 0.848 and 0.840, OF's, FULL 0.850 and 0.842.

| query | mode | OF, pandas | OPF, pandas | FULL, pandas | OPF to FULL |
|---|---|---|---|---|---|
| q13 | tp1-single | 0.984 | 0.410 | 0.567 | 0.724 |
| q17 | tp1-single | 0.694 | 0.166 | 0.312 | 0.532 |
| q29 | tp1-single | 0.247 | 0.213 | 0.522 | 0.408 |
| q85 | tp1-single | 0.748 | 0.540 | 0.512 | 1.055 |
| q15 | tp1-single | 0.105 | 0.105 | 0.089 | 1.173 |
| q64 | tp1-single | 0.521 | 0.521 | 0.653 | 0.798 |
| q3 | tp4-single | 0.633 | 0.641 | 0.633 | 1.013 |
| q13 | tp4-single | 0.950 | 0.398 | 0.548 | 0.726 |
| q17 | tp4-single | 0.854 | 0.167 | 0.160 | 1.043 |
| q25 | tp4-single | 0.309 | 0.121 | 0.113 | 1.067 |
| q29 | tp4-single | 0.817 | 0.216 | 0.210 | 1.032 |
| q85 | tp4-single | 0.654 | 0.455 | 0.420 | 1.084 |
| q64 | tp4-single | 0.565 | 0.565 | 0.693 | 0.815 |

## Totals over written

| bench | stage | mode | engine bytes | pandas bytes | pre-runs, engine bytes | queries | over 1.10 | over 1.00, engine bytes |
|---|---|---|---|---|---|---|---|---|
| tpch | OF | tp1-single | 0.857 | 0.848 | 0.0000 | 48 | 0 | — |
| tpch | OF | tp1-rowgroup | 0.872 | 0.861 | 0.0000 | 48 | 0 | — |
| tpch | OF | tp4-single | 0.853 | 0.840 | 0.0000 | 48 | 0 | — |
| tpch | OF | tp4-rowgroup | 0.854 | 0.844 | 0.0000 | 48 | 0 | — |
| tpch | OF | tp4-sized | 0.853 | 0.840 | 0.0000 | 48 | 0 | — |
| tpch | OPF | tp1-single | 0.857 | 0.848 | 0.0000 | 48 | 0 | — |
| tpch | OPF | tp1-rowgroup | 0.872 | 0.861 | 0.0000 | 48 | 0 | — |
| tpch | OPF | tp4-single | 0.853 | 0.840 | 0.0000 | 48 | 0 | — |
| tpch | OPF | tp4-rowgroup | 0.854 | 0.844 | 0.0000 | 48 | 0 | — |
| tpch | OPF | tp4-sized | 0.853 | 0.840 | 0.0000 | 48 | 0 | — |
| tpcds | OF | tp1-single | 0.424 | 0.407 | 0.0000 | 82 | 0 | q16 1.010, q90 1.013 |
| tpcds | OF | tp1-rowgroup | 0.432 | 0.412 | 0.0000 | 82 | 0 | q16 1.010, q90 1.013 |
| tpcds | OF | tp4-single | 0.390 | 0.377 | 0.0000 | 82 | 0 | q16 1.011, q24 1.060, q90 1.014 |
| tpcds | OF | tp4-rowgroup | 0.391 | 0.376 | 0.0000 | 82 | 0 | q16 1.011, q24 1.057, q90 1.014 |
| tpcds | OF | tp4-sized | 0.389 | 0.375 | 0.0000 | 82 | 0 | q16 1.011, q24 1.060, q90 1.014 |
| tpcds | OPF | tp1-single | 0.410 | 0.395 | 0.0004 | 82 | 0 | q16 1.010, q90 1.013 |
| tpcds | OPF | tp1-rowgroup | 0.415 | 0.395 | 0.0004 | 82 | 0 | q16 1.010, q90 1.013 |
| tpcds | OPF | tp4-single | 0.374 | 0.361 | 0.0002 | 82 | 0 | q16 1.011, q24 1.060, q90 1.014 |
| tpcds | OPF | tp4-rowgroup | 0.375 | 0.360 | 0.0002 | 82 | 0 | q16 1.011, q24 1.057, q90 1.014 |
| tpcds | OPF | tp4-sized | 0.373 | 0.359 | 0.0002 | 82 | 0 | q16 1.011, q24 1.060, q90 1.014 |

## Fired, summed per bench and mode

| bench | mode | filters | pruned | reordered | walled | reverts | probes | queries probed |
|---|---|---|---|---|---|---|---|---|
| tpch | tp1-single | 6 | 0 | 16 | 1 | 0 | 0 | 0 |
| tpch | tp1-rowgroup | 7 | 0 | 16 | 1 | 0 | 0 | 0 |
| tpch | tp4-single | 7 | 0 | 16 | 1 | 0 | 0 | 0 |
| tpch | tp4-rowgroup | 7 | 0 | 16 | 1 | 0 | 0 | 0 |
| tpch | tp4-sized | 8 | 0 | 16 | 1 | 0 | 0 | 0 |
| tpcds | tp1-single | 165 | 148 | 126 | 0 | 1 | 11 | 5 |
| tpcds | tp1-rowgroup | 164 | 148 | 130 | 0 | 1 | 11 | 5 |
| tpcds | tp4-single | 162 | 146 | 132 | 0 | 2 | 12 | 6 |
| tpcds | tp4-rowgroup | 162 | 146 | 135 | 0 | 2 | 12 | 6 |
| tpcds | tp4-sized | 163 | 147 | 132 | 0 | 2 | 12 | 6 |

## Engine bytes and pandas bytes on two sides of 1.0

| bench | mode | query | engine | pandas |
|---|---|---|---|---|
| — | — | — | — | — |

## tpch: each query's ratio over written under OPF, engine bytes (OF's beside it where they differ)

| query | tp1-single | tp1-rowgroup | tp4-single | tp4-rowgroup | tp4-sized |
|---|---|---|---|---|---|
| q1 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q2 | 0.433 | 0.433 | 0.482 | 0.482 | 0.482 |
| q3 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q4 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q5 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q6 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q7 | 0.356 | 0.356 | 0.351 | 0.351 | 0.351 |
| q8 | 0.958 | 0.958 | 0.973 | 0.973 | 0.974 |
| q9 | 0.862 | 0.869 | 0.906 | 0.902 | 0.905 |
| q10 | 0.900 | 0.884 | 0.914 | 0.902 | 0.914 |
| q11 | 0.385 | 0.385 | 0.447 | 0.447 | 0.447 |
| q12 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q13 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q14 | 0.899 | 0.899 | 0.921 | 0.921 | 0.921 |
| q15 | 0.948 | 0.949 | 0.936 | 0.927 | 0.926 |
| q16 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q17 | 0.998 | 0.999 | 0.999 | 0.999 | 0.999 |
| q18 | 0.406 | 0.558 | 0.511 | 0.523 | 0.511 |
| q19 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q20 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q21 | 0.705 | 0.705 | 0.627 | 0.627 | 0.627 |
| q22 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| aggregate-groupby | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| anti-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| anti-join-reorder | 0.733 | 0.733 | 0.815 | 0.815 | 0.815 |
| cross-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| distinct-functions | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| filter-project | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| hash-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| join-int | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| left-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| left-join-fixed | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| left-join-reorder | 0.368 | 0.368 | 0.363 | 0.363 | 0.363 |
| mixed-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| nested-limits | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| nested-loop-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| nested-loop-left-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| rollup-distinct | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| rollup-grouping | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| rollup-over-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| scan-limit | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| semi-join | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| semi-join-reorder | 0.686 | 0.686 | 0.756 | 0.756 | 0.756 |
| shuffle-additive | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| shuffle-additive-avg | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| shuffle-stddev | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| rollup-stddev | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| global-stddev | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |

## tpcds: each query's ratio over written under OPF, engine bytes (OF's beside it where they differ)

| query | tp1-single | tp1-rowgroup | tp4-single | tp4-rowgroup | tp4-sized |
|---|---|---|---|---|---|
| q1 | 0.752 | 0.753 | 0.794 | 0.794 | 0.794 |
| q2 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q3 | 0.875 | 0.877 | **0.637** (0.630) | **0.637** (0.630) | **0.637** (0.630) |
| q4 | 0.366 | 0.395 | 0.263 | 0.263 | 0.263 |
| q5 | 0.207 | 0.207 | 0.191 | 0.191 | 0.191 |
| q6 | 0.037 | 0.037 | 0.034 | 0.032 | 0.033 |
| q7 | 0.423 | 0.423 | 0.335 | 0.335 | 0.335 |
| q8 | 0.227 | 0.227 | 0.175 | 0.175 | 0.175 |
| q9 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q10 | 0.683 | 0.683 | 0.595 | 0.595 | 0.595 |
| q11 | 0.359 | 0.377 | 0.243 | 0.243 | 0.243 |
| q12 | — | — | — | — | — |
| q13 | **0.344** (0.990) | **0.344** (0.990) | **0.331** (0.951) | **0.331** (0.951) | **0.331** (0.951) |
| q14 | 0.427 | 0.427 | 0.406 | 0.410 | 0.402 |
| q15 | 0.087 | 0.083 | 0.087 | 0.087 | 0.087 |
| q16 | 1.010 | 1.010 | 1.011 | 1.011 | 1.011 |
| q17 | **0.160** (0.694) | **0.160** (0.694) | **0.164** (0.854) | **0.164** (0.854) | **0.154** (0.854) |
| q18 | 0.480 | 0.480 | 0.378 | 0.378 | 0.378 |
| q19 | 0.164 | 0.164 | 0.130 | 0.130 | 0.130 |
| q20 | — | — | — | — | — |
| q21 | 0.016 | 0.016 | 0.018 | 0.018 | 0.018 |
| q22 | 0.684 | 0.676 | 0.599 | 0.538 | 0.576 |
| q23 | 0.621 | 0.623 | 0.622 | 0.622 | 0.622 |
| q24 | 0.736 | 0.736 | 1.060 | 1.057 | 1.060 |
| q25 | **0.128** (0.548) | **0.128** (0.686) | **0.118** (0.315) | **0.118** (0.315) | **0.113** (0.315) |
| q26 | 0.504 | 0.504 | 0.367 | 0.367 | 0.367 |
| q27 | — | — | — | — | — |
| q28 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q29 | **0.212** (0.247) | **0.212** (0.695) | **0.216** (0.817) | **0.254** (0.854) | **0.216** (0.817) |
| q30 | 0.902 | 0.902 | 0.925 | 0.925 | 0.925 |
| q31 | 0.296 | 0.293 | 0.210 | 0.210 | 0.210 |
| q32 | 0.203 | 0.205 | 0.518 | 0.517 | 0.517 |
| q33 | 0.170 | 0.170 | 0.134 | 0.135 | 0.134 |
| q34 | 0.593 | 0.593 | 0.597 | 0.597 | 0.597 |
| q35 | 0.605 | 0.605 | 0.536 | 0.536 | 0.536 |
| q36 | — | — | — | — | — |
| q37 | 0.098 | 0.098 | 0.116 | 0.116 | 0.116 |
| q38 | 0.653 | 0.621 | 0.513 | 0.513 | 0.513 |
| q39 | 0.022 | 0.024 | 0.025 | 0.024 | 0.025 |
| q40 | 0.060 | 0.060 | 0.059 | 0.059 | 0.059 |
| q41 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q42 | 0.126 | 0.126 | 0.081 | 0.081 | 0.081 |
| q43 | 0.614 | 0.614 | 0.495 | 0.495 | 0.495 |
| q44 | — | — | — | — | — |
| q45 | 0.113 | 0.113 | 0.108 | 0.108 | 0.108 |
| q46 | 0.676 | 0.692 | 0.666 | 0.666 | 0.666 |
| q47 | — | — | — | — | — |
| q48 | 0.390 | 0.390 | 0.333 | 0.333 | 0.333 |
| q49 | — | — | — | — | — |
| q50 | 0.564 | 0.564 | 0.631 | 0.631 | 0.631 |
| q51 | — | — | — | — | — |
| q52 | 0.129 | 0.129 | 0.122 | 0.122 | 0.122 |
| q53 | — | — | — | — | — |
| q54 | 0.623 | 0.623 | 0.731 | 0.731 | 0.731 |
| q55 | 0.149 | 0.149 | 0.117 | 0.117 | 0.117 |
| q56 | 0.145 | 0.144 | 0.105 | 0.105 | 0.105 |
| q57 | — | — | — | — | — |
| q58 | 0.027 | 0.027 | 0.034 | 0.034 | 0.034 |
| q59 | 0.998 | 0.998 | 0.999 | 0.999 | 0.999 |
| q60 | 0.185 | 0.187 | 0.148 | 0.150 | 0.148 |
| q61 | 0.082 | 0.082 | 0.064 | 0.065 | 0.064 |
| q62 | 0.238 | 0.238 | 0.292 | 0.292 | 0.292 |
| q63 | — | — | — | — | — |
| q64 | 0.498 | 0.506 | 0.538 | 0.561 | 0.538 |
| q65 | 0.337 | 0.361 | 0.328 | 0.325 | 0.314 |
| q66 | 0.077 | 0.077 | 0.097 | 0.097 | 0.097 |
| q67 | — | — | — | — | — |
| q68 | 0.632 | 0.634 | 0.633 | 0.633 | 0.633 |
| q69 | 0.604 | 0.604 | 0.508 | 0.508 | 0.508 |
| q70 | — | — | — | — | — |
| q71 | 0.234 | 0.234 | 0.188 | 0.188 | 0.188 |
| q72 | — | — | — | — | — |
| q73 | 0.617 | 0.617 | 0.627 | 0.627 | 0.627 |
| q74 | 0.372 | 0.399 | 0.269 | 0.269 | 0.269 |
| q75 | 0.421 | 0.421 | 0.389 | 0.389 | 0.389 |
| q76 | 0.984 | 0.976 | 0.967 | 0.981 | 0.967 |
| q77 | 0.205 | 0.205 | 0.170 | 0.170 | 0.170 |
| q78 | 0.655 | 0.655 | 0.682 | 0.682 | 0.682 |
| q79 | 0.618 | 0.618 | 0.630 | 0.630 | 0.630 |
| q80 | 0.072 | 0.071 | 0.075 | 0.077 | 0.077 |
| q81 | 0.873 | 0.883 | 0.887 | 0.887 | 0.887 |
| q82 | 0.130 | 0.130 | 0.164 | 0.164 | 0.164 |
| q83 | 0.225 | 0.225 | 0.292 | 0.292 | 0.292 |
| q84 | 0.993 | 0.993 | 0.994 | 0.993 | 0.994 |
| q85 | **0.518** (0.776) | **0.518** (0.776) | **0.453** (0.690) | **0.453** (0.690) | **0.453** (0.690) |
| q86 | — | — | — | — | — |
| q87 | 0.661 | 0.631 | 0.519 | 0.519 | 0.519 |
| q88 | 0.881 | 0.881 | 0.878 | 0.878 | 0.878 |
| q89 | — | — | — | — | — |
| q90 | 1.013 | 1.013 | 1.014 | 1.014 | 1.014 |
| q91 | 0.836 | 0.836 | 0.713 | 0.713 | 0.713 |
| q92 | 0.225 | 0.225 | 0.523 | 0.523 | 0.205 |
| q93 | 1.000 | 1.000 | 1.000 | 1.000 | 1.000 |
| q94 | 0.993 | 0.993 | 0.992 | 0.992 | 0.992 |
| q95 | 0.999 | 0.999 | 0.997 | 0.997 | 0.997 |
| q96 | 0.954 | 0.954 | 0.953 | 0.953 | 0.953 |
| q97 | 0.593 | 0.593 | 0.477 | 0.477 | 0.477 |
| q98 | — | — | — | — | — |
| q99 | 0.236 | 0.236 | 0.288 | 0.288 | 0.288 |
