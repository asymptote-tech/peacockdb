# Filters in flight are on in the opt cells, held to stage F

Kind: production

This is the enabling task of `filters` (`optimizer-port-design.md`, section 9). It turns `filters`
on in the knobs of the `opt` variant. It makes every opt golden again, and it holds the result to
stage F of the reference. It closes #16.

The task stands on `filters`. Paths below are on that tree. `REF/` is
`scripts/exec_model/testdata/reference/`.

## Words

- An **opt cell** is a corpus cell run under the `opt` variant.
- The **opt goldens** are `testdata/goldens/<ds>.sf1/<mode>-mini.opt.cpu.txt`, `.opt.cost.txt` and
  `.opt.decisions.txt`, for `tpch`, `tpcds` and `pbench` at the five modes: 45 files.
- **Stage F** is the written plan run with filters in flight and no other rule
  (`REF/<bench>/F/`).
- A **fact** is a `build`, `scan` or `fired` line that `filters` writes in the decision log. The
  **fact kind** is the first word of the line.
- The **dark run** is `filters`' run of the CPU corpus under `PCK_OPT_KNOBS=filters`.
- A **named difference** is a line of `REF/<bench>/F/differences.txt`.
- A **node line** of a `.cpu.txt` section is a `Kind: …` line. A **figure line** is the indented
  line under it, with `in_rows=`, `batch_rows=`, `batch_bytes=` and, for a pruned load,
  `executed_groups=`.

## The switch

The `opt` entry of `VARIANTS` (`test_support/mod.rs`) gets `filters: true`. The other knobs stay
off. `OptimizerKnobs::default()` stays off, and so does the CLI's default (design section 5.2).

Each CPU opt cell then runs through `run_observed` with `InFlight`. Each device opt cell runs
through `filters`' device entry. `PCK_OPT_KNOBS` keeps its meaning.

## The opt goldens

The 45 opt goldens are made again with `UPDATE_CANONICAL=1` over the `cpu_opt_` cells. No written
golden changes: the written `.cpu.txt`, `.cost.txt`, answers and plans stay byte for byte.

What changes in the opt goldens:
- Each `.opt.decisions.txt` section has the header `rules=filters` and the facts of its run.
- In `.opt.cpu.txt`, a pruned load and the nodes above it have lower `output_rows=` and
  `output_bytes=` on their node lines. A pruned load also gets `executed_groups=` on its figure
  line. Its node line keeps its planned `partition_groups` (`build-gate`).
- Each `.opt.cost.txt` section prices the pruned run.

`filters` moves no plan. So the node lines of each `.opt.cpu.txt` section equal those of the
written section, with `output_rows=` and `output_bytes=` removed. Figure lines are not compared.
`opt-identity` defines this same comparison for the sf1 digest (`opt-identity.md`, the sf40 orders
digest). One function does it, and `order-on`'s digest calls it.

This check replaces the identity test
`every_opt_file_is_its_written_one_while_the_opt_knobs_are_off` (`tests/test_corpus_goldens.rs`).
That test returns at once when a knob is on, so it would test nothing. The new check holds while
every knob but `filters` is off. `order-on` replaces it, because order moves plans.

## The checks on committed files

"At the most", the floor, the named differences of value `cost`, bytes and coverage read committed
files only.
- "At the most" and the floor are new tests in `tests/test_corpus_goldens.rs`, the goldens tier.
  They read stage F through the module that `filters` compiles in with `include_str!`. This task
  adds the two `differences.txt` files to that module. Thus one Rust parser reads stage F, and no
  test reads `scripts/` at run time.
- The bytes and coverage checks stay in cost-report (`cost-report/src/variants/tests.rs`).

### At the most

For each (query, mode) of tpch and tpcds, the `peacockdb_cost` of the `.opt.cost.txt` section
equals the `peacockdb_cost` of the `optimized` line in `REF/<bench>/F/<mode>.costs.txt`. It is an
integer equality. A section with a named difference of value `cost` for that query and mode is not
compared.

