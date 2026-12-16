# The bound, and q20's condition

Stage OPF of the reference (`scripts/exec_model/testdata/reference/<bench>/OPF/`), made by the
prototype under `Fidelity.ENGINE` (`optimizer/probe_first.py`). A pre-run's share is its estimated
cost over the written plan's, both by `cost.estimated_cost`: per node, whole rows times its row's
width in engine widths, whole, weighted by its kind's `cost_model.conf` category. A query whose
pre-runs all lie within the bound runs them; one past it keeps OF's run.

**The fraction chosen is 0.6801 %** (`BOUND = 1192944 / 175402194`, tpcds q85's pre-run at
`tp1-single` and `tp1-rowgroup`): of the 12 distinct shares over both benches and five modes, the
one that makes OPF's summed cost least. It lies in the window **[0.6801 %, 1.0385 %)**, up to tpcds
q3's share at `tp1-rowgroup`, which the bound keeps out. Design section 4.2's window,
[7.87 %, 11.36 %), was over the written run's measured cost in pandas' bytes; in the estimated
measure every share of the corpus is under 1.04 %, so the window moves down by an order.

**tpch has no lost build at any mode** under the sampled `LIKE`: three of its 48 queries hold a
candidate, q2, q16 and q20, at every mode, and O's plan reaches every pair of each (`verdict
reached` in `.ordered.txt`). The window is tpcds's alone.

**Condition 2 is not run.** `prototype-stages` chose condition 1, the sampled `LIKE`
(`llm-wiki/artifacts/prototype-stages/conditions.md`), which clears the default mark a `LIKE`
would carry, so condition 2 (a candidate whose estimate carries the mark counts as lost) has no
mark to read on q20, q2 or q16. Every stage, F, O, OF, OPF and stop, carries condition 1.
tpch q20 under OPF is OF's run: 1.000 of written at every mode, engine bytes (`opf.md`).

**The probes that do not pay** at the chosen fraction: tpcds q3 at `tp4-single`, `tp4-rowgroup`
and `tp4-sized`, 0.637 of written against OF's 0.630: the pre-run's own 1,975,572 bytes, +1.0 %
over OF in engine bytes and +1.4 % in pandas', as design section 2 measured at tp4. Its pre-run of `date_dim`
leaves `store_sales` all 24 of its row groups and the second order is O's, so the pre-run is paid
for nothing. Every other
admitted query pays: OPF under OF at every mode it probes.

## Each pre-run's estimated share, by mode

| query | mode | pre-run | build | estimated cost | written's | share | verdict | OPF / written | OF / written |
|---|---|---|---|---|---|---|---|---|---|
| tpcds q3 | tp1-rowgroup | 1 | 1 | 1978397 | 190508139 | 1.038 % | bound | 0.877 | 0.877 |
| tpcds q3 | tp4-single | 1 | 1 | 1978397 | 453932374 | 0.436 % | run | 0.637 | 0.630 |
| tpcds q3 | tp4-rowgroup | 1 | 1 | 1978397 | 453932374 | 0.436 % | run | 0.637 | 0.630 |
| tpcds q3 | tp4-sized | 1 | 1 | 1978397 | 453932374 | 0.436 % | run | 0.637 | 0.630 |
| tpcds q13 | tp1-single | 1 | 0 | 1192944 | 397424357 | 0.300 % | run | 0.344 | 0.990 |
| tpcds q13 | tp1-rowgroup | 1 | 0 | 1192944 | 397424357 | 0.300 % | run | 0.344 | 0.990 |
| tpcds q13 | tp4-single | 1 | 0 | 1192944 | 416160080 | 0.287 % | run | 0.331 | 0.951 |
| tpcds q13 | tp4-rowgroup | 1 | 0 | 1192944 | 416160080 | 0.287 % | run | 0.331 | 0.951 |
| tpcds q13 | tp4-sized | 1 | 0 | 1192944 | 416160080 | 0.287 % | run | 0.331 | 0.951 |
| tpcds q17 | tp1-single | 1 | 2 | 1337596 | 305522407 | 0.438 % | run | 0.160 | 0.694 |
| tpcds q17 | tp1-single | 2 | 3 | 1337596 | 305522407 | 0.438 % | run | 0.160 | 0.694 |
| tpcds q17 | tp1-single | 3 | 4 | 1334622 | 305522407 | 0.437 % | run | 0.160 | 0.694 |
| tpcds q17 | tp1-rowgroup | 1 | 2 | 1337596 | 305522407 | 0.438 % | run | 0.160 | 0.694 |
| tpcds q17 | tp1-rowgroup | 2 | 3 | 1337596 | 305522407 | 0.438 % | run | 0.160 | 0.694 |
| tpcds q17 | tp1-rowgroup | 3 | 4 | 1334622 | 305522407 | 0.437 % | run | 0.160 | 0.694 |
| tpcds q17 | tp4-single | 1 | 2 | 1337596 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-single | 2 | 3 | 1337596 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-single | 3 | 4 | 1334622 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-rowgroup | 1 | 2 | 1337596 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-rowgroup | 2 | 3 | 1337596 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-rowgroup | 3 | 4 | 1334622 | 723108401 | 0.185 % | run | 0.164 | 0.854 |
| tpcds q17 | tp4-sized | 1 | 2 | 1337596 | 723108401 | 0.185 % | run | 0.154 | 0.854 |
| tpcds q17 | tp4-sized | 2 | 3 | 1337596 | 723108401 | 0.185 % | run | 0.154 | 0.854 |
| tpcds q17 | tp4-sized | 3 | 4 | 1334622 | 723108401 | 0.185 % | run | 0.154 | 0.854 |
| tpcds q25 | tp1-single | 1 | 2 | 1784015 | 367233968 | 0.486 % | run | 0.128 | 0.548 |
| tpcds q25 | tp1-single | 2 | 3 | 1784015 | 367233968 | 0.486 % | run | 0.128 | 0.548 |
| tpcds q25 | tp1-single | 3 | 4 | 1781057 | 367233968 | 0.485 % | run | 0.128 | 0.548 |
| tpcds q25 | tp1-rowgroup | 1 | 2 | 1784015 | 367233968 | 0.486 % | run | 0.128 | 0.686 |
| tpcds q25 | tp1-rowgroup | 2 | 3 | 1784015 | 367233968 | 0.486 % | run | 0.128 | 0.686 |
| tpcds q25 | tp1-rowgroup | 3 | 4 | 1781057 | 367233968 | 0.485 % | run | 0.128 | 0.686 |
| tpcds q25 | tp4-single | 1 | 2 | 1784015 | 863922291 | 0.207 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-single | 2 | 3 | 1784015 | 863922291 | 0.207 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-single | 3 | 4 | 1781057 | 863922291 | 0.206 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-rowgroup | 1 | 2 | 1784015 | 863922291 | 0.207 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-rowgroup | 2 | 3 | 1784015 | 863922291 | 0.207 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-rowgroup | 3 | 4 | 1781057 | 863922291 | 0.206 % | run | 0.118 | 0.315 |
| tpcds q25 | tp4-sized | 1 | 2 | 1784015 | 863922291 | 0.207 % | run | 0.113 | 0.315 |
| tpcds q25 | tp4-sized | 2 | 3 | 1784015 | 863922291 | 0.207 % | run | 0.113 | 0.315 |
| tpcds q25 | tp4-sized | 3 | 4 | 1781057 | 863922291 | 0.206 % | run | 0.113 | 0.315 |
| tpcds q29 | tp1-single | 1 | 2 | 1204758 | 306280871 | 0.393 % | run | 0.212 | 0.247 |
| tpcds q29 | tp1-single | 2 | 3 | 1782535 | 306280871 | 0.582 % | run | 0.212 | 0.247 |
| tpcds q29 | tp1-single | 3 | 4 | 1781057 | 306280871 | 0.582 % | run | 0.212 | 0.247 |
| tpcds q29 | tp1-rowgroup | 1 | 2 | 1204758 | 306280871 | 0.393 % | run | 0.212 | 0.695 |
| tpcds q29 | tp1-rowgroup | 2 | 3 | 1782535 | 306280871 | 0.582 % | run | 0.212 | 0.695 |
| tpcds q29 | tp1-rowgroup | 3 | 4 | 1781057 | 306280871 | 0.582 % | run | 0.212 | 0.695 |
| tpcds q29 | tp4-single | 1 | 2 | 1204758 | 723871091 | 0.166 % | run | 0.216 | 0.817 |
| tpcds q29 | tp4-single | 2 | 3 | 1782535 | 723871091 | 0.246 % | run | 0.216 | 0.817 |
| tpcds q29 | tp4-single | 3 | 4 | 1781057 | 723871091 | 0.246 % | run | 0.216 | 0.817 |
| tpcds q29 | tp4-rowgroup | 1 | 2 | 1204758 | 723871091 | 0.166 % | run | 0.254 | 0.854 |
| tpcds q29 | tp4-rowgroup | 2 | 3 | 1782535 | 723871091 | 0.246 % | run | 0.254 | 0.854 |
| tpcds q29 | tp4-rowgroup | 3 | 4 | 1781057 | 723871091 | 0.246 % | run | 0.254 | 0.854 |
| tpcds q29 | tp4-sized | 1 | 2 | 1204758 | 723871091 | 0.166 % | run | 0.216 | 0.817 |
| tpcds q29 | tp4-sized | 2 | 3 | 1782535 | 723871091 | 0.246 % | run | 0.216 | 0.817 |
| tpcds q29 | tp4-sized | 3 | 4 | 1781057 | 723871091 | 0.246 % | run | 0.216 | 0.817 |
| tpcds q85 | tp1-single | 1 | 1 | 1192944 | 175402194 | 0.680 % | run | 0.518 | 0.776 |
| tpcds q85 | tp1-rowgroup | 1 | 1 | 1192944 | 175402194 | 0.680 % | run | 0.518 | 0.776 |
| tpcds q85 | tp4-single | 1 | 1 | 1192944 | 237955375 | 0.501 % | run | 0.453 | 0.690 |
| tpcds q85 | tp4-rowgroup | 1 | 1 | 1192944 | 237955375 | 0.501 % | run | 0.453 | 0.690 |
| tpcds q85 | tp4-sized | 1 | 1 | 1192944 | 237955375 | 0.501 % | run | 0.453 | 0.690 |

## OPF's summed cost at each fraction

Engine bytes over both benches and five modes; a query whose largest share passes the fraction keeps OF's run, as measured.

| fraction | admitted at | queries admitted | summed cost | over the least |
|---|---|---|---|---|
| 0.1850 % | tpcds q17 tp4-rowgroup, q17 tp4-single, q17 tp4-sized | 3 | 208026356359 | +2.0721% |
| 0.2065 % | tpcds q25 tp4-rowgroup, q25 tp4-single, q25 tp4-sized | 6 | 207523210051 | +1.8252% |
| 0.2463 % | tpcds q29 tp4-rowgroup, q29 tp4-single, q29 tp4-sized | 9 | 206248368433 | +1.1997% |
| 0.2867 % | tpcds q13 tp4-rowgroup, q13 tp4-single, q13 tp4-sized | 12 | 205403925771 | +0.7853% |
| 0.3002 % | tpcds q13 tp1-rowgroup, q13 tp1-single | 14 | 204872894883 | +0.5248% |
| 0.4358 % | tpcds q3 tp4-rowgroup, q3 tp4-single, q3 tp4-sized | 17 | 204878821599 | +0.5277% |
| 0.4378 % | tpcds q17 tp1-rowgroup, q17 tp1-single | 19 | 204565491828 | +0.3739% |
| 0.4858 % | tpcds q25 tp1-rowgroup, q25 tp1-single | 21 | 204220918589 | +0.2049% |
| 0.5013 % | tpcds q85 tp4-rowgroup, q85 tp4-single, q85 tp4-sized | 24 | 204047737528 | +0.1199% |
| 0.5820 % | tpcds q29 tp1-rowgroup, q29 tp1-single | 26 | 203895681088 | +0.0453% |
| 0.6801 % | tpcds q85 tp1-rowgroup, q85 tp1-single | 28 | 203803369590 | +0.0000% |
| 1.0385 % | tpcds q3 tp1-rowgroup | 29 | 203805345162 | +0.0010% |
