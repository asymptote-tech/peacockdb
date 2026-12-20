# filters-on — detail

## Routing

- Branch `ENS-filters-on`, on `filters`.
- The CPU makes the goldens, through `scripts/build-test.sh` with the sf1 datasets linked in. The
  device tests compile here, and they run on a GPU.

## What is built

- The `opt` entry of `VARIANTS` has `filters: true`, and every other knob off. `FILTERS_ALONE` is
  the same knob set by name. Parity and the suites use it.
- `test_support::planned_node_lines` gives a section's node lines less `output_rows=` and
  `output_bytes=`. `order-on`'s sf40 digest calls it.
- `test_support/stage_f.rs` compiles in the two `differences.txt` files too. It has two child
  modules:
  - `differences.rs` reads the list. Stage F takes `cost` and `fact:<kind>.<field>` alone. It takes
    the kinds and their fields from the log's own fact constructors, so the two cannot drift.
  - `committed.rs` holds the two checks on committed text, costs and `fired` sums.
- `tests/test_corpus_goldens/opt_goldens.rs` holds the node-line check, "At the most", the floor and
  their planted red cases. The identity test and `knobs_are_off` are gone.
- `cpu_variant_case` calls parity when the switches are exactly `filters`, from the variant or from
  `PCK_OPT_KNOBS`. It does so before it writes a golden. Thus a regeneration cannot commit facts
  that stage F does not have.
- `tests/filters.rs` has one `observed` helper, which runs a plan with the filter in flight. It
  holds the facts to the counts, the bytes in flight to zero, and the holds to the releases. The
  matrix, the end-to-end tier and the whole-plan cases use it.
- On the device, a `live_cpu` answer is compared with a CPU run of the same variant. That CPU run
  now has the observer too.

## Subtle points

- The node-line check has no guard on the knobs. It is red as soon as a rule that moves a plan is
  on, and `order-on` then replaces it.
- A listed `fact:` field is skipped in facts of its kind alone. Parity then compares again with
  that field included, so a listed field that is equal is red.
- `fired` goes through the same comparison as `build` and `scan`, on stage F's first two fields.
- The join fixture plans each query two times, and compares the render, or the refusal, and the
  log. So every planner test on that fixture has the check.
- `q33_prunes_in_flight` holds that the end-to-end tier has a query that prunes. Without it, the
  tier could be green while no run prunes.

## The scope

Two files outside the spec's scope change, in comments alone, because they cited #16:
- `row_groups` in `flatbuffers/gpu_plan.fbs`. An empty list reads all row groups, and no writer
  fills the list today. A load names its row groups per call, and a filter in flight prunes those.
- The row group choice in `cpp/src/operators/scan.cpp`. An empty list reads all.

Neither comment cites a ticket now. Only comments change in the generated Rust and C++ code.

`peacockdb-core/src/planner/mod.rs` is in the spec's scope and does not change. Its comment is
true: no rule reads `PlanStatistics` yet, and the filter in flight reads the footer cache itself.
Its `dead_code` allow is still necessary for the same reason.

The planning budget's split is also outside the spec's scope. `join-order` sets the counts from sf1
plans, because the sf40 plans come with `order-on`. `order-on` checks the counts on them. Design
section 6, `join-order.md` and `order-on.md` say so.

## The dark run's costs against stage F's

The comparison was made before the goldens. The dark run (`PCK_OPT_KNOBS=filters`, 1047 cells,
all green) prints the opt cost and the written cost of each cell. They were compared with the
`optimized` and `planned` lines of stage F.

All 650 priced sections are equal: 48 of tpch and 82 of tpcds at each of the five modes. Every
`planned` cost equals the written cost. So x stays 0 after a prune, and there is no named
difference. Both lists stay empty.

The sums of `peacockdb_cost`. Each opt sum equals stage F's `optimized` sum:

| bench | mode | written | opt | opt / written |
|---|---|--:|--:|--:|
| tpch | `tp1-single` | 12092647980 | 12092647980 | 1.000 |
| tpch | `tp1-rowgroup` | 12400587051 | 12400587051 | 1.000 |
| tpch | `tp4-single` | 17059236718 | 17059236718 | 1.000 |
| tpch | `tp4-rowgroup` | 17326905098 | 17326905098 | 1.000 |
| tpch | `tp4-sized` | 17054734398 | 17054734398 | 1.000 |
| tpcds | `tp1-single` | 45464953109 | 24958948497 | 0.549 |
| tpcds | `tp1-rowgroup` | 45571261555 | 25065219062 | 0.550 |
| tpcds | `tp4-single` | 90092647045 | 44832570409 | 0.498 |
| tpcds | `tp4-rowgroup` | 90221809587 | 44922895364 | 0.498 |
| tpcds | `tp4-sized` | 90092292510 | 44794194439 | 0.497 |

At each mode, 59 of the 82 tpcds queries cost less than written, and no query costs more. The
pbench cells, which stage F does not price, cost the same as written.

## The goldens

