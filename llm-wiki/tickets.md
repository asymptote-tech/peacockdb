# peacockdb tickets

**This file is the index; the tickets themselves live in individual files under
[`tickets/`](tickets/), one per milestone.** Add a ticket to the file of the milestone it
blocks, never here.

Migrated from GitHub issues on 2026-07-31; GitHub issues are closed and these files are the
registry. The number is the permanent ticket ID. Each ticket carries an `<a id="tNN">` anchor
above its header, which the cost widget links to, so link a ticket as
`tickets/<milestone>.md#tNN`. The header format is in `coding-style.md` (Documentation, Tickets);
`scripts/ticket_widget.py` shows the label beside the number. Device labels are `tp<N>-<tier>` (micro=100MiB, mini=2GiB,
standard=12GiB).

New tickets take the next free number (currently 332), one ID space across every file. 264–279
are reserved for chain J, whose next number is 268.
Finished and lapsed tickets move to `archive/archived-tickets.md` (Done / Stale). Numbers
are never reused, so an old reference still resolves there.

## Contents

110 open tickets, in file order.

| File | Milestone | Open | Tickets |
|---|---|--:|---|
| [`corpus-coverage.md`](tickets/corpus-coverage.md) | Corpus rollout: every corpus query on the cpu and the device, all modes | 0 |  |
| [`complete-coverage.md`](tickets/complete-coverage.md) | MVP SQL functionality: shapes the corpus does not reach | 11 | #239 #195 #161 #144 #261 #249 #283 #284 #264 #267 #327 |
| [`scalars.md`](tickets/scalars.md) | Scalar functions and expressions, for MVP SQL | 16 | #224 #211 #203 #223 #218 #222 #221 #219 #200 #162 #230 #288 #255 #292 #293 #326 |
| [`joins.md`](tickets/joins.md) | Join execution | 4 | #243 #245 #246 #250 |
| [`df-upgrade.md`](tickets/df-upgrade.md) | The DataFusion upgrade | 8 | #241 #23 #166 #228 #247 #257 #322 #323 |
| [`memory.md`](tickets/memory.md) | Memory accounting and budgets | 8 | #182 #179 #177 #167 #229 #265 #296 #331 |
| [`optimizer.md`](tickets/optimizer.md) | The optimizer project | 26 | #73 #101 #140 #170 #141 #139 #147 #20 #71 #19 #16 #75 #146 #158 #142 #138 #298 #299 #300 #301 #304 #291 #294 #295 #297 #321 |
| [`performance.md`](tickets/performance.md) | The pre-production performance path | 10 | #150 #148 #231 #242 #248 #286 #290 #305 #330 #319 |
| [`benchmarks.md`](tickets/benchmarks.md) | Wall-time benchmarks | 4 | #317 #226 #69 #329 |
| [`system-hardening.md`](tickets/system-hardening.md) | Pre-production system hardening | 11 | #238 #13 #196 #169 #128 #244 #260 #204 #289 #307 #308 |
| [`testinfra.md`](tickets/testinfra.md) | Tests, CI, hosts and testdata | 10 | #178 #176 #306 #309 #310 #316 #312 #314 #315 #328 |
| [`documentation.md`](tickets/documentation.md) | Documentation and agent tooling | 2 | #324 #325 |