The check is red in these cases too:
- an opt content section with no priced stage F section, or a priced stage F section with no opt
  content section;
- a stage F `planned` cost that differs from the written `.cost.txt` cost of the same section.

The equality is the design's "At the most" with tolerance 2x = 0. `prototype-widths` measured
x = 0 over the 650 written sections (`llm-wiki/artifacts/prototype-widths/written.md`). Stage F's
`planned` cost equals the engine's written cost in each of those 650 sections (derived from the
committed files). The second red case above keeps that true. So equal opt costs give equal ratios.

x was measured on written plans only. After a prune, the prototype and the engine lay out the lanes
by the same rule, written two times (`build-gate.md`, "Batch shape"). No committed run compares
the two after a prune. The dark run writes the opt cost of each cell. This task compares those costs
with stage F's before it makes the goldens. The detail file records the result. A query whose cost
differs gets a cause. A defect is fixed in the engine. A difference from a cause outside the engine
becomes a named difference of value `cost`.

### The floor

For each bench and mode, the `fired` facts of the `.opt.decisions.txt` sections are summed. Each sum
must be at least stage F's sum, which the test adds up from the `fired` lines of
`REF/<bench>/F/<mode>.costs.txt`. Today these sums are as follows (derived), the same at each mode:

| bench | `filters` | `pruned` |
|---|--:|--:|
| tpch | 3 | 0 |
| tpcds | 163 | 149 |

A bench whose sum is lower is red, so a rule that never fires is red. pbench has no reference.

## Parity in the opt cells