- `UPDATE_CANONICAL=1` over the `cpu_opt_` cells makes the 45 files. A second regeneration gives
  the same bytes.
- 25 files change. They are the 15 `.opt.decisions.txt`, and tpcds' `.opt.cpu.txt` and
  `.opt.cost.txt` at the five modes.
- The other 20 stay as they are, because nothing is pruned in tpch and pbench. tpch fires 3 filters
  at each mode, and their builds leave every row group.
- No other golden changes.
- The `fired` sums of the committed logs equal stage F's at each mode: 3 and 0 in tpch, 163 and
  149 in tpcds. Every pbench log says `fired filters=0 pruned=0`.

## Each check red on a planted case

Cases that stay in the tree, as tests:

| check | planted |
|---|---|
| node lines | another row group list, another node, a missing section |
| "At the most" | an opt cost one higher and one lower, a section on one side alone, a `planned` cost that is not the written one |
| named differences | a listed `cost` and a listed `fact:` field that are equal, a query stage F does not price, a line outside the grammar |
| floor | `filters` or `pruned` below stage F's sum, a log with no `fired` line |

Mutations, each one run and then restored:

| mutation | red |
|---|---|
| the knob on, the old goldens | `cpu_opt_tpcds_q19` at the five modes; 295 costs of "At the most"; the floor |
| survival keeps every row group whose build has keys | 295 tpcds opt cells, by parity; `q33_prunes_in_flight` |
| survival keeps no group that has bounds | 315 tpcds opt cells, 310 by the answer and 5 by parity; the 15 tpch opt cells that fire a filter (q2, q16 and q20), by the answer; 8 end-to-end queries, by their answers |
| an end-to-end run gives no rows to compare | tpch q20 and q21, the two end-to-end queries run under it |
| pbench's rule expects another line | the 397 pbench opt cells |
| the planner sizes the plan otherwise when `filters` is on | 20 tests on the join fixture |
| a `cost` and a `fact:build.rows` line for q19 in tpcds' list, both equal | "At the most"; `cpu_opt_tpcds_q19_tp1_single` |

## Times

On one 12-core host, from the same tree before and after:

| run | cases | before | after |
|---|--:|--:|--:|
| `test_cpu_corpus` | 3574 | 420 s | 349 s |
| the `cpu_opt_` cells, no golden read or written | 1047 | 158 s | 115 s |
| the `cpu_opt_` cells under `UPDATE_CANONICAL=1` | 1047 | 338 s | 345 s, 379 s |

The "before" of the second row is a dark run with `order` on, a switch no rule reads yet. The two
"after" regenerations shared the host with another build for part of the time.

In CI, "before" is run 50525070612 on `a3a63acc`, with every `opt` switch off. "After" is run
50626124094 on `ee671234`:

| what | cases | before | after |
|---|--:|--:|--:|
| `test_cpu_corpus`, 25.02 leg | 3574 | 396.5 s | 438.2 s |
| `test_cpu_corpus`, 25.10 leg | 3574 | 344.3 s | 428.7 s |
| `gpu_tests::` | 784 | 1231.9 s | 1234.3 s |
| `test_gpu_corpus` | 2077 | 1606.7 s | 1518.4 s |
| the `gpu-tests` job | | 49 min 24 s | 49 min 15 s |

Each column is one run. The CPU legs take 42 s and 84 s more, and the same tier on the 12-core host
takes 71 s less. So two runs do not tell the rule's cost from the runner's. The spec gives 30 of 150
minutes for `gpu-tests`. The measured value is 49.

## Evidence

CPU, in the build image, through `scripts/build-test.sh`:
- `-p peacockdb-core --features rust-only`: `--lib` 1503 passed and 2 ignored,
  `test_cpu_corpus` 3574 passed, `test_corpus_goldens` 82, `test_golden_format` 41,
  `test_cost_model` 3, `test_crate_privacy` 1.
- `-p cost-report`: 57 passed, with the bytes and coverage checks over the new goldens, and
  `test_source_formatting` 61.
- `-p peacockdb`: 5 passed.
- Python: `test_reference.py` 22, `test_reference_cost.py` 3, `test_cost_report.py` 18,
  `test_run.py` 12 and `test_ticket_widget.py` 11 passed.
- The device tests: `--gpu --build --no-release-bench` builds and stages them, with no warning in
  the Rust code.

The pipeline, run 50626124094 on `ee671234`, green with `gpu-tests`:
- `peacockdb_core_gpu_lib`: 784 passed.
- `test_gpu_corpus`: 2077 passed. The C++ plan tests: 143 passed.

## Hand-offs

- `order-on` replaces the node-line check, and its sf40 digest calls
  `test_support::planned_node_lines`.
- Parity runs in an `opt` cell only with exactly `filters` on, and so does pbench's rule. With
  `order` on, both stop, and no test goes red for it.
- So `order-on` points parity, "At the most" and the floor at stage OF. `test_support/stage_f.rs`
  compiles in stage F alone.
- A known difference goes into `scripts/exec_model/testdata/reference/<bench>/F/differences.txt`,
  with its cause here.