Parity is `filters`' comparison of a run's facts with stage F, per query (`filters.md`, "Parity
with stage F"). In `filters` it runs only in the dark run. Here it also runs in each CPU opt cell
whose knobs are exactly `filters`, in `cpu_variant_case`. It thus runs in `test_cpu_corpus`, in
both dataset-matrix legs. It reads the run's facts, not the committed log.

The pbench rule of parity, `fired filters=0 pruned=0` in each cell, also runs in each pbench opt
cell. The committed pbench logs then hold it.

The comparator takes its list of skipped fields as an argument. In the opt cells the list is the
named differences whose `<node>` is `fact:…`.

## Named differences

The grammar of `differences.txt` is `<query> <mode|*> <node> <cause>`. This task adds two values of
`<node>`:
- `cost`: the opt cost differs from stage F's `optimized` cost;
- `fact:<kind>.<field>`: a field of a fact differs, for example `fact:build.outside_started`.

The grammar is stated once, in the docstring of `scripts/exec_model/reference.py`. The
`Difference.node` comment, `scripts/exec_model/README.md` and the header of each stage's
`differences.txt` refer to it. `differences.txt` is not an input digest of a section, so a change
to it moves no section of the reference.

Each listed difference must still differ:
- a `cost` line differs when the two costs differ, at each mode the line names (`*` is each of
  the five);
- a `fact:` line differs when at least one fact of that kind in the query has a different value in
  that field.

These are red:
- a listed `cost` line whose costs are equal (in the goldens tier);
- a listed `fact:` line whose field is equal (in the CPU opt cell);
- a listed line whose query and mode stage F does not price;
- a `fact:` line whose kind or field is not in the log grammar of `filters`;
- a line of stage F's list with any other `<node>` value. The written stage keeps `answer`, and
  stage F does not use it.

Today both lists are empty. Each line that this task adds gets its cause in the detail file.

## Bytes and coverage

The bytes check (`opt ≤ 1.10 × written`) and the coverage check of `opt-identity` stay as they are.
They now judge pruned runs. In stage F, no query costs more than written (derived), so the bytes
check has no reason to go red.

## The suites with the rule on

The design's "Answers" row asks for the end-to-end, join-fixture and whole-plan suites with every
rule on (section 5.1). `filters` leaves them to this task.
- **End to end** (`peacockdb-core/src/tests/end_to_end.rs`): each query also runs with `InFlight`
  through `run_observed`, at the five modes. Its answer equals the run with no observer.
- **Join fixture** (`peacockdb-core/src/tests/join_fixture.rs` and the planner tests that use
  it): `filters` acts at run time only. So each plan with `filters` on equals the plan with every
  knob off.
- **Whole plan** (`peacockdb-core/src/tests/gpu_tests/whole_plan.rs`): each case also runs with
  `filters` on, on the device and on the CPU. Each answer equals the run with no observer.

## The device

The device opt cell holds its decision log to the committed `.opt.decisions.txt` and its render to
`.opt.cpu.txt`, as today. With `filters` on, it reads the key summary on the device and prunes. The
device must give the same facts and the same render as the CPU, byte for byte (design section 5.1,
"Device equals CPU").

`gpu-tests` runs on the final commit by a dispatch of the pipeline. Today it takes 30 of its 150
minutes (measured, `build-test.md`). The detail file records the time after this task.

## The sf40 orders check

The design gives the sf40 orders check to each enabling task. `filters` moves no plan, so its opt
sf40 plans would equal the written ones, and the check could not fail here. None of the check
exists yet: no generator, no file format, no digest test and no local sf40 data. `order-on` (13),
the first task that changes a plan, takes all of it. This task has no artifacts directory.

## Ticket #16

#16 closes as a join-to-scan special case, by the design's decision (section 13). The ticket asks
in bold for groundwork for CTEs. What closes it is the range and up to 50 values of each build's
keys, which prune the unstarted loads at `BuildDone`. It builds no tee and no diamond. #101 keeps
the tee.

These changes close it:
- the ticket moves to `llm-wiki/archive/archived-tickets.md`, under "Done", with a paragraph that
  says what was built and what was not;
- `llm-wiki/tickets/optimizer.md` loses its contents line, and its mentions in #73, #101 and #71
  are made true;
- `llm-wiki/tickets.md`: `#16` leaves the optimizer row's list, the row's count goes from 26 to 25,
  and the total goes from 99 to 98 open tickets;
- the comments of `planner/translator/scan_mapping/rowgroup_prune.rs` that cite #16 for multi-file
  scans and dynamic ranges cite #71;
- the board's link to #16 (`llm-wiki/tasks/tasks.md`, row 7) points to the archive.

Of the ticket's three validation queries, stage F prunes in q19 and q33. q3 fires one filter and
prunes nothing. The archive paragraph says so.

## CI time

The detail file records, before and after this task:
- the `test_cpu_corpus` time per dataset-matrix leg;
- the regeneration time of the 1047 opt cells;
- the `gpu-tests` time.

## Tests

- The node-line check, with two planted cases:
  - a section that differs from written only in `output_rows=`, `output_bytes=` and
    `executed_groups=` is green;
  - a section whose node lines differ otherwise is red.
- "At the most", with planted cases:
  - a cost one above stage F's is red;
  - a cost one below stage F's is red;
  - a section that a `cost` line lists is not compared;
  - a missing section on either side is red;
  - a `planned` cost that differs from written is red.
- The floor, with a planted case: `fired` sums below stage F's are red.
- Parity in each CPU opt cell. Unit tests in `test_support` give the comparator a list:
  - an engine fact that differs from stage F and is not listed is red;
  - a listed `fact:` line whose field is equal is red.
- The named differences: a planted case for each red case of "Named differences".
- The suites with the rule on, as above.
- The bytes and coverage checks over the new goldens.
- The device opt cells in `gpu-tests`, by a dispatch.

## Scope

- `peacockdb-core/src/test_support/`: the `opt` knobs; parity in the CPU opt cell; the two
  `differences.txt` files in the compiled-in stage F module, and their reader.
- `peacockdb-core/tests/test_corpus_goldens.rs`: the identity test goes; the node-line check,
  "At the most" and the floor come in.
- `peacockdb-core/src/tests/`: the end-to-end, join-fixture and whole-plan suites with `filters`
  on.
- `testdata/goldens/{tpch,tpcds,pbench}.sf1/`: the 45 opt goldens, made again.
- `REF/{tpch,tpcds}/F/differences.txt`, `scripts/exec_model/reference.py` (docstring and the
  `Difference.node` comment) and `scripts/exec_model/README.md`: the grammar, and any named
  difference.
- `llm-wiki/tickets.md`, `llm-wiki/tickets/optimizer.md`, `llm-wiki/archive/archived-tickets.md`,
  `planner/translator/scan_mapping/rowgroup_prune.rs`, `llm-wiki/tasks/tasks.md`: #16.
- `llm-wiki/tasks/optimizer-port-design.md`: the sf40 orders check moves to `order-on` in each
  sentence that gives it to every enabling task:
  - section 5.1, the "sf40 orders" row, its text and its "from" column;
  - section 5.4, "the sf40 orders check shows where, at each enabling";
  - section 9, "passes the bytes, coverage, parity and sf40 orders checks";
  - section 10, "the sf40 plans are made in the enabling tasks";
  - section 11, "the sf40 orders check at each enabling".
- `llm-wiki/tasks/order-on.md`: the outline takes the whole sf40 orders check (generator, files,
  digest and CI test) and the replacement of the node-line check.
- `llm-wiki/build-test.md`: these sentences, then the counts and the CI times:
  - "`RunReport.observed` counts held at zero, since no observer runs in the corpus";
  - "While every `opt` switch is off, each `opt` `.cpu.txt` and `.cost.txt` equals its written
    one";
  - "… all five modes green with every knob off";
  - "`opt` is the switches … all off until a task turns its rule on";
  - "No rule reads them yet; a device cell plans without them";
  - the "Identity" bullet.
- `llm-wiki/architecture.md`: the `rules=none` example; "No rule reads either yet"; and the
  sentence on observers in the corpus, as `filters` leaves it.
- `peacockdb-core/src/planner/mod.rs` ("No rule reads either yet", and its `dead_code` allow) and
  `test_support/corpus.rs` ("No observer runs in the corpus").
- `llm-wiki/tasks/filters-on-detail.md`: the comparison of the dark run's costs with stage F's,
  the causes of named differences, and the CI times.
- Component API: none.

## Constraints

- Only the `opt` variant turns `filters` on. Production, the CLI and `OptimizerKnobs::default()`
  keep every rule off.
- Every written golden, answer and benchmark tree stays byte for byte.
- The CPU makes the goldens. `gpu-tests` runs on the final commit by a dispatch of the pipeline.

## Verification bar

- The 45 opt goldens are made again. No written golden changes.
- The node-line, "At the most", floor, named-difference, bytes and coverage checks are green, each
  with its planted red case.
- Parity holds in every CPU opt cell. Each named difference still differs, with its cause in the
  detail file.
- The suites with the rule on are green.
- The detail file has the comparison of the dark run's costs with stage F's, and the CI times.
- The pipeline is green on the final commit, `gpu-tests` by a dispatch.
- #16 is archived, and the counts of `llm-wiki/tickets.md` are right.

## Glossary

- **dark run**, **fact**, **fact kind**, **figure line**, **named difference**, **node line**,
  **opt cell**, **opt goldens**, **stage F**: see "Words".

Solved under its constraints. The 45 opt goldens are made again, and no written golden, answer or
benchmark tree moved. All 650 priced opt costs equal stage F's, and both lists of named differences
are empty. The pipeline is green with `gpu-tests`. Departures, none of them a shortcut or bandaid:
- Two comments outside the scope changed, in `gpu_plan.fbs` and `scan.cpp`, because they cited #16.
- `planner/mod.rs` is in the scope and did not change: no rule reads `PlanStatistics` yet.
- The planning budget's counts move to `join-order`, and `order-on` checks them on sf40 plans.
- `gpu-tests` takes 49 minutes and not 30, because of `key_stats_cases`.
