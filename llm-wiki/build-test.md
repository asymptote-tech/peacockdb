# peacockdb build & test

Code and tests are authoritative; this page maps them.

## Test categories

**Grand total: 11714 test cases — Rust 9243, C++ 295, Python 2176.** The Python figure includes the 425 runs of the engine's own plans and the per-call model's check on the measured record, which only a manual dispatch runs. It also includes two sets run by hand: the external-embeddings sidecar recount and the 35 tests under `scripts/env/tests/` that need the images built. The header is the sum of the N columns of the two tables below, and the rows count cases: a target's own `--list` total is larger, because its registry test is counted once in Registry ↔ CSV rather than again in each tier it belongs to. Comparing a row against a target total is how this page gets mistakenly reported as drifting.

**Runs** — `dataset-matrix` = pipeline.yml's job with the generated dataset and the cuDF
matrix, both legs unless a step says one · `cost-report` = the cost-report job · `shad-gpu` =
CI GPU job, `--test-threads=1`, on nebius-gpu while shad-gpu is down (*Nebius host*); the sf40
benchmark cases run by hand on nebius-h100, through `run-gpu.sh … run bench` (the fused ones
through `run prototype_fused_benchmarks`), and the sf40 C++ pair
has no host while shad-gpu is down (its rows say so) · `manual` = no CI step runs it · `2gpu` =
manual, host with ≥2 GPUs (verda-gpu) · `validate-large` = validate-large.yml manual dispatch.
The first table says it once per block: cpu and ffi are dataset-matrix, gpu is shad-gpu. Everything
except the `shad-gpu` and `2gpu` rows also runs locally.

### Rust tests against the engine

Three blocks, one per build rung; a block's header sums its CI lines, one per binary. A test module declares
the lowest rung it needs and is named for it — `tests`, `ffi_tests`, `gpu_tests` — so the block a
row sits in is read off the module's declaration, not off what the test does. Inside a block, rows
are grouped by tier: crate integration external (a `--test` binary), crate integration internal
(`src/tests/`), component (`<component>/tests/`), subcomponent (`<component>/<sub>/tests/`), module
unit (`foo.rs` beside `foo/tests.rs`).

#### cpu — `--features rust-only`: no FFI, no device. 5502 cases: `--lib` 1800, `test_cpu_corpus` 3574, `test_estimate_parity` 38, `test_corpus_goldens` 82, `test_cost_model` 3, `cli` 5

*crate integration, external*

| Corpus, cpu | [test_cpu_corpus](../peacockdb-core/tests/test_cpu_corpus.rs), [sirius](../peacockdb-core/tests/test_cpu_corpus/sirius.rs) | 3573 |
|---|---|--:|

one `corpus_query!` line per query declaring its cpu and gpu modes, its THREE oracles —
DuckDB's, the cpu's, the device's — and whether its device run is schema-validated, expanded
to a case per (query, mode): planned, run on `CpuBackend` with its `RunReport.observed` counts
held at zero, since only an `opt` cell runs with an observer, validated, and the answer
checked against plain DataFusion at `target_partitions = 1` — except under
`data_fusion_disabled`, for a query DataFusion 45 answers wrong or refuses. Such a line checks no
answer against DataFusion, so it must compare its whole answer with DuckDB. `tpch/distinct-functions`
is the one: DataFusion refuses `stddev(DISTINCT)` and answers a grouped decimal `avg(DISTINCT)`
as the plain average, and `end_to_end.rs` holds it against a hand-lowered oracle as well. 211
lines, 210 of them running at the modes each is correct at — one of pbench's runs at the two tp1
modes only: `not-in-uncorrelated`, which tp4 refuses at plan time on
[#267](tickets/complete-coverage.md#t267). **1 line is out entirely**, the one `duckdb_none` line:
pbench's `in-is-null`, refused at plan time on [#250](tickets/joins.md#t250). 1047 cells,
each with its `opt` twin, 1047 more (*Opt cells*), plus twelve checks
that every declaration's oracles suit each other and every device cell has a cpu cell,
that the registry's `duckdb_oracle`, `cpu_oracle`, `gpu_oracle` and `schema_validation` columns
copy each line, that its `stored` column is what the three result goldens hold, in both
directions, and a fingerprint on the device's side wherever the line says `gpu: fingerprint`, that a hyphenated query resolves its authority and has its result section, that
an undetermined line's rows are compared only against committed files, that
`duckdb-result.txt`'s sections are the registry's rows in both directions, every
`data_fusion_disabled` line comparing its whole answer with DuckDB, and the order guard: a line
says `no_sort`, in its `duckdb(…)` and its `golden(…)`, exactly when its query's plan at one
partition ends in a sort (under any limit or projection) — a fingerprinted line, tpch q11
among them, and a `live_cpu` gpu oracle are exempt, and a `duckdb_none` line is held by its
golden half alone, unless our side has no plan; three cases pin the exemptions and the golden
half on its own

Then the DuckDB tier, 1251 of the count and the only independent oracle over the answers
([#235](archive/archived-tickets.md#t235)): one `duckdb_<ds>_<q>` case per line comparing
`mini.result.txt` with `duckdb-result.txt` by column position under the line's
`duckdb_oracle`, and one `duckdb_gpu_<ds>_<q>_<mode>` per enabled device cell doing the same
for `gpu-result.txt`. Today 76 lines are `duckdb(sort, exact)`, 84 `duckdb(no_sort, exact)` (two
of them with `date(…)`, pbench's `interval-mixed-units` and `interval-month-clamp`, and one with
`gpu: fingerprint`, tpcds q2), 11
`duckdb(sort, approx)`, 11 `duckdb(no_sort, approx)`, 3 `duckdb(no_sort, rel(1e-5, …))` (tpcds
q58, q61 and q66, #288's decimal division digits), 25 `duckdb_fingerprint` (the over-cap
sections) and 1 `duckdb_none` (one side does not answer). Three more cases: every facet of the
grammar is used by some line, every
enabled device cell has its `gpu-result.txt` section and no other, and the committed
`gpu-result.txt` carries cuDF 25.02's `cudf=` line — a dataset with no enabled device cell has
no file, and neither guard asks for one

Then the sf40 tier, 8 of the count. `every_sf40_device_answer_meets_duckdb` reads the H100's
`cases.csv` and holds each row's answer at sf40, `goldens/<ds>.sf40/gpu-result.txt` at
`tp1-single`, to `duckdb-result.txt` beside it, under the sf1 registry row's `duckdb_oracle`. The
cells' kinds are planned at sf1, so CI needs no sf40 data. An `ok` row must meet DuckDB. A `wrong`
row must still differ, so a mark that outlived its fix fails. A `skipped` row is not judged. A row
with no recorded answer, or whose DuckDB answer `failed:`, fails either way. A tree without its
`cases.csv` fails naming the file; with neither, the case reads nothing. Three cases pin the list
rule, a stale `wrong` mark, and an `ok` row with no answer. `every_sf40_sirius_status_meets_its_answer`
holds each timed row of every `<ds>.sf40/sirius.tsv` to its answer in `sirius-result.txt`, by the
same rules: `ok` meets DuckDB, `wrong` differs, and `unverified` has no DuckDB sf40 answer. Under
`UPDATE_CANONICAL=1` it sets those statuses and nothing else, so a row's note stays. A row with no
Sirius answer fails either way. Three cases pin a `wrong` mark on an answer that meets, a `wrong`
row's note kept by the rewrite, and a query DuckDB has no sf40 answer for

Then the order tier, 208 of the count: one `device_order_<ds>_<q>` case per line with a device
cell. It refuses the line if its answer depends on an order a device join does not keep. A hash
or nested-loop join on the device emits its rows in a different order each run. So a limit with
no sort between it and such a join, or a sorted cut between two tied rows that differ, would make
the cell flap. Read off DataFusion's plan at one partition; a sorted cut is re-run one row wider
to read the rows either side of it. A cross join keeps its order, and a keyless aggregate
answers one row, so neither is a hazard. Run once over every line DataFusion plans, all pass: 34 lines cut a
sorted answer over a join, 28 of them among the 157 lines that had a device cell then, and no cut falls on a
tie

| Registry ↔ CSV, cpu | [the_registry_matches_the_cpu_corpus_in_both_directions](../peacockdb-core/tests/test_cpu_corpus.rs) | 1 |
|---|---|--:|

the `cost-registry.csv` cpu column matches the cases the corpus expands to, both directions,
and the `opt` registrations match the written ones one for one, state included; one binary per
engine, since `inventory` collects per linked binary

| Corpus goldens, self-consistency | [test_corpus_goldens](../peacockdb-core/tests/test_corpus_goldens.rs), [benchmark](../peacockdb-core/tests/test_corpus_goldens/benchmark.rs), [benchmark_checks](../peacockdb-core/tests/test_corpus_goldens/benchmark_checks.rs), [benchmark_lists](../peacockdb-core/tests/test_corpus_goldens/benchmark_lists.rs), [benchmark_record](../peacockdb-core/tests/test_corpus_goldens/benchmark_record.rs), [benchmark_run](../peacockdb-core/tests/test_corpus_goldens/benchmark_run.rs), [opt_goldens](../peacockdb-core/tests/test_corpus_goldens/opt_goldens.rs) | 82 |
|---|---|--:|

the committed sections against their own arithmetic, with no dataset and no run: `consumed +
abandoned == emitted` at every node, lane counts against `lanes=N`, the loader's `batch_rows` a
prefix of its own lane's `partition_groups`, or of its `executed_groups` where the line has one, the root's `out_rows` against `.result.txt`, and the
tree the indentation draws. The golden is written by the run it will later check, so a file that
contradicts itself is the only witness to a renderer that is wrong. These checks, and the
`.cost.txt` against its `.cpu.txt` for the same queries and markers, read every variant's
`.cpu.txt`, not the written one alone, held by `the_checks_read_every_variants_cpu_golden`.
Three checks hold the `opt` files while `filters` is the one switch on, each with its planted red
cases. *Opt cells* gives them under "Node lines" and "Held to stage F". Each `*.fused.txt` section
passes `fused_problem`, its holds, cap, tree, runs and pipelining estimate against each other,
and a measured one must say `answers=match` (both H100 files, and two doctored cases). The benchmark tree gets the
same reading, through its one Rust reader, `parse_benchmark_section`, and each timed section through
`section_problem`: every `total_us` is the sum of the `time_us` beside it and `device_us` the sum
of the totals. Where a section carries them, `load_us` is the `GpuLoadParquet` totals,
`load_us + execute_us` is `device_us`, each node's `batch_rows` and `batch_bytes` have one shape,
and `peak_bytes` is at least every `batch_bytes` entry. Every timed section outside `h200/` must
carry the batches and the seven keys of the load, the peak, the cache and the prefill;
`h200/`'s own section under another device's name is refused, naming `batch_rows`. The committed
`h100-80gb-hbm3/` tree passes both checks, and a section that fails one is never committed, so
the H100's q3 section is also held as a literal: it passes both checks, and each is shown
refusing it with `load_us` or `execute_us` one off, `peak_bytes` one byte below its largest
batch, one `batch_bytes` entry gone, or `prefill_us` deleted. Every
committed tree reports a release build, every timed (query, mode) is enabled on a device in
`corpus_cases.inc`, and the case list is, byte for byte, what the registry's enabled device cells
for tpch and tpcds write. `testdata/benchmark-report.html` is, byte for byte, what the trees render
through that reader, and each fused file's table through `fused_report_tables`, and so is
`testdata/benchmarks.csv`; a page or CSV that is missing or stale fails, naming its first moved line and the command that rewrites it.
Every case the list declares has its section, timed or a failure's record, in every device's tree
that holds no `cases.csv`. A tree that holds one is held to its `ok` and `wrong` rows instead:
`h200/` is held to `h200/cases.csv`, the list it was measured from. Those rows must be main-list
cases, at modes the main list carries for them; `h200/` alone is exempt, measured from an older
list. Every device list parses. `duckdb-cpu128/`, DuckDB's results, is no device tree: no check
here lists it or holds it to the main list.
Every file lies at
`<device>/<dataset>.sf<sf>/<mode>.benchmark.txt` under its device's slug, its timed trailers ending
with the five provenance keys and a failure's record holding its status line and the five. Only
`h200/`, from before provenance, may have timed trailers without them. Over synthesized trees: its
sections under another device's name are refused, and are short of the list there; a tree with
its own list answers to its rows, a `skipped` row declaring no section; a list naming a query
the main list lacks, or a mode its line lacks, is refused naming it, though the tree holds the
section; a `duckdb-cpu128/` beside `h200/` is no device; a file short of
one declared section is named; a trailer naming another card than its directory is refused, and one
naming its own passes; a failure's record without the five is refused even under `h200/`. Over a
temp file, a run's write path: a case that panics is recorded on one line and the next case is
measured into the same file; a resumed run keeps the section this run's five measured, byte for
byte and without running the case, and runs again one measured under another cuDF, one that failed
and one never reached, and one under this run's five short of the batches or the load; a run
that does not resume measures a section with this run's five again;
the rows go in before the section, and rows the record refuses fail the case.
`PEACOCK_BENCH_RESUME` is unset, `0` or `1`, and anything else is refused. Before any case, a
missing dataset is refused, and a record another run wrote. The record, which lives in S3, is held
to its writer instead: a row that lost a cell is refused, a bare `calls` row names the seq it was
handed, and a record the harness's own writer produces carries `record_header()`'s preamble, read
as its readers read it. The enabled-on-a-device check and the section check compile the case
lists in, through the binary's own `corpus_query_benchmark!` and `corpus_query!`, and so do two
more: every schema-validation mask
entry is one of its own line's device modes, and a mask entry for a cell its line never runs is
refused as dead. The decoder is asked only about a mode a run reached, so an entry for a cell that
is off is never decoded and would arm itself when that cell is enabled

| Cost-model goldens | [cost_goldens_match_and_categories_hold_every_byte](../peacockdb-core/tests/test_cost_model.rs) | 3 |
|---|---|--:|

`.cost.txt` derivation from `.cpu.txt` × `cost_model.conf`

| The estimate's parity | [test_estimate_parity](../peacockdb-core/tests/test_estimate_parity.rs) | 38 |
|---|---|--:|

`optimizer::estimate` against the exec-model prototype's: every node line of stage F's
`<mode>.ordered.txt` at the five modes, tpch and tpcds (4,147 and 27,435), byte for byte, each
node's number of default marks against its `  default` lines (729 and 4,799), the sections the
reference skips as refused against the planner's refusals, and every OF section's
`guard … written=` against the written plan's C_out (240 and 410); the counts compared held to
those, and planted differences found. `F/differences.txt` is read as `reference.py` reads it. A
`Kind@<post-order>` line exempts that node's line and mark count alone, which must sit in a section
compared and still differ. Its `scan` and `answer` lines are another stage's and the answer's, and a
`cluster` line is refused. Each cluster's text is compared with stage F's `<mode>.ordered.txt` at
the five modes, byte for byte: 33 and 221 clusters, 111 and 841 relations. A planted difference in a
relation, a condition, an order and a verdict is found, and so are a missing and an extra cluster.
The reference is compiled in; the engine plans over the sf1 data, the committed exact
sidecar and the committed samples. Then the sweep: every tpch, tpcds and pbench plan at the five
modes, with and without the samples, estimates with every figure and width finite and not negative,
every NDV at most its rows, every NULL share in [0, 1] and its nodes placed in a post-order; and the
same rendering over the `.hll.json` sidecars, not judged, printing each node whose figures differ as
a row of `artifacts/estimator/hll-against-exact.tsv`. Over them each cluster's text is stage F's,
and the clusters compared are counted, 33 and 221 per mode. With the order alone at `tp1-single`
each section of stage O's `ordered.txt` is held to the engine's, tpch and tpcds. The cluster
blocks, the `guard` line, each node line and its default marks are compared. The `plan` block is
compared with the engine's plan text. The counts are 48 and 99 sections, 567 and 3,505 nodes, and
14 and 65 plan blocks. A planted difference in a verdict, an `asked` line, a guard, a mark or a
plan line is found. So is a missing plan block. Over the HyperLogLog sidecar each section that
stage O plans is planned and compared, 48 and 82. Its cluster blocks are stage O's, but for the
first `order` line of tpcds q17, q25 and q29. 78 s on one thread, 26 s on eight

| CLI | [analyze_asks_for_no_query_and_counts_the_committed_sidecar](../peacockdb/tests/cli.rs) | 5 |
|---|---|--:|

the binary as a user runs it, the `peacockdb` crate's own target: a query over its data
directory as before, and refused without one; `analyze <dir>`, asking for no query, writing
pbench's committed exact sidecar and samples byte for byte; `--asked` inserting a logged set into
the list and counting it, and refused without `--composites`

*crate integration, internal*

| End to end | [tests::end_to_end](../peacockdb-core/src/tests/end_to_end.rs), with `limits`, `dimensions`, `accounting`, `schema_validation`, `dag`, `prune` and `filters` beneath it | 58 |
|---|---|--:|

SQL in, rows out: 18 queries planned and run at all five modes against DataFusion on the same SQL.
Eleven of them also run at injected layouts no planner would emit. Every run ends with
`in_flight_bytes` at zero and holds equal to releases. Each query also runs at the five modes
with the filter in flight, and answers as its run with no observer. `q33_prunes_in_flight` holds
that one of them prunes. Twenty-four more cases no query list can carry: that DataFusion's partial
aggregate does not skip grouping here, that a relation DataFusion proved empty, planned alone,
answers one zero-row batch that no node emitted at every mode, the call and pull counts a limit
makes, the smallest budget a query fits in completing where the byte below it trips, and that boundary under a drained lane, the model compared against what the calls
measured, an answer under the wrong column names not being the same answer, the injected set
keeping the shapes only one query has, and a degenerate hash under a Right outer and under a
RightAnti answering like the oracle from the empty build lanes it leaves
([#175](archive/archived-tickets.md#t175)), and the schema validator as the driver's output
hook — `tpch/q6` at every mode passing under it, an index over the same tree with one
project's field retyped refused naming the field, and the same tree with a field declared
non-nullable over a column holding NULLs refused naming the nulls and their count
([#227](archive/archived-tickets.md#t227)); a scan's limit answering its count from one row group
at every mode, a limited subquery under an aggregate, and a limit stopping a scan whose mapping
offers every row group it has; and five on the DISTINCT lowering — a
`count(DISTINCT)` beside an `avg` and a `count`, a grouped `count` and `sum` DISTINCT beside
companions, a DISTINCT argument holding NULLs, an empty keyless input answering `0, 0`, and
`tpch/distinct-functions` against a hand-lowered oracle through `sql_answers_match_oracle`;
and two on an answer with no rows — an ordered query answering zero rows under its one column at
every mode, and the empty sort's and merge's own emissions read off the run, which the answer
cannot show; and an aggregate beside a full outer join over an input no row survives, and a count
over a scan no row group survives answering 0. Five cases (`prune`) prune a probe load at its join's
`BuildDone`: tpcds q13 and q85 at `tp1-single` and `tp4-single`, and q13 at `tp4-sized`. q85 at
`tp4-single` leaves two lanes empty, and q13 at `tp4-sized` leaves three. Each checks the report's
executed mapping, the load's batch rows, the bytes read and the answer. Eight run fused plans (`dag`), at tp1-single
and tp4-sized: two tpch roots over one shared lineitem, and three over a shared lineitem and a
shared orders, each root answering as its query alone; the three holding each shared batch
once; and TPC-DS q95 at tp1-single, its four `web_sales` loads one source, refused without
buffers and answering as q95 alone with its four. Two of the 58 are `#[ignore]`d against
[#182](tickets/memory.md#t182) — the budget boundary and the rebatcher's peak, both
properties that pricing a batch from the plan's schema took away — so 56 run. The first tier
where the planner, the recipes, the executors and both drivers run together rather than each
against a fixture of the last one's shape — so what it tests is the joins between them

| Harness helpers | [tests::compare](../peacockdb-core/src/tests/compare.rs), [tests::synthetic](../peacockdb-core/src/tests/synthetic.rs) | 23 |
|---|---|--:|

the synthetic batch and the comparator against themselves, with no engine: `synthetic(rows,
seed)` deterministic from its seed, null in every column but the id, dyadic in every float, legal at zero
rows; `assert_same` red on a differing value, a differing type, a differing row count, and a
slot one side left empty against a zero-row batch on the other — the failures the operator
harness rests on, each shown for the reason it names; and `same_within_welford`, the one
inexact comparison, red on a renamed and on a retyped column before it reads a value. The
key-stats batch has a NULL in every column but `id`, and its cut holds 45 values or fewer in each column

| Key summaries on the CPU | [tests::key_stats](../peacockdb-core/src/tests/key_stats.rs) | 17 |
|---|---|--:|

`KeyReader` on the CPU backend. Each column of the key-stats batch is read at one lane and at
four lanes, one of them empty. The batch is read as it is and cut to 45 values. The two wide
lists, a `UInt64` above `i64::MAX` and a `Decimal128(38, 4)` past `i64`, are checked. The
edges are 50 values, 51, 50 and a NULL, all NULL, one row and every lane empty. A column past
the batch is an `Err`. The build keys of the corpus queries of tpch and tpcds at sf1 are
counted at each of the five modes. The count reads the written plans and runs no query. The
counts per dataset and mode are those in `llm-wiki/artifacts/key-stats/builds.tsv`, and
`UPDATE_CANONICAL=1` writes them. An observer reads each build key once in two runs: tpcds q13
at `tp4-single` and tpch q5 at `tp4-sized`. A failed reading fails the run and names the join

| Loader ordinals | [tests::loader_ordinals](../peacockdb-core/src/tests/loader_ordinals.rs) | 3 |
|---|---|--:|

`LoaderOrdinals` over every written plan of tpch, tpcds and pbench. The loads are numbered in the
order the plan text prints them. So a `scan` fact names the load the plan's text names

| Pruned equals unpruned | [tests::filters](../peacockdb-core/src/tests/filters.rs) | 2 |
|---|---|--:|

the filter in flight over 28 SQL cases on crafted files of several row groups each, at
`tp1-single` and `tp4-single`. Each of the nine join types of the engine joins `fact` to `dim` in
one case. In 16 more, an inner join to `dim` sits over a lower join that reads `fact`. `fact`
is on the lower join's probe side at `Inner`, `Left`, `Right`, `Full`, `RightSemi` and
`RightAnti`. It is on the build side at `Inner`, `Left`, `Right`, `Full`, `LeftSemi`, `LeftAnti`
and `LeftMark`. A NULL-equal lower join is the inner join's build in one case and on its probe
side in another. Other cases have a NULL-equal candidate join, an empty build and a build with
NULL keys. Each case runs with the observer and without. The answers are equal, the facts agree
with the run's counts, and the cases expected to prune prune

*component*

| Plan rules, hand-built | [a_limit_over_several_lanes_names_the_node_that_fixes_it](../peacockdb-core/src/plan/tests/mod.rs) | 32 |
|---|---|--:|

one input per rule, each built to break the rule it is aimed at: a plan that violates one is
unreachable from SQL because translation inserts the fix, so a hand-built input is the only
thing that shows the guard going red

| Join declarations | [a_join_whose_sides_carry_different_lane_counts_is_refused](../peacockdb-core/src/plan/tests/joins.rs) | 25 |
|---|---|--:|

what each of the three join kinds requires of its inputs, and the distribution a join declares
about its own output — the claim nothing downstream re-checks; and which keys a semi join's
session takes distinct, which a conjunct reading both sides or neither takes away

| Aggregate state columns | [plan::tests::aggregate](../peacockdb-core/src/plan/tests/aggregate.rs) | 7 |
|---|---|--:|

which aggregator owns which state column and what the finalize project emits — read twice, by
the recipe writer and by the CPU backend, so one wrong answer here is wrong on both engines

| Layout injection mechanism | [plan::tests::layout_injection](../peacockdb-core/src/plan/tests/layout_injection.rs) | 4 |
|---|---|--:|

the rewrite against itself, with no dataset: a plan rebuilt from its own children is identical
in debug — the renderer prints neither a loader's survivors nor `can_be_null`, so the fields a
corpus plan never varies are the ones it cannot check — every field name a node's debug prints
takes two distinct values across the fixtures, and the selector's output is a cover rather than
a prefix

| Join wiring | [a_join_wired_both_ways_answers_the_same](../peacockdb-core/src/plan/tests/wiring.rs) | 18 |
|---|---|--:|

a join wired over hand-built sides, each against the tree it must make: co-partitioned sides keep
their lanes, sides hashed apart merge to one, a droppable side behind a scatter gains its `IS NOT
NULL` and a Left join's build or a set-semantics join's sides do not, a single-batch build is not
coalesced again, a residual and a projection pass through; a key, a residual column or a projection
past its table and a sink as a side refused. The joined schema for all nine types, with a projection
and without, a padded side's fields nullable. Every type but `LeftMark` wired both ways over the
same two relations, run on the CPU: the same schema, the same rows, the NULL-key filter on the same
relations; `LeftMark`'s swap refused. A cross join's sides on one lane, the build one batch. A given
schema naming a join's columns, and refused where a type differs

| Join unwiring | [every_layer_of_a_co_partitioned_join_over_two_shuffles_comes_off](../peacockdb-core/src/plan/tests/unwire.rs) | 9 |
|---|---|--:|

a join wired over hand-built sides taken apart again: each side as it was before the wiring, with
the shuffle it had. Sides hashed apart, and a merge on one side only. A merge or coalesce that no
wiring function makes again is kept. A query's own `IS NOT NULL` is kept, on a `Left` build and
where the predicate differs. A null-key filter is kept where the join merged that side. Also a
null-equal join with no filter, a shuffle's coalesce and merge over one batch per lane, and a
`LeftMark` join

| Remap of the loaders | [each_loader_is_mapped_again_at_its_own_target](../peacockdb-core/src/plan/tests/remap.rs) | 2 |
|---|---|--:|

over a tree built here: each loader mapped again at the target of its post-order position, a
`GpuEmpty` between two of them no loader, one with no survivor keeping its lane of nothing; a
count of targets one more or one less than the loaders refused

| Null analysis rules | [a_scalar_function_can_be_null_even_over_operands_that_cannot](../peacockdb-core/src/plan/tests/null_analysis.rs) | 12 |
|---|---|--:|

every rule in the can-this-column-be-NULL pass, on hand-built nodes — a source declares a
not-nullable column here, which no corpus fixture can

| Planner join capability | [planner::tests::join_capability](../peacockdb-core/src/planner/tests/join_capability.rs) | 14 |
|---|---|--:|

every hash join type crossed with a residual filter and every nested-loop type, each planning
with its probe streamed; the co-partitioning and lane rules; anti and mark joins planning over
NULL keys, and a padded side's NULL seen by #137's filter; and the session config's own
registration path declaring strings `Utf8`; writes its own parquet, so no dataset. Each plan over
the join fixture (`tests/join_fixture.rs`), here and in the rows below, is planned again with
`filters` on, and the two are equal

| Logical-plan nullability | [a_key_whose_row_groups_hold_no_null_is_not_nullable](../peacockdb-core/src/planner/tests/logical_nullability.rs) | 5 |
|---|---|--:|

whether a column of a DataFusion logical plan can hold a NULL, traced to the parquet footers —
what the `NOT IN` rewrite and #137's key filters ask before a physical plan exists. Against real
files, since every corpus column is declared nullable; the tpcds case is the only one whose column
really holds NULLs

| `NOT IN` as SQL means it | [correlated_not_in_answers_as_sql](../peacockdb-core/src/planner/tests/not_in.rs) | 17 |
|---|---|--:|

the `NOT IN` rewrite, over two in-memory tables whose columns the footer reader cannot reach, so
every operand counts as possibly-NULL and every form rewrites: the four scratch probe shapes, the
three negation-normal-form folds, the nested `NOT IN` inside an `EXISTS`, the uncorrelated count
that must not become `count(*)`, the tpch keys that hold no NULL and so plan untouched, and the
refusals this chain leaves — #250's off-spine `IN`, #247's seven DataFusion limits, and #267's
count over pbench's four-lane `sub` at tp4. Every expected row is DuckDB 1.5.4's over the same
tables

| A sort stays above a join | [without_the_barrier_each_line_shows_its_fault](../peacockdb-core/src/planner/tests/join_sort_barrier.rs) | 5 |
|---|---|--:|

the six pbench lines of [#322](archive/archived-tickets.md#t322) on DataFusion's optimized plan at
one and four partitions: without the session's barrier, the rows and the sort below a join that
DataFusion 45 gives; with it, no `SortExec` below a hash or nested-loop join, no identity projection
left, and the right row count. A `Right` hash join, which no line has, the same at both without
its rows going wrong. A subquery's own `ORDER BY … LIMIT` keeps its `fetch` below its
join. The upstream check, `datafusion_45_pushes_a_fetch_below_a_join_without_the_barrier`, goes red
once DataFusion stops pushing the `fetch`; the barrier goes only once the sort itself stays above
the join too, `sort-below-join` included

| A missing NULL count is unknown | [a_not_in_over_a_null_its_count_does_not_record_answers_no_rows](../peacockdb-core/src/planner/tests/missing_null_count.rs) | 8 |
|---|---|--:|

a parquet file written at test time (`test_support/missing_null_count.rs`), its footer rewritten
so each chunk has statistics and no NULL count; a test holds the footer to that. On the engine at
one and four lanes, a correlated `NOT IN` over a `k` holding NULLs answers no rows, and `k IS
NULL` answers every NULL row ([#323](archive/archived-tickets.md#t323)). `count(k)` skips the
NULLs, in DataFusion's answer at both and the engine's at one: the file statistics no longer fold
it into the row count, and a `bug_` test pins four lanes refusing the unfolded aggregate on
[#267](tickets/complete-coverage.md#t267). Three upstream checks over the file with the guards
off, one per reader: parquet's own statistics, plain `ParquetFormat::infer_stats` and the
`StatisticsConverter` DataFusion's pruning builds each read the missing count as zero. Each red
names the reader to re-examine, and the crafted-file answer tests decide

| #137's NULL-key filters | [an_inner_join_drops_null_keys_below_both_shuffles_where_the_data_holds_them](../peacockdb-core/src/planner/tests/null_key_filters.rs) | 7 |
|---|---|--:|

which side of a join drops its NULL keys before the shuffle, read off the plan text over real
footers — pbench's `f_k` holds 1,034 NULLs and `d_k` 50, where every tpch scan key holds none, so
the tpch case is what proves the footer reader is consulted at all. Three answers a query can show
(Inner both sides, Left its probe, Full neither), one lane showing that no shuffle means no filter,
and two over the hand-built fixture for what no corpus SQL reaches: the `null_equals_null` flag,
and whether the filter landed below the shuffle

| Planner join refusals | [planner::tests::join_refusals](../peacockdb-core/src/planner/tests/join_refusals.rs) | 12 |
|---|---|--:|

every shape the planner refuses, from the SQL that provokes it; each asserts its ticket is in
the message a user sees. Three are `bug_` tests rather than refusals the engine means to keep:
two DISTINCT arguments ([#144](tickets/complete-coverage.md#t144)), a `stddev` companion beside
a DISTINCT ([#261](tickets/complete-coverage.md#t261)), and one `Float32` argument that reaches
#144's refusal because `keeps_distinct` admits `Float64` from an integer and not from a
`Float32`, so widening that list turns the test red. Five once refused, each now run on the cpu against DataFusion's own
answer: a residual on Left, Right and Full joins and on the right-handed semi pair, anti and
mark joins over NULL keys, and a nested loop of each of seven types

| `IS NOT DISTINCT FROM` as a join key | [planner::tests::distinct_from_keys](../peacockdb-core/src/planner/tests/distinct_from_keys.rs) | 4 |
|---|---|--:|

a nested loop whose condition holds `IS NOT DISTINCT FROM` over one column of each side plans as
a hash join. That conjunct is its key, under `null_equals_null`; any other conjunct is its
residual. Full, Inner with the probe's column first, semi and anti each answer as DataFusion. Two
shapes stay as they were: with `=` beside it, DataFusion keys the join itself under the SQL
default; and `IS DISTINCT FROM`, or an expression operand, keeps the loop. Over the hand-built
fixture

| A scan of nothing | [planner::tests::empty_scan](../peacockdb-core/src/planner/tests/empty_scan.rs) | 2 |
|---|---|--:|

a scan no row group survives — every one pruned, or a file with none — plans one lane holding no
batch at every mode, and a scan with survivors maps as before ([#282](archive/archived-tickets.md#t282))

| Planning with the optimizer | [planner::tests::optimized](../peacockdb-core/src/planner/tests/optimized.rs) | 15 |
|---|---|--:|

`plan_optimized`'s door and its fallback: `probe_first` without `order` and `filters` an `Err`
naming both, `order` without statistics a fallback, every switch off the written tree with a log of
its header alone; an optimizer that errs, and one whose tree `validate` refuses, each logging
`fallback error=<variant>` and planning the written tree; and a tree it returns, planned. At
`tp4-sized` a stand-in returning tpch q21 with its first join's sides swapped: the tree planned
is that tree with its loaders mapped again at its own estimate's targets, at least one mapping
moved; and tpch `hash-join` swapped under a budget its own estimate refuses, the written tree
planned and the error logged. `order` with the exact sidecar over tpch q2: its two clusters
ordered, the `guard` and `budget` facts logged, and the ordered tree planned. Over tpch q3, whose
one cluster is kept, the tree `planner::plan` plans, at `tp1-single` and `tp4-sized`. The `asked`
facts of tpch q5, whose set walls its cluster, and of q7, and their reading back. With `order` on,
a seed the budget refuses is sized unrefused, and then refused with the budget's error. An ordered
tree that validation refuses keeps the order's facts, logs the fallback and plans the written
tree. A planted ordered tree runs where the budget refuses the written tree, the log saying
`refused plan=written`. So does one marked dearer, its `guard verdict=written` kept

| Re-wire at every join | [tpch_tp1_single](../peacockdb-core/src/planner/tests/rewire.rs) | 15 |
|---|---|--:|

every hash join of tpch, tpcds and pbench at the five modes taken apart and wired again: the same
tree by its debug text and its rendering. The layers taken off are counted against fixed figures
per bench and mode, and so are the clusters. Each relation's ordinal is the place of its first
load, held to the golden's load lines

| The remap against a second translation | [the_remap_is_the_second_translation_at_every_tp4_sized_query](../peacockdb-core/src/planner/tests/remap.rs) | 1 |
|---|---|--:|

every query of the three datasets at `tp4-sized`, planned through the remap of the loaders and
through the translator's own entry a second time at the same targets: the same tree as debug and
as text, the same memory model, and the same refusal where either refuses — 212 planned, 19
refused (48 and 0 tpch, 82 and 17 tpcds, 82 and 2 pbench)

| The cardinality estimate | [optimizer::estimate::tests](../peacockdb-core/src/optimizer/estimate/tests/mod.rs), [test_support::estimates::tests](../peacockdb-core/src/test_support/estimates/tests.rs) | 67 |
|---|---|--:|

The prototype's own cases ported with their values, over toy tables written and counted by
`analyze`: each selectivity rule on a column whose truth is known (an equality, a range, merged
bounds, an OR of equalities, NULLs, a column of one value, the defaults and an OR of four hundred
unknowns being one); a join on no key, the product of its sides with nothing asked; join cardinality
where the rule it replaced would miss (a dimension wider than the fact, a filter unrelated to it,
semi, anti and left joins, a filtered key table, a counted key set, a domain wider than both keys
for Left, LeftAnti and RightAnti); a scan of no column through a cross join and an empty relation; a
row's width per type, a type without one, a sink and C_out with its rounding, over a hash, a
nested-loop and a cross join; the default mark carried to every node above, counted once through two
children, cleared by a sampled `LIKE` at its share, NOT LIKE and the floor. Rule 3's four
resolutions and the 0.98 edge, the ask recorder's schema order, first-wins and its stop; the
lookup's NDV floor; a date's, a timestamp's within one day and a decimal(38)'s bounds, an all-NULL
group, a group without statistics and one of no rows without them, a scan of some row groups with
the whole table's figures kept whole and a scan of none, a footer without NULL counts; `whole` at a
half. What `Estimator::new` refuses, a shared source, a hold buffer and a footer cut short, and what
it estimates without: a column the sidecar has no NDV for, and every column of a table the catalog
refuses, lacking, its NDV its rows. The sweep's own check finds a width, rows, an NDV and a NULL
share out of range, and places a branching tree's nodes in post-order; two scratch directories of
one name are apart

| Optimizer | [optimizer::tests](../peacockdb-core/src/optimizer/tests/mod.rs) | 8 |
|---|---|--:|

every switch but `order` keeping the written tree with a header-only log; the log's header naming
the switches on in one order, `rules=none` with none; switches read by name, an unknown, empty or
repeated one refused; facts ordered by kind, then the scan's ordinal, then text, whatever order
they were made in; the reader reading back what the writer wrote, refusing a line the writer
could not have; and an `asked` line read back to its table and columns. `order` over a toy join:
a `cluster` fact and the tree kept; without statistics an error

| Join clusters | [optimizer::cluster::tests](../peacockdb-core/src/optimizer/cluster/tests/mod.rs) | 70 |
|---|---|--:|

the prototype's finder cases ported. The joins a cluster takes and the walls that stop it, and a
picking project lifted. The one-row cross joins, the relation names and the conflict edges. The
engine's own cases: the nine join types and the text. The `cluster` and `asked` facts read back,
and a name in a value written as a word. 64 relations found and 65 refused, and a null-key filter
under a merge read through. Rule R on toy statistics: each step's lack and the pin. The shapes over
the corpus queries: the clusters, relations and edges the prototype finds in each. The hash a
node above a cluster reads. Step 3 of rule R: an unknown set walls its cluster and is asked, and
counted sets ask nothing. A set at 0.99 of its rows is asked and ordered, and one at 0.97 is walled

| Join order | [optimizer::order::tests](../peacockdb-core/src/optimizer/order/tests/mod.rs) | 77 |
|---|---|--:|

the prototype's ordering and disassembly cases ported, over trees built in the test. Set estimates
and costs, orientation, one-row relations, the rounding, DPhyp's numbering and edge order. The
written order disassembling to the written tree, and residuals read in the order they read their
columns. Nested clusters, the refusals, four-lane wiring, NULL-equal joins, the null-key filter,
cross joins and the hash restored. The written order kept at the two one-row walls. The engine's
own: DPhyp's errors and budget, a cluster DPhyp cannot connect, and a non-inner cluster's one edge
per join. The asks of a set priced infinite, and batch counts and wiring at four lanes. A relation
hashed on its keys keeps its batches, and a join output does not. The guard, the planning bounds, no
fact on an error, and the facts read back. Two residuals on one join as one conjunction. A rebuilt
load's carried ordinal, and a load count short of its ordinals refused. The prototype's conflict
cases: every three-relation plan, 60 sampled four-relation plans, and 150 sampled three-relation
plans with residuals added. Each admitted order of a plan runs under one drawn orientation. The
shapes of section 8 over the corpus, each order DPhyp may pick run on the CPU, its answer the
written one's

| Table statistics | [stats::tests](../peacockdb-core/src/stats/tests/mod.rs), [recount](../peacockdb-core/src/stats/tests/recount.rs), [samples](../peacockdb-core/src/stats/tests/samples.rs) | 57 |
|---|---|--:|

`analyze` counting the three committed sf1 exact sidecars again from the data, byte for byte, and
the two estimated ones, each estimate within the measured bound of its exact count (2.1 %) and no
key under 0.98 of its rows; every committed sidecar opening against its data with nothing listed.
The value encoding — NaN payloads and -NaN one value, -0.0 as 0.0, NULLs no value, a string set
whose concatenations collide counted as two — exactly and estimated, and an estimate exact up to
65,536 values; the bounds on a unique and a dense key above that. Format 3's text, its mean length
at a half, and another format refused; a column the file's Arrow schema hints as a dictionary read
as its values. The catalog: a stale, missing or unlisted table listed with its neighbours answering,
the estimated sidecar read beside the data where no exact one is, each check at load on a crafted
file, a dictionary integer held to its range, NULL counts over the rows leaving no values, and a
check whose figure a chunk lacks not made. The footer reader: a truncated footer, a NaN bound,
decimals as INT32, INT64 and FIXED_LEN_BYTE_ARRAY, a group with no statistics, marked so, against
an all-NULL group, a struct leaf named like another column, the extent in i128 units, the cache's
counts, and a bound the footer does not mark exact read as no bound. The conversion reads a bound
as the declared type, in the key summary's units. It reads a decimal of the declared scale at any
precision. Another type, a NULL, or a type with no summary gives none. The composite lists read,
written and inserted into, and an asked set the data lacks leaving the list as it was. The
fingerprint text of `testdata/fixtures/fingerprint.parquet` against the committed one, which the
prototype's `test_stats.py` makes too. The samples: the three committed sf1 `.samples` files
written again from the data byte for byte and each opening beside its data; a table under 1,024
rows giving every row with each escape, one of no row its headings alone, a large one the row at
each 1,024th; a table the sampler cannot read leaving no file written; a missing or malformed file
failing the opening; a `LIKE`'s share, NOT LIKE's, the floor of 1/2,048, a column all NULL, and
the wildcards across a newline and a backslash

| Recipe patterns | [only_an_aggregate_init_calls_at_done_if_nothing_went_out_and_every_init_does](../peacockdb-core/src/planner/tests/recipe_patterns.rs) | 1 |
|---|---|--:|

across the corpus plans, `AtDoneIfNothingOut` belongs to every aggregate init and to nothing else

| Plan goldens, tp1-single | [tpch_tp1_single](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

1 lane, one batch per chunk — the mode every other is read against; plan tree + `--- recipes
---` + `--- memory ---` per query, one file per bench

| Plan goldens, tp1-rowgroup | [tpch_tp1_rowgroup](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

1 lane, one batch per row group: the finest the mapping expresses, and no budget

| Plan goldens, tp4-single | [tpch_tp4_single](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

4 lanes, one batch per chunk — the shuffle shapes with batching inert

| Plan goldens, tp4-rowgroup | [tpch_tp4_rowgroup](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

4 lanes at row-group granularity: lanes and many batches at once

| Plan goldens, tp4-sized | [tpch_tp4_sized](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

4 lanes, the estimator's target — **the only mode a budget tier moves**, recorded in-band

| pbench's plan shapes | [every_pbench_join_plans_as_its_spec_says](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 2 |
|---|---|--:|

the two claims pbench's data exists to make, read off `tp4-single.plans.txt`: every pbench join
plans as the shape its spec names, and the three ways a join collapses four lanes to one. A plan
golden records what the planner did; these two say what it was supposed to do, which is what makes
a pbench golden's diff readable by somebody who did not write the query

| Plan goldens, meta | [the_registry_matches_the_goldens_in_both_directions](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 3 |
|---|---|--:|

the registry and the goldens agree both ways; every mode has a golden and every golden a mode;
every refusal in a golden carries no host path. That each refusal names a ticket that exists is
cost-report's `every_refusal_names_a_ticket_that_exists`, since it reads the wiki

| Join projection names | [every_join_projection_in_a_golden_names_the_column_its_ordinal_selects](../peacockdb-core/src/planner/tests/join_projection_names.rs) | 1 |
|---|---|--:|

every `name@ordinal` in a join's projection, over the ten goldens, names the column the ordinal
selects from what that join type emits — rebuilt from the children's schemas, not from the
renderer — and every join type the corpus projects is among them

| Recipe plan structure | [every_published_seq_addresses_the_kind_its_recipe_claims](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 4 |
|---|---|--:|

the claims the payload golden cannot make: every published seq resolves to the kind its recipe
names, over every corpus query rather than only the payload subset; the payload set covers
every fb kind and call shape the fifteen goldens hold; the queries that cannot cross the wire are
declared; no plan approaches the verifier's depth cap ([#169](tickets/system-hardening.md#t169)); and the
index's post-order agrees with the numbering `attach_recipes` gave, over the corpus, since the
two are separate walks in separate files and [#134](archive/archived-tickets.md#t134) is the same pair one
boundary over

| Recipe payloads golden | [the_payload_golden_carries_what_each_call_hands_the_executor](../peacockdb-core/src/planner/tests/plan_goldens.rs) | 1 |
|---|---|--:|

the payload subset at tp4-rowgroup — chosen as a cover over every fb kind and call shape the
mode goldens hold, and asserted to be one — plus `nested-limits`, for `CudfScan.rows_only` — so the membership grows when the mapping does; pbench's `empty-side-left-join` is the one whose `GpuEmpty` holds its slot with a stub scan — with
every payload rendered and a sha256 over the bytes beside it

| Recipes per join type | [every_join_node_writes_one_cudf_join_leaf](../peacockdb-core/src/wire/tests.rs) | 37 |
|---|---|--:|

the kinds whose recipe is more than one call, the joins first: the one `CudfJoin` each join
node writes, per join type, and the session line it renders — build once, probe per batch,
finish at done; plus a leaf outside the
registry emitting the writer's stub and no recipe, which is how a hand-built node gets its
recipe with no plan, and an empty relation doing the same, so a plan of it alone has a root.
`chunk_bytes`: a budgeted mode's sixteenth capped at `JoinLimits.DefaultChunkBytes`, an
unbudgeted mode writing that default, the enum and the field default agreeing, and the plan text
printing only a value that is not the default; an interval literal printing as its three parts.
Three plan pbench SQL to the writer: a date plus an interval literal crosses, and one inside a
CASE operand or as `date_bin`'s argument is refused naming #249. A hold buffer crosses as
nothing: the same bytes and wire nodes as without it, and no recipe of its own. Several roots:
one buffer and one seq space, a shared source written once and read by each parent at one
offset, a buffered shared reader taking the source's own, the reader indexing it once, and one
root still written as `root` in the same bytes. The trivial kinds are not here — the plan goldens run them over every
corpus query

| Plan text | [every_column_reference_renders_name_at_ordinal](../peacockdb-core/src/plan_text/tests.rs) | 21 |
|---|---|--:|

the renderer against what the planner emits from real SQL. Every column reference prints name at
ordinal, and every node carrying a fetch prints it. A join prints its keys and projection by name,
a mark join's mark among them. A join whose schema renames its columns prints them by the columns
its projection selects. A null decimal prints as `NULL`, and a source prints its mapping verbatim.
A name that is not a token is backquoted, and no node name carries an exec suffix. A hold buffer
prints a line of its own. Over several roots: one root printing no
header, a shared node printed once and referenced as `@1` after, a buffered reader's buffer above
the reference, and the memory section drawn the same way

| One driver, two backends | [one_generic_driver_serves_two_backends_with_different_batch_types](../peacockdb-core/src/executor/tests.rs) | 2 |
|---|---|--:|

one source step written once over `Backend` and driven against two backends with different
batch types, so the trait's associated types are exercised the way both engines use them; and
a `CpuBatch`'s share holding the same Arrow buffers as the batch, column by column

*subcomponent*

| Filter in flight | [optimizer::filters::tests](../peacockdb-core/src/optimizer/filters/tests/mod.rs) | 49 |
|---|---|--:|

the candidate rule check by check. The join drops unmatched probe rows, and it is no NULL-equal,
nested-loop or cross join. The build is admitted. Both sides have one key type with a summary.
The probe key lifts to a load of more than one row group, at an ordered column. The lift through routing,
filters, projects and joins, stopped at a mark column, a limit and every other node. A group's
survival under a key summary: no bounds, a NULL bound, inexact bounds and NULL keys alone each
keep it. A second build reads the groups the first left. At a join with a candidate, the observer
answers with one call record per lane. At a join with none, it answers with no record. Its facts
agree with the run's counts, and a reader error fails the run

| Drivers over a mock backend | [executor::driver::tests](../peacockdb-core/src/executor/driver/tests/mod.rs) | 201 |
|---|---|--:|

flow, backpressure, limits and accounting, asserted on calls rather than rows — pull counts,
queue bounds, batch release, the trace, the output hook (called once per batch a node queues
as its own and not at a forwarder, a refusal failing the run at that node and lane with the
hook's words, and `None` leaving the report as `run` makes it): the schedule and the two holds, both limit lowerings by
the calls not made and a mid-plan limit judged by the rows it emitted, never its input, what
each node emitted and consumed (the two records the corpus goldens
read), the accountant through the drivers, a backend failure or a call refused before it runs
stopping the query with the accounting still reconciling, a satisfied limit excusing no root
that never ended, a limit satisfied before any step still letting the next capped root in, a
fused root answering its rows alone with their order pinned where it unions a shared source
with its own,
the execution golden's text with every number chosen by the
script — over several roots a shared node rendered once — every empty scatter lane dropped while a lane that owes its probe reaches `SetBuild` with no
batch, a zero-row build draining like none, and the mock against its own
script; then the measurement side: the ABI-call record indexed by the lanes a node is driven on,
holding the backend's calls and not the driver's own, a backend that names no seq leaving every
entry unmeasured, the timing tree rendered with what each node cost, its batch tokens the
execution golden's node for node, and its load every loader's total rather than the first one's,
a call without a region and
a region without a call each refused, a region the clock rounded to nothing still counted as
ran, and the recorded node index the post-order rather than the walk order; and a sink that
received nothing answering one zero-row batch under its input's columns, which no node emitted.
Then the hold buffer under a join's hold: the subtree below it running during the build, held
taking only what it is offered, emitting in arrival order once the hold lifts, one store per
lane at 4 lanes, unheld forwarding as if it were not there, its batches held in the accountant,
and a failed build with batches kept still reconciling. Then several roots over shared
sources: each root answering what it answers alone, a shared batch loaded, held and released
once and taken by every reader in order, the hook seeing it once, the two deadlock shapes
answering with buffers, an unbuffered hold refused by `run_roots` before any executor is built,
every reader of a four-lane source taking every lane, a root that received nothing answering
its own empty batch, a batch's bytes leaving at its last reader or after it, at a buffer
keeping a share, and a failure with a share queued still reconciling. A limit per root: a
satisfied root retiring its reader of a shared source the other root still reads in full,
`LIMIT 0` retiring it before any step, a retired reader giving back what it alone still wanted,
a source with every reader satisfied stopping, a buffer under a satisfied limit giving back its
store, and a buffer keeping its charge after a limit retired the other reader. The cap: a cap
of one running roots one at a time, a waiting root's buffer taking all of a shared source while
nothing queues, a satisfied root freeing its slot, every cap giving the same answers, an
uncapped schedule deterministic, and capped roots with joins accepted and answering as alone.
And `validate_dag` tied
to the driver over 500 random DAGs — several roots, shared sources, joins, buffers on random
edges, and no cap or one below the root count: every DAG it accepts finishes, reconciles and never queues more than a batch per lane;
every DAG the driver cannot finish it refused; every DAG with an accumulator below a waiting
root's buffer refused as `UncappedAccumulator`; and every other DAG with each unbuffered hold
buffered is accepted and finishes. And the build gate: no lane of a join sets its build until
every lane has its build. Its cases: builds that arrive at different steps, an executor as build
child, an empty build lane, an interleave and nested joins. And the observer. `BuildDone` comes
once per join before any `SetBuild`, with every lane's batch, a lane with none, and `StopPoint`.
It comes once even where a second delivery follows for the same join.
The observer's calls are numbered with the run's and kept per lane with the event's join; calls
for another lane count are refused. Its `Err` fails the run and names the join.
`join_regions` puts the regions of the observer's calls in a total apart from every node's.
Without an observer there is no event and every count is zero. A prune is partitioned again, cut
at `Sized`, made from two decisions of one build and from two builds, and left with no survivor.
The executed mapping shows in the report, the run text and the benchmark text. The refusals: not
a load, a shared load, outside the probe region, unmatched probe rows kept, NULL-equal keys, a
nested loop join, a cross join, a group outside the plan. A load lane that its mapping does not
have is refused

| CPU backend executors | [executor::cpu_backend::tests](../peacockdb-core/src/executor/cpu_backend/tests/mod.rs) | 91 |
|---|---|--:|

one hand-built node per executor, one hand-written expected result: the exec executors, the
accumulators over state batches written down rather than produced, the loader over parquet the
test writes, a read of no column answered as `__rowmarker__` — which relabels the reader's batch to the declared schema and refuses a column
the file holds in another type rather than casting it — the scatter, the join capability
matrix run per mode, what `executors_for` builds and reports holding, every
decomposition's init emitting exactly the state `PlanAgg::state_type` declares, an init
declaring a narrower decimal than it produces refused, a merge over a decimal sum
DataFusion widens still building, and an accumulating sort or merge over zero-row batches
answering one of zero rows where a lane that received nothing answers nothing. Then `declared_as` against its declaration: #227's NULL in a
column declared without one refused by name and count, the rule itself over the columns, and a
batch of another width refused for the width — at a differing count column *i* is not field
*i*'s column, so a violation read off that pairing would name a NULL the batch does not hold
there and hide the count that explains it. Then the join stream: one batch per call however DataFusion
chunks it, nothing per probe for the build-side semi family, a zero-row probe answered by a zero-row
batch, the nested-loop and cross projections, the cross join over a zero-row build, and a build
side with no rows — no batch or an empty one — joined as an empty table, `owes_nothing` only for
the types that owe no probe row. And `null_equals_null` for all nine types, a NULL key on each
side matching under `true` and nothing under `false`

| Executor contract, both engines | [executor::cpu_backend::tests::contract](../peacockdb-core/src/executor/cpu_backend/tests/contract.rs) | 1 |
|---|---|--:|

one table of input, calls and expected answer
([`executor_cases.rs`](../peacockdb-core/src/tests/executor_cases.rs)) run by the CPU backend
here and by the device in `gpu_backend::gpu_tests::contract`, because a table one side does not
read proves that side twice. Twelve rows: filter, project, the lane sorted with and without a
fetch, coalesce, a merge with and without its finalize, a merge over state whose keys carry a
grouping id, a two-key rollup whose id is DataFusion's in value and type, and the scatter at 4 lanes and at 64 — the lane each key lands in is a golden,
since co-partitioning is what every partitioned join rests on

| Translator, one rule at a time | [planner::translator::tests](../peacockdb-core/src/planner/translator/tests.rs) | 50 |
|---|---|--:|

one test per node kind, per expression kind and per planner rule, each from the smallest plan
that shows it — the corpus goldens are a regression net over whole plans and a different
question from whether a rule is right

| Schema annotations | [planner::translator::schema_tests](../peacockdb-core/src/planner/translator/schema_tests.rs) | 10 |
|---|---|--:|

what every node declares about its columns: the arrow types, and the annotations a merging or
finalizing node reads

| Fused plans at sf1 | [tpch_q3_q5_q10_fused_answer_as_alone](../peacockdb-core/src/prototypes/fuser/tests/end_to_end.rs), [fused_batches_answer_the_corpus_goldens_on_the_cpu](../peacockdb-core/src/prototypes/fuser/tests/end_to_end.rs), [a_capped_first10_answers_the_corpus_goldens_on_the_cpu](../peacockdb-core/src/prototypes/fuser/tests/end_to_end.rs) | 3 |
|---|---|--:|

query-fuser's prototype over real plans, about 16 s for the three: tpch q3, q5 and q10 planned
at tp1_single, fused, and run on the CPU backend once with every held reader re-read and once
with each buffered on its lowest edge, each root answering as its query alone; and the `first10`
batch of the H100 case list, tpch and tpcds at sf1, each answer meeting its `.result.txt`
section in the CPU tier's row order, uncapped and again under a cap of one root at a time

*module unit*

| Driver internals | [executor::driver::scheduler::tests](../peacockdb-core/src/executor/driver/scheduler/tests.rs) | 63 |
|---|---|--:|

the accountant's formula, cache and two checks on plain figures, and a charge released only by
its last holder; a reader queue's cursors — one reader a FIFO with no share, a non-last reader
taking a share, a retired last reader handing back the originals, a retired reader abandoning
every row it never took, a drain counting the readers left; the plan index's numbering,
readers, regions and per-lane slots, on a tree as before and over shared sources; the
scheduler's corners enumerated, holds over regions a second root reads into, a held hold
buffer still picked for intake and a limit still holding one, a satisfied consumer retiring its
reader and a source with none left satisfied in turn, none retired on a tree, a cap holding the
roots past it, admitting the next as a root finishes and stopping at a buffer, and then a
differential test against a naive rescan on randomized DAG shapes with buffers among them; the lane
state machine one call at a time with no tree around it

| Rollup's shuffle keys, and DISTINCT reaching decompose | [planner::translator::aggregate::tests](../peacockdb-core/src/planner/translator/aggregate/tests.rs) | 4 |
|---|---|--:|

a grouping-set aggregate's shuffle hashes the user keys and not the id, which is
[#189](archive/archived-tickets.md#t189): the subset rule, `hashKeys ⊆ group columns`, makes
hashing the id unnecessary. Plus `decompose` handed a distinct `AggregateFunctionExpr` directly: no SQL reaches it, since the classifier lowers or
refuses every DISTINCT it is shown, so this is the net under it for a shape it is not shown, which
would otherwise run as non-distinct on both engines where the cpu-vs-device comparison cannot see it

| Arrow to the wire enum | [wire::serialize::tests](../peacockdb-core/src/wire/serialize/tests.rs) | 3 |
|---|---|--:|

which fb `DataType` member each Arrow type maps to, over strings and one built buffer: every
timestamp unit crosses as its own member, zoned or naive, and the name a payload golden would
print is read back off the buffer. One `bug_`: a schema holding an `Interval` is refused at plan
time naming the column, since the wire's interval types a literal and never a column
([#249](tickets/complete-coverage.md#t249))

| The lane rule's own properties | [executor::cpu_backend::spark_partitioning::tests](../peacockdb-core/src/executor/cpu_backend/spark_partitioning/tests.rs) | 1 |
|---|---|--:|

which rows the rule puts together, with no device: every NaN shares a lane whatever its sign or
payload, and so do `0.0` and `-0.0`. comet hashes a float by its bits, so this is the
canonicalization and not comet's own rule — without it `NaN` and `-NaN` split at tp4 while the
device equates them at tp1. That the *kernel* follows the rule is the murmur gate's, on the
device rung; this is the half that needs no card

| Key summary functions | [executor::key_summary::tests](../peacockdb-core/src/executor/key_summary/tests.rs) | 16 |
|---|---|--:|

the functions over Arrow arrays that `KeySummary` is made from. The gate reads the integers,
the dates, the timestamps and `Decimal128`, and nothing else. Each type converts to its own
`i128`. An array of a type other than the declared one is an `Err`. The edges are 50 values,
51, 50 and a NULL, repeats, all NULL, one row and an empty array. The value under a NULL slot is
never read. The merge takes the widest range, the union of the lists and any NULL. Random
batches of every type, cut into lanes and merged in every order, give the reduction of the whole

| Aggregate state types | [plan::aggregates::tests](../peacockdb-core/src/plan/aggregates/tests.rs) | 10 |
|---|---|--:|

`state_type`'s table against the accumulators it was read off: each arm's DataFusion
accumulator over four rows produces the type the table declares, `Sum`'s decimal rule and its
refusal of a string, the walk over every decomposition that keeps `MergeM2` out of every state
slice, and the `avg` finalize's shape — the sum divided at its own scale, the quotient cast to
the declared output

| Declared precisions | [common::tests](../peacockdb-core/src/common/tests.rs) | 1 |
|---|---|--:|

what the export is told per column: a `Decimal128(p, _)` its `p`, every other column `0`

| Record steps | [test_support::record::tests](../peacockdb-core/src/test_support/record/tests.rs) | 5 |
|---|---|--:|

the record's reading of a plan: a row's `node_seq` names the steps its `recipes` line prints,
so the record and the plan golden agree on what a call is; every cell of a written row sits
under the column named for it, since `row()` is positional and the heading is not; and the
heading's `# run:` lines end with the five provenance keys, `device=` to `host=`, in order, a
variant's heading naming it and a written one's as before; and an append that stops partway
leaves the file as it was, so no cut-off row is continued

| Benchmark provenance | [test_support::provenance::tests](../peacockdb-core/src/test_support/provenance/tests.rs) | 4 |
|---|---|--:|

the directory a device's results go to, over `testdata/device_slugs.tsv`, the table
`scripts/calibration/record.py`'s copy is held to as well: `NVIDIA H100 80GB HBM3` is `h100-80gb-hbm3`, and no
name gives a slug with a `/` or a space, or one that slugs to something else. The runtime's
`1000 * major + 10 * minor` read as `12.8`. The driver's release out of
`/proc/driver/nvidia/version` in both module flavours' wording, nothing out of a text with no
module line, two, or one naming no release or two, and an unreadable file refused naming it

| Benchmark trailer | [test_support::benchmark_trailer::tests](../peacockdb-core/src/test_support/benchmark_trailer/tests.rs) | 3 |
|---|---|--:|

the `--- run ---` trailer a section ends with: its seventeen keys in order, the five provenance
keys last, each with the run's own value; `execute_us` is `device_us` less `load_us`; the
pinned cache's line as it prints, and the prefill's three numbers apart from `load_us`

| Benchmark tree reader | [test_support::benchmark_tree::tests](../peacockdb-core/src/test_support/benchmark_tree/tests.rs) | 7 |
|---|---|--:|

`parse_benchmark_section`, the tree's one reader: a timed section with every field, two loaders
under a join and the trailer's seventeen keys, reads its batches, its children and its load, execute and
peak, provenance last; an `h200/` section reads with no batches and no `load_us` or `peak_bytes`,
its load the loaders' totals; a tree with no loader loads `0`; a marker and a failed case's
record are not timed; a load's `executed_groups=` read beside its batches; an unknown key
beneath a node and a trailer key held twice are refused

| Run golden reader | [test_support::golden_text::tests](../peacockdb-core/src/test_support/golden_text/tests.rs) | 4 |
|---|---|--:|

`parse_run_section` reads a load's `executed_groups=` off its figure line, and a node without one
reads `None`; `nested_groups` reads three levels as lanes, then batches, then row groups;
`planned_node_lines` keeps a node line's fields but the two the run fixes, and no figure line

| Benchmark report page | [test_support::benchmark_report::tests](../peacockdb-core/src/test_support/benchmark_report/tests.rs) | 27 |
|---|---|--:|

the page over temp trees: a timed section's load, execute, device time and peak, the device time
linked to its
`== ` line; an `h200/`-shaped section's load derived, its Modes table without peak columns and
its all-unpinned loads named once above it; a load without the pinned cache, its `pinned_cache`
off or absent, marked `unpinned`, per cell where a table mixes the two; a failure's and a
marker's reason, and the device list's `skipped` note over both, standing in a Modes table's
device time; a `wrong` row's `wrong answer #NN`; h200 under Modes only, collapsed, without the queries it
has nothing for; a directory with no mode file is no table; rows in the main list's order, then
by name, a query without tp1_single in the Modes table only, modes in `MODES` order; text
escaped; the same page twice,
with no temp path in it; a later task's extra table under its heading; a file holding one query
twice refused, naming both lines; a temp tree's name taken once per process, so parallel tests
never share one; `section_href`'s line; a DuckDB tree a column of its own after the devices, last in each Modes
table too, its time linked to its line, a time not warm saying its verdict, `failed` and `—`,
and its version, threads, host and `SELECT 1` floor named in the intro, with what one time holds.
A `sirius.tsv` adds its group before DuckDB, a failed row showing its reason, a `wrong` row its note
as a device's does; the Sirius-to-DuckDB ratio line counts only rows `ok` on both sides; a dataset without the
file has dashes and no line, and no file anywhere no group. `benchmarks.csv` holds every result
in the page's order, takes the list's `skipped` over a failed section, and one status flip moves
the page, the ratio and the CSV together

| Benchmark report page, run | [test_support::benchmark_report::run_tests](../peacockdb-core/src/test_support/benchmark_report/run_tests.rs) | 12 |
|---|---|--:|

the run beside the device time and the wall: PeacockDB's `run (ms)` after its `device (ms)`,
linked as the device time is, an untimed cell across five; Sirius's group `run (ms)` then
`wall (ms)`, the `wrong` or `unverified` mark on the run, a failed or skipped row one cell across
both; the run ratio line over rows Sirius ran `ok` with a window and PeacockDB timed, not `wrong`,
with `run_us`, before the Sirius-to-DuckDB line; a section without `run_us` a `—` and out of the ratio; a
Sirius row without run times failing the page, naming its line; an `ok` or `unverified` row's
note, a rebuilt plan, on its run; each engine's times in their own CSV columns, `device_ms`,
`run_ms` and `wall_ms`; the Modes tables without a run; every time heading of the main table and
of a Modes table carrying a `title`, the unpinned load title where a Modes table's every load is
unpinned, and the page's rule marking a titled heading. The intro says
which of PeacockDB's times are device-side and what its run is; a `sirius.tsv` adds a paragraph
before DuckDB's: what Sirius's run and wall are, its config's three departures, the reads outside the pin and their
cost from tmpfs, and each file's commit, DuckDB, libcudf, driver and device

| DuckDB results reader | [test_support::duckdb_results::tests](../peacockdb-core/src/test_support/duckdb_results/tests.rs) | 9 |
|---|---|--:|

`parse_duckdb_results`, `duckdb.tsv`'s Rust reader (the query-batching generator's is held to the
same literal): the shared fixture to a literal, the values
`benchmarks/tests/test_duckdb_minimal.py` holds the script's output to; a working set it could not
size reads as none; a short row, an unknown status, a failed row with a time, an `ok` row without
one, a missing preamble, a column line out of order and a query listed twice refused, naming the line

| Sirius results reader | [test_support::sirius_results::tests](../peacockdb-core/src/test_support/sirius_results/tests.rs) | 24 |
|---|---|--:|

`sirius.tsv`'s reader and Rust writer, each the other's inverse: the shared fixture
`testdata/fixtures/sirius-results.tsv` read to a literal and written back, its run columns
included; a `wrong` and an `unverified` row keep their times. Refused, naming the line: a missing
preamble or one out of order, a wrong column line, eight fields, a query listed twice, an `ok`,
`wrong` or `unverified` row without a time or without its run times (both, or either of them), a
`failed` or `skipped` row with one or with a run time, a run count unlike the wall's, and an
unknown status. A timed row's status
comes from its answer's verdict; `failed` and `skipped` keep theirs; a timed row whose answer is
missing is refused, saying why

| Benchmark prefill | [test_support::benchmark_prefill::tests](../peacockdb-core/src/test_support/benchmark_prefill/tests.rs) | 5 |
|---|---|--:|

which cases one benchmark process runs, by libtest's rules over the macro's test names: a filter
matches part of a name, `--exact` makes filters and skips whole names, `--skip` drops a match,
`--test-threads 1` and `--test-threads=1` are no filter, and a case timed at no mode never
runs; `aggregate_groupby` plans `aggregate-groupby.sql`. A case fails when the cache filled,
fell back, reloaded or evicted during its rounds, naming each count; when the prefill did not
fit or could not read a file, with its sizes (`prefill: needs 60 > limit 49`), but not when the
cache is off; and when one of its files is outside the prefill, naming it

| Benchmark case timeout | [test_support::benchmark_section::tests](../peacockdb-core/src/test_support/benchmark_section/tests.rs) | 8 |
|---|---|--:|

`PEACOCK_BENCH_CASE_TIMEOUT_S`: whole seconds or unset, an empty value unset, `30m` and `0`
refused naming the variable. The record a timed-out case leaves is a failed case's, which the
tree's reader takes as no measurement. A case still running past its timeout has its section
written as that record, beside the file's other sections, before the watch ends the process;
a case that ends in time drops its watch, which writes nothing. A measured case's answer is
recorded before its section, while the file holds none, and a refused answer is the case's
failed section

| Device case lists | [test_support::device_cases::tests](../peacockdb-core/src/test_support/device_cases/tests.rs) | 24 |
|---|---|--:|

a device's `cases.csv`, through its one reader and writer: a list round-trips, and a note keeps
its commas. A skipped row names a reason and no mode. An `ok` or `wrong` row names its modes. A
`wrong` row's note is its `#NN` ticket, and an `ok` row has none. Refused, naming the line: a
wrong header, an unknown mode or status, a row short of six fields, and a case listed twice.
`testdata/fixtures/device-cases.csv` reads to a literal, the one `test_device_cases.py` asserts.
And the rows a tree makes of the main list's candidates (`device_lines`): a timed section is an
`ok` row; a query failed in every mode is `skipped` with the first reason; a mode failed beside a
timed one drops from the row; a mode whose file is absent, or which the line does not carry, is
not considered. A missing section is refused naming dataset, query and mode, a missing
`tp1_single` file too, except a later mode of a query failed at `tp1_single`. A `wrong` mark comes
back on its measured row; one on a skipped query, or on no candidate, is refused

| Golden merge | [test_support::corpus_golden::tests](../peacockdb-core/src/test_support/corpus_golden/tests.rs) | 12 |
|---|---|--:|

sixteen writers merging one golden file at once each keep their section: the lock is on the
directory, because the rename that publishes replaces the file's inode (#213). And the
mode-keyed merge `gpu-result.txt` takes: one cell replaced in an ordered file, and a section
dropped once the registry stops enabling its cell — what makes the coverage guard's advice to
regenerate true in both directions. Then the `cudf=` provenance line: written first, dropping
whatever another cuDF recorded rather than carrying it under this one's stamp; read back against
the path, both ways; refused where two such lines disagree; and the same rule at the writer, so a
26.02 cycle told to record the committed file fails before it writes. At sf40, where the registry
has no rows, a recorded answer keeps the others: the cells are read at sf1, the benchmark's; at sf1
a cell the registry leaves off still loses its section. A variant's files carry its name
(`tp1-single-mini.opt.cpu.txt`, `gpu-result.opt.txt`) and the written files keep theirs

| DuckDB oracle | [test_support::duckdb_oracle::tests](../peacockdb-core/src/test_support/duckdb_oracle/tests.rs) | 51 |
|---|---|--:|

the grammar parsed — each order and value, `rel` taking a column name with spaces, dots and
parentheses, a position refused, the old spellings refused — and what each spelling accepts:
under `sort` rows as a multiset by position whatever the names, under `no_sort` by the query's
sort keys, rows tied on every key meeting in either order and a run the cut can split held by its
keys and count; a float held to its relative tolerance and a decimal to one unit in
our last place; `rel` passing inside its tolerance, failing just outside it on a named column and
on an unnamed one at `approx`; `date` comparing DuckDB's timestamp by its date part, failing on
another day and pairing rows by the date under `sort`; a column name the header lacks, or holds
twice, failing by name; a fingerprinted section and the fingerprint oracle each refusing the
other, and `duckdb_none` refusing two sections that both exist. Then `gpu: fingerprint`: parsed
last and with `fingerprint` only, refused on the two bare oracles; a fingerprinted device section
compared under it and failing without it, a device section of rows failing under it, and the
cpu's fingerprinted section still refused on its line. At sf40, where no line is written, the
two sections compared by fingerprint when either holds one, the device's or DuckDB's, and as rows
when neither does, whatever the line declares. Plus the
`gpu-result.txt` coverage rule both ways, over a file handed in as text: a cell with no section
and a section no cell enables each failing, and an absent file passing where no cell is
enabled

| Result comparison | [test_support::result_text::tests](../peacockdb-core/src/test_support/result_text/tests.rs) | 9 |
|---|---|--:|

the two arms a corpus case compares its answer with, a `data_fusion_subset` line reaching
neither: the tolerant one, over parsed rows, accepting a float a reassociated sum would move and
failing past its tolerance, on a missing row, a duplicated one and one the oracle does not have;
the exact one, a digest, failing on the drift the tolerant one accepts; a NaN against a number a
difference under both; the panicking wrapper still naming its query; and a `no_sort` rendering
keeping the batches' row order

| Device answer comparison | [test_support::device_answer::tests](../peacockdb-core/src/test_support/device_answer/tests.rs) | 17 |
|---|---|--:|

the same for the device helper, ungated so it runs without a card: a wrong row and a missing one
failing under either golden oracle, a digit held to the tolerance under `approx_std`, a
NaN against a number a difference, `live_cpu` not being a section comparison at all, an unknown
spelling naming the accepted set, both axes decoded through `stringify!`'s spacing,
`golden(sort, …)` sorting a section written in engine order and `golden(no_sort, …)` failing on
two swapped rows and meeting rows tied on every key in another order, an empty `PCK_WRITE_GPU_RESULT` reading as "record nothing", and
cuDF's own `version_config.hpp` read as `25.02` — the minor padded to two digits, which is the
spelling every path in the tree uses rather than as a version suffix; and the same header read
as the release `25.02.02` a benchmark's `cudf=` names, the patch padded too. The class a query's
line declares: q39's `approx_std` the tolerance, an `exact` and a `live_cpu` line exact, a
hyphenated query found through `stem`, and a query with no line an `Err`. Every line of the corpus
is declared in the crate's test binary and decodes to a class

| Harness datasets | [test_support::tests](../peacockdb-core/src/test_support/tests.rs) | 4 |
|---|---|--:|

the three datasets the corpus knows, held to the tree: each has its data, its queries and its
goldens, the list is exactly three, and pbench is the one the small-table rule is off for — the
knob `small_table_bytes_for` sets, without which every pbench scan would plan as one lane and the
dataset would demonstrate nothing. Then pbench's data itself, read off the committed parquet:
`dim` carries a key column of every type `fact` does, name and arrow type both, so a regeneration
that drops one or writes a timestamp at the wrong unit goes red here rather than at the query
somebody writes a year later

| Source rewrite | [test_support::testdata::tests](../peacockdb-core/src/test_support/testdata/tests.rs) | 1 |
|---|---|--:|

the writes into the checkout, `rewrite_source_file` and `rewrite_artifact`. `UPDATE_CANONICAL`
uses them to rewrite a compiled-in list or artifact. The new text replaces the file whole, and
the staged `<file>.new` is gone after the rename. Nothing hands out a path into the checkout, so
no test can read source through it

| Corpus helper | [test_support::corpus::tests](../peacockdb-core/src/test_support/corpus/tests.rs) | 23 |
|---|---|--:|

the cpu helper shown failing, which is what keeps the corpus honest: a wrong row, a missing row,
a digit past the tolerance, a section another mode wrote, and under `no_sort` a section holding
the right rows in the wrong order; plus every `CpuOracle` and `GpuResultMode` variant being named
by some registry row, `data_fusion` decoded through `stringify!`'s spacing, and
`data_fusion(no_sort, …)` refused; and the line's one row order, a `duckdb_none` line's being its
golden's. A report whose observer counts are not zero is refused, naming the counts. The `opt` cell's checks: a dark run's switches read by name and refused when unknown,
empty or beside a regeneration, a log whose `rules=` line does not name them red, the bytes rule
taking 1.10 and refusing 1.11, an answer meeting the written section by the rule through a
fingerprint, an unordered `LIMIT` on a line declared sorted meeting with other rows of its
count, a planted dearer tree red under the bytes rule, and a run-time fact landing in the log
the run was handed at its place in the line order; a dark log with a `fallback` line red. One
answer is held to another by the class its line declares: q39's answer one place apart in the last
digit meets, and a millionth apart does not. A run of tpch q2 with the order alone names its loads
by the carried ordinals. Its `build`, `scan` and `fired` facts and its cost are stage O's. With
filters and the order on, its eight `build` facts carry their estimates and its filter fires. The
`dark` line names a pinned cluster by its `lacks` field

| Answer rule | [test_support::answer_rule::tests](../peacockdb-core/src/test_support/answer_rule/tests.rs) | 8 |
|---|---|--:|

the comparison #306 asked for: rows tied on every key meeting in either order, NULL keys tying, a
sort key outside the output compared in sequence, a cut inside a run of ties held by keys and
count, an unordered `LIMIT` declared sorted held by its count, tpcds q38's one row under
`fetch=100` as a multiset, and a float key on a stddev line inside its class

| Registry CSV split | [test_support::registry::tests](../peacockdb-core/src/test_support/registry/tests.rs) | 10 |
|---|---|--:|

a quoted registry cell holding commas, parentheses and doubled quotes reads as one field, the
same rule cost-report, `ticket_widget.py` and `duckdb_result.py` read the file by. Then the
`stored` column: a `skipped:` or `failed:` marker read as no section, each shape of cell from
the sides' formats, a side with no section left out of the one-word rule, a query with no
section refused, a wrong cell naming the side that differs, a line declaring `gpu: fingerprint`
whose cell stores no fingerprint on the device's side, and the column's spelling. And an `opt`
case held to its written twin one for one: a disabled or missing one red

| Order hazard | [test_support::order_hazard::tests](../peacockdb-core/src/test_support/order_hazard/tests.rs) | 21 |
|---|---|--:|

what the order tier refuses, over two four-row tables: a limit over a hash join, over an
aggregate over one, and over a cross join fed by one; a sorted cut inside a tie that holds rows
that differ, at the fetch and at the offset — the whole tie read, past the row after the cut,
and an offset read through a projection to a sort with no fetch. And what it lets through: a
limit over a cross join of scans, over no join, over a keyless aggregate; a cut between rows
that do not tie, or inside a tie of one row repeated; a tie over no join. Plus the order
guard's predicate: a plan ends in a sort through a projection, and through a limit an offset
keeps above the sort (a bare `LIMIT` folds into the sort's fetch), and a `GROUP BY` does not, and a line declaring `sort` over a sorted plan, or `no_sort` over an unsorted one, fails. And the
answer rule's reading of a plan: the sort keys mapped through a projection to output columns, a
key the output drops making it a sequence, and a limit with no sort below it an unordered one

| Sink divergence message | [executor::errors::tests](../peacockdb-core/src/executor/errors/tests.rs) | 3 |
|---|---|--:|

what the sink says when the device's schema is not the declared one: every diverging column
named with its index and both types, so a year and a narrow decimal read as two findings
rather than `try_new`'s first; nullability is never a clause, since `try_new` does not check it

| Parity with stage F | [test_support::stage_f::tests](../peacockdb-core/src/test_support/stage_f/tests.rs) | 13 |
|---|---|--:|

the `opt` cell's check against stage F's facts. A section gives a `build` and a `scan` fact per
line. A key named by an expression is one word, and stage O's estimate is kept. The engine's order
is not compared. A differing fact is red and names both texts. A listed difference skips its field
of its kind alone, and is red where the field is equal. A line outside the grammar of
`differences.txt` is red. `fired` is compared on stage F's first two fields. A missing,
twice-written or skipped section is red. pbench, which stage F has not run, fires nothing. The
compiled reference holds stage F's counts

| Parity with stage O | [test_support::stage_o::tests](../peacockdb-core/src/test_support/stage_o/tests.rs) | 3 |
|---|---|--:|

the check of a run with the order alone against stage O's survivors and costs at `tp1-single`. An
`estimated=` one off is red. So are a `reordered=` count that differs and a cost one byte off

| Pinned host cache, no FFI | [executor::pinned_cache::tests](../peacockdb-core/src/executor/pinned_cache/tests.rs) | 8 |
|---|---|--:|

`peacock.pinned_host_cache_bytes`: unset in a fresh session, `SET` read back, a non-number
refused naming the key; the cache's trailer value in its four forms, on one line; a prefill's
refusal as its two sizes; and the files a plan reads, from tpch sf1's q3 and q6 planned whole:
each file once over several roots, a load of no column skipped

| Schema validator null counts | [test_support::schema_validation::tests](../peacockdb-core/src/test_support/schema_validation/tests.rs) | 3 |
|---|---|--:|

a NULL in a column the node declares non-nullable, which neither validator saw before: the cpu
flavour hands the comparison real counts off the arrow batch, the device flavour says `Unread`
because nothing exports the device's counts yet — cuDF holds them, the schema message does not
carry them. Half of [#227](archive/archived-tickets.md#t227), which carries the two routes to the
other half

| Device schema projection | [test_support::device_schema::tests](../peacockdb-core/src/test_support/device_schema/tests.rs) | 16 |
|---|---|--:|

an arrow schema projected onto what cuDF stores — a `type_id` and a decimal's scale, cuDF's
own interop table for the types the wire admits, a type outside it a panic by name — and the
comparator over it: every diverging column in the sink's spelling, a renamed one and a width
mismatch each a finding, precision and nullability never one; the schema-only IPC stream
`peacock_handle_schema` answers, decoded with no device

| Schema validation, declared | [test_support::schema_validation::tests](../peacockdb-core/src/test_support/schema_validation/tests.rs) | 6 |
|---|---|--:|

the last `corpus_query!` argument decoded against the mode being run: the hook on at every
mode, off at every mode, and off at only the modes a `schema_validation_disabled(…)` mask
names — plus the three refusals that keep a mask honest, since a misspelled keyword, a mask on
the enabled form and a mask entry that is not one of the five would each read as a legal line
and run a cell unvalidated

| Forwarders and row ranges | [interleave_serves_lane_p_from_lane_p_of_every_child](../peacockdb-core/src/executor/forwarder/tests.rs) | 4 |
|---|---|--:|

which lanes a merge, a union and an interleave serve from which child; and the row-range clamp
over every line of `testdata/fixtures/row-range-clamp.txt`, the case table C++'s
`clamp_row_range` test reads too, so a drift between the two clamps fails the drifting side

| Expression round trip | [executor::cpu_backend::expr_physical::tests](../peacockdb-core/src/executor/cpu_backend/expr_physical/tests.rs) | 13 |
|---|---|--:|

DataFusion's expression, this engine's, and DataFusion's again must all read the same column
out of the same rows — asserted on the array each produces, not on shape

| Plan types | [plan::validate::tests](../peacockdb-core/src/plan/validate/tests.rs), [plan::layout::tests](../peacockdb-core/src/plan/layout/tests.rs), [plan::aggregate::tests](../peacockdb-core/src/plan/aggregate/tests.rs) | 60 |
|---|---|--:|

validation's shape rules — a plan ends in a crossing, every root is a sink and nothing reads
one, under one root or several, no root given twice, a shared node is checked once, a limit has a
real consumer, no node declares no column ([#63](archive/archived-tickets.md#t63)), no schema — an aggregate's intermediate included — literal, cast or function
names a view type the device cannot hold; a pass-through
node declares its input's column count and its fields;
layout canonical forms and equality; whether a hash survives a regrouping. Then holds over
several roots: an unbuffered reader of a shared source inside a join's hold refused by name, a
join reading one source on both sides refused at its probe edge, two roots whose builds wait on
each other's probe refused, each passing with a buffer on the edge, no tree ever needing one;
the wait-for graph's cycle finder and its message, a join waiting on the hold its build sits
in, `validate_dag` refusing what its parts refuse, and the fixture that buffers every refused
edge. Then the cap: a waiting root's unbuffered reader of a shared source refused naming the
first root that waits, a cap at or above the root count needing no buffer, a waiting root
never waiting on its own region nor a join on its own root's cap, and an accumulator below a
waiting root's buffer refused by name while stateless nodes there are accepted

| Scan partition | [plan::partition::tests](../peacockdb-core/src/plan/partition/tests.rs) | 15 |
|---|---|--:|

the lanes deal the survivors as the mapping says: contiguous chunks balanced by rows, lanes
left empty where there are fewer survivors, one batch per lane, per row group or packed to a
target with a group over it its own batch, no survivor an error, and one mapping pinned. The
batch shape after a prune has its own cases. `Off` and `PerRowGroup` partition the survivors
again over the planned lanes. `Sized` keeps each batch less its dropped groups and drops an
emptied one. A kept group outside the plan is not read. With no survivor, every lane is empty. A
kept group that is not a survivor is refused, and the refusal names the group

| Plan DAG walk | [plan::dag::tests](../peacockdb-core/src/plan/dag/tests.rs) | 10 |
|---|---|--:|

the walk over several roots: on every `every_kind()` fixture it numbers as the tree walk did,
pre-order, post-order, depth as height, regions as contiguous subtrees; a shared source is one
node with a reader per edge, the roots number in the order given, a shared node's height is
below its deepest reader, a region skips a node read from outside it, a join reading one source
on both sides holds nothing below its probe edge; a hold stops at a `GpuHoldBuffer` and a node
also read around the buffer is still held; only a `SharedSource` has a sharing key, and
`share_sources` makes equal loads one node

| Memory estimation | [planner::memory_estimation::tests](../peacockdb-core/src/planner/memory_estimation/tests.rs) | 19 |
|---|---|--:|

the model's rules from SQL over the minimal dataset: an accumulator ends the walk and what it
holds comes off the budget first, a batch is charged once per lane in force, a loader is priced
by the batches its mapping makes, amplification is the widest point on the path, a target lands
on the coarse grid, constants that cannot be less and exceed the budget are a plan-time
error, a join that answers at the finish — hash or nested loop — is charged its `matched` byte a
build row, a RightSemi its distinct build keys, an empty relation is no source the budget sizes,
and a hold buffer is charged everything its input emits while passing its batches on unchanged.
Over several roots: a shared source charged and given a share once, left at one batch per lane
when a buffered reader keeps the rest, amplified by its widest reader, and two roots' accumulators
summing to what each charges alone

| Translator expressions and scan metadata | [planner::translator::expr::tests](../peacockdb-core/src/planner/translator/expr/tests.rs), [scan_mapping::parquet_meta::tests](../peacockdb-core/src/planner/translator/scan_mapping/parquet_meta/tests.rs) | 23 |
|---|---|--:|

a column keeps its ordinal and name, a literal DataFusion's scalar, a binary op its declared
type, the four unaries one for one; from parquet metadata, rows, bytes and compressed bytes are
the surviving row groups' own totals over the projected columns, a scan over several files is refused, and a declared
schema that renames or reorders a column the scan reads is refused naming the ordinal and both
names

| The joined schema against DataFusion's | [planner::translator::nodes::tests](../peacockdb-core/src/planner/translator/nodes/tests.rs) | 4 |
|---|---|--:|

the schema the wiring derives for a hash join held to the one DataFusion declared, field by
field: an equal one accepted; one field's nullability, name or type otherwise, or a field
missing, refuses the join

| Expression text | [plan_text::expr_text::tests](../peacockdb-core/src/plan_text/expr_text/tests.rs) | 4 |
|---|---|--:|

an interval prints the parts that are not zero, a decimal as a value and a null one as `NULL`,
every form readably

| Fused batch lists | [prototypes::fuser::lists::tests](../peacockdb-core/src/prototypes/fuser/lists/tests.rs) | 8 |
|---|---|--:|

which queries a fused batch holds: a case list's `ok` and `wrong` rows at tp1_single in file
order, tpch's q1-q22 only; a missing list or an empty set panics naming it; each batch size a
prefix, `first3` always, a larger one marked as the same set as `all` once the list is no longer

| Fused format and benchmark rules | [prototypes::fuser::section::tests](../peacockdb-core/src/prototypes/fuser/section/tests.rs), [prototypes::fuser::benchmark::tests](../peacockdb-core/src/prototypes/fuser/benchmark/tests.rs) | 21 |
|---|---|--:|

a `.fused.txt` section read back, measured and out of memory, its shared tree nodes once and
its `@k` references as edges, a load's `executed_groups=` read, a marker untimed and a key held twice refused; a section rendered
from a fused plan reads back as written; an out-of-memory error is recognised by its text; the
fused file and record lie where the device tree's do; a rerun batch's record written whole, a
captured run's never into it, and its rows named as the batch's case range names it;
a fused batch's files are its queries' union; each load's `CudfScan` seq, `loads.tsv`'s key; a
batch the list does not exceed declared a marker; a resumed run keeping a section only under its
own provenance, an out-of-memory one by its five keys; the second-smallest run; a batch's sf40
baseline its queries' sections in batch order, a missing one panicking naming it, and every
batched query of both lists holding a baseline section and `loads.tsv` rows

| Fused batches on the report page | [prototypes::fuser::report::tests](../peacockdb-core/src/prototypes/fuser/report/tests.rs) | 8 |
|---|---|--:|

a table per fused file, by device, dataset and sf; a measured batch's load, execute and peak in
the page's units, its batch linked to its section's line; an out-of-memory batch showing its cap;
a marker `same set as all`, a failed batch its reason; DuckDB's warm times summed over the batch,
none where a query failed; no fused file, no table

| Fused batch baseline | [prototypes::fuser::baseline::tests](../peacockdb-core/src/prototypes/fuser/baseline/tests.rs) | 5 |
|---|---|--:|

a `.benchmark.txt` section read per node in pre-order, `batch_rows` and `batch_bytes` summed
over lanes and batches, the trailer's load, execute and peak; a section without one panics
naming it, and a baseline of another plan is refused naming the query and the node

| Hold rule and concurrency cap | [prototypes::fuser::holds::tests](../peacockdb-core/src/prototypes/fuser/holds/tests.rs), [prototypes::fuser::cap::tests](../peacockdb-core/src/prototypes/fuser/cap/tests.rs), [prototypes::fuser::loads::tests](../peacockdb-core/src/prototypes/fuser/loads/tests.rs) | 30 |
|---|---|--:|

the fuser's memory rules on chosen numbers and hand-built fused plans: a buffer goes on the
smallest allowed recorded edge, the lower on a tie, never above a join that grew the rows, and
charges the builds of the joins it runs early, a build an earlier buffer holds priced as what
it buffers; within the budget it is chosen where it fits the
headroom, over it where it keeps less than the re-read adds to its root, and a re-read
otherwise, the ledger charging the plan as it stands at each decision, so a cap hold fits in
what a group a re-read dissolved freed; a re-read's bytes
are its own load's; `loads.tsv` read back by case, a
missing row a panic; the cap admits the largest roots that fit, shared loads and buffers
charged whatever it is, a root its peak less its shared loads; settling a batch buffers or
re-reads every root the cap makes wait, never above a waiting root's state, a join's buffer
placed above state in a root that comes to wait taken out and decided again, and validates

| Merge hint | [prototypes::fuser::merge::tests](../peacockdb-core/src/prototypes/fuser/merge/tests.rs) | 6 |
|---|---|--:|

identical subtrees above a shared source across queries: two equal filters are one entry saving
the cheaper copy, a different predicate is none, only the largest identical subtree is an entry,
a nested group of fewer members counts once in the batch's total, a buffer splits no group,
and a query repeating a subtree with itself is none

| Pipeline hint | [prototypes::fuser::pipeline::tests](../peacockdb-core/src/prototypes/fuser/pipeline/tests.rs) | 6 |
|---|---|--:|

the schedule of one loader beside one executor: the cheapest root loads first, a shared source
loads once, a root waits for every source and for the executor; its inputs off a fused plan
take a shared source's largest member load, and count a re-read as a source of its own

| The fuser | [prototypes::fuser::fuse::tests](../peacockdb-core/src/prototypes/fuser/fuse/tests.rs) | 17 |
|---|---|--:|

query-fuser's sharing rules over hand-built plans on real sf1 files: two scans of one file read
one load of the union of their columns and row groups, each consumer through a column-ref
project or the source itself; a limit-cut scan, a scan whose columns would gain NULLs and a
rows-only scan beside column scans stay unshared, each with its reason; a held reader is re-read
or buffered on the edge the chooser names, each named once; a group a re-read leaves loads only
what its remaining readers read, and one left with a single reader reads its own load; origins
map every fused node back, sized batching is refused, a root waiting on the cap is resolved, a
chooser buffering a waiting reader above state is refused naming it, and the fused roots answer
as each plan alone

| Expression writer | [wire::expr_writer::tests](../peacockdb-core/src/wire/expr_writer/tests.rs) | 21 |
|---|---|--:|

every variant, every operator, and the literals the corpus actually produces — a wrong scalar
is invisible in plan text and wrong on a device. Each of DataFusion's three interval literals
crosses as months, days and nanoseconds, a NULL one as a typed null, and an interval anywhere but
a date or naive timestamp ± it is refused naming #249

#### ffi — default features: FFI linked, no device. 9 cases: `--lib -- ffi_tests::` 5, `peacockdb-ffi --test test_ffi` 4

*crate integration, external*

| FFI smoke | [test_executor_lifecycle](../peacockdb-ffi/tests/test_ffi.rs) | 4 |
|---|---|--:|

the crate links; executor lifecycle; `install_rmm_pool` refuses a zero request; with no device the
pinned host cache is `NO_DEVICE` at capacity 0 whatever is set, a prefill answers `OFF`, and a
null output is refused

*component*

| GpuBatch surface | [executor::ffi_tests](../peacockdb-core/src/executor/ffi_tests/mod.rs) | 4 |
|---|---|--:|

what the batch reports, that `consume` hands the handle over without releasing it, and that an
NVTX range name with an interior NUL is refused before the C side sees it. Needs no device: the
release is null-guarded on the executor

*module unit*

| Pinned host cache wrappers | [executor::pinned_cache::ffi_tests](../peacockdb-core/src/executor/pinned_cache/ffi_tests.rs) | 1 |
|---|---|--:|

the Rust side of the same no-device answer: `NoDevice`, `off no-device`, a session's option
reaching the C side as `Session` and pinning nothing, a prefill `Err(Off)`

#### gpu — `--features gpu`: shad-gpu only, but for one by-hand target. 3565 cases: `--lib -- gpu_tests::` 820, `test_gpu_corpus` 2077, `peacock_gpu_benchmarks` 659, `test_node_timing` 1, `prototype_fused_benchmarks` 8

*crate integration, external*

| Corpus, device | [test_gpu_corpus](../peacockdb-core/tests/test_gpu_corpus.rs) | 2076 |
|---|---|--:|

the same `corpus_query!` lines read from the other side: each enabled (query, mode) runs on a
device with every batch held to its node's declared schema through the driver's output hook
(the line's `schema_validation_enabled`, which every enabled cell now carries),
and asserts,
read-only, against the section the cpu authored — plan shape, `in_rows`, the per-batch lists
and the bytes — plus the result where `gpu_oracle` names a golden.
1037 cells today, each with its `opt` twin, which holds its answer to the written section by the
answer rule on every golden line (a `live_cpu` line to a cpu run of the same variant), its render to `.opt.cpu.txt` and its decision log to `.opt.decisions.txt`
(*Opt cells*). From tpch, 240: every line at every mode. From tpcds, 410: every line wherever it runs on the cpu.
`q78` compares within 1e-11 relative, since a
float `round(x, 2)` on the device is one ulp from DataFusion's in some cells
([#60](archive/archived-tickets.md#t60), won't fix). `q2` does too, and those cells push its
recording over the cap, so its DuckDB check on the device's side is `gpu: fingerprint`. tpcds is where #137's NULL-key filters run on
a device, at every tp4 cell. From pbench, 387: every line wherever it runs on the cpu, but for
two. `like-column-pattern` is off on [#246](tickets/joins.md#t246), a `LIKE` whose pattern is a
column, and `timestamp-s-key-group` on [#264](tickets/complete-coverage.md#t264), a cast group key.
pbench is where the device meets NULL
join keys on both sides, an empty build lane under Right, Full and RightAnti, every join type
with a residual, every nested-loop type, and `NOT IN` after the rewrite. Its five `sort-desc-*`
queries and `sort-mixed-keys` sort a nullable key descending, nulls at either end, through the
merge at tp4. `sort-below-join` and the five `topk-*` lines sort over a join's output, a sort
DataFusion 45 would push below the
join ([#322](archive/archived-tickets.md#t322)). The last two cases: a device run under a
regeneration writes no golden, and an `opt` device run under `PCK_WRITE_GPU_RESULT=1` writes no
answer file

| Registry ↔ CSV, device | [the_registry_matches_the_gpu_corpus_in_both_directions](../peacockdb-core/tests/test_gpu_corpus.rs) | 1 |
|---|---|--:|

the gpu column of the registry, the other half of the pair, with its `opt` twins

| Corpus benchmark harness | [peacock_gpu_benchmarks](../peacockdb-core/tests/peacock_gpu_benchmarks.rs) | 659 |
|---|---|--:|

the nine assertions the harness makes about its own output and its run. They run on every
`gpu-tests` job under `--skip bench_`: a mode's results go to one file per (device, dataset, mode), sections ordered
numerically, a filtered run keeping the sections it did not produce, every declared mode naming
the queries its file will hold, the record written only when `PEACOCK_RECORD_PATH` names it and
checked against what the plan declares before a row lands, an append under a different `# run:`
heading refused, and `PEACOCK_BENCHMARK_CAPTURE` naming neither pass refused. The ninth reads this
run's provenance the way a `bench_` case does. The device slugs to a clean directory name, the
driver is a release, CUDA is 11.0 or later, cuDF is the release the binary was built against, and
the host is named. The 650
`bench_` cases — the case list in `tests/common/corpus_benchmark_cases.inc`, written from the
registry — are the sf40 measurement itself and run only under `--run-benchmarks` (*Corpus
benchmarks*, below)

| Fused batches, by hand | [prototype_fused_benchmarks](../peacockdb-core/tests/prototype_fused_benchmarks.rs) | 8 |
|---|---|--:|

query-fuser's eight `bench_fused_<ds>_sf40_<batch>_tp1_single` runs, sf40 on the H100 only:
no CI step and no shad-gpu list runs them, which the CI wiring guard checks (*Fused batches*,
below)

| GPU timing method | [events_are_free_and_land_where_they_claim](../peacockdb-core/tests/test_node_timing.rs) | 1 |
|---|---|--:|

the instrument's structural test, one sf1 query at one mode: `Off` records nothing, `Events`
records one region per recorded call and partition, Σ `device_us` is above zero and at most
the wall, and both modes make the same calls. No percentage ceiling on the instrument's cost —
a bound loose enough never to flake on a shared host proves nothing — so the effect is reported
from the sf40 run instead

*crate integration, internal*

| Operator harness | [an_unload_hands_the_whole_batch_over_on_both_backends](../peacockdb-core/src/tests/gpu_tests/harness_cases.rs), [a_descending_key_with_nulls_last_agrees](../peacockdb-core/src/tests/gpu_tests/exec_cases.rs), [every_kind_has_a_case_or_is_a_forwarder](../peacockdb-core/src/tests/gpu_tests/coverage.rs) | 476 |
|---|---|--:|

one hand-built node over stub leaves, a script of synthetic batches, both backends through
`executors_for`, the outputs compared slot by slot and exactly — schema included, so a type the
device changes is red here rather than at a query's root. The upload round trip, `GpuUnload`
— including the sink naming a column whose exported type is not the declared one — and
`GpuLimit` proved the harness on the operators whose recipe carries no seq; then every
seq-bearing operator — the exec three, both aggregates, the three accumulators, the scatter,
nine hash-join types with and without a residual, cross, a nested loop of every type, the
scan, and the empty relation, alone and planned whole under a join through the driver on both
engines — each case green or a `bug_` case
asserting the wrong answer or the refusal with its ticket above it, every empty shape its own
case. Then the joins along the dimensions the corpus varies: a crossing projection on every
type; composite, `Int64`, `Utf8` and `Date32` keys under three answer shapes, the composite's
null second key answered as SQL's; every `key_types` column as an Inner and a LeftSemi key,
the floats without their -0.0 and NaN rows (#243's pin owns those); a `Date32` plus an interval
literal in a keyed residual and in a keyless condition the session hoists;
the residual with a projection, under `null_equals_null`, on a string and on a decimal; and
the nested loop's cross-then-mask path. Every join shape pbench shows has a node-level case,
and a guard reads pbench's plan golden and names a join query without one. Among them: NULL
keys on both sides of a Left and a Full join under both null rules, counted by hand; a semi
join over repeated keys answering each build row once; a NULL preserved-side condition, kept
by an anti join and marked `false`; `IS NULL` residuals on one side; a lane with no probe batch
for every type; a predicate-free outer nested loop over rows and over an empty side; and the
pairs chunked to one probe row a call on each path that chunks. The cross join's emitted order
is compared as emitted, since `tpch/nested-limits` keeps rows of it by position. `IS [NOT] DISTINCT FROM` has its four arms (both NULL,
one NULL either way, equal, unequal) on each evaluator. It is a nested loop's condition on either
path too, and pbench's `indf-full-join` runs whole at every mode as its null-equal hash join. Each
whole plan (`indf-full-join`, and `empty-side-left-join` for the empty relation) also runs with
`filters` on, on both engines, and answers as without. String keys are `Utf8`; the join cases declare
no view type. Then the aggregates,
expressions and sorted merges along the same dimensions. Group keys on dates, `Int64`, strings
and pairs, each carried through the merge; `count(*)` and expression arguments; every merge
arm with rows; the global Welford init, merge and dispersion finalize; the Welford state over
all-NULL groups, a NaN and lanes that disagree; a keyless Welford beside other
aggregates, with rows and over nothing; the project expressions,
casts and functions the corpus uses; sorts and merges on descending, nullable and composite
keys, and the merge at four lanes. The group keys are `Utf8` too; the aggregate cases declare no
view type. A guard reads the kind each case declares and names every kind with none, the three
forwarders excluded

| Operator harness, what the device holds | [a_divide_over_a_decimal_declares_the_scale_6_the_device_holds](../peacockdb-core/src/tests/gpu_tests/exec_schema_cases.rs), [stddev_holds_its_three_declared_state_names](../peacockdb-core/src/tests/gpu_tests/aggregate_schema_cases.rs) | 171 |
|---|---|--:|

the same nodes on the device alone, every output handle read where it sits through
`peacock_handle_schema` and held to the node's declared schema under cuDF's projection — a
`type_id` and a decimal's scale, never a precision — so a type the device changes is red at
the node rather than at the export, and an intermediate's type is read without moving a row.
One `<family>_schema_cases.rs` beside each family: the reader against the uploader and the
mid-plan limit; a scan of each fixture column type; a filter with and without its projection;
arithmetic on each numeric type, the divide's declared scale, each cast the corpus emits, the
union's two branch casts, each scalar function the dispatch admits, CASE, LIKE and the unary
forms; a sort; the three accumulators; the scatter on each key type; all nine hash-join types,
with and without a crossing projection, Left and Full also through a finish that pads build rows
no probe matched, and Inner, Right and LeftAnti on each key type; the cross join, and the nested
loop of every type, each with and without a projection; and each aggregate's init, the merges,
and the sum, avg, stddev and var finalizes, grouped on each key type and global

| Fused plans on a device | [tests::gpu_tests::dag_cases](../peacockdb-core/src/tests/gpu_tests/dag_cases.rs) | 5 |
|---|---|--:|

`end_to_end::dag`'s fused plans on the device. Each query runs alone in its own session, then
all of them as one plan in one session (`Session::open_roots`), and each root's answer equals its
query's alone, sorted. Two tpch roots over one shared lineitem and three over two shared sources,
at tp1-single and tp4-sized; TPC-DS q95 at tp1-single, with its four buffers

| A prune on a device | [tests::gpu_tests::prune_cases](../peacockdb-core/src/tests/gpu_tests/prune_cases.rs) | 5 |
|---|---|--:|

`end_to_end::prune`'s five cases on the device: a `RunObserver` prunes the probe load at its
join's `BuildDone`. In each case the executed mapping differs from the planned one, and the
observer pruned once. The scan calls recorded under `NodeTiming::Events` read exactly the executed
mapping, lane by lane and batch by batch. The load's batch rows are its groups' rows. The answer
is the unpruned device run's by the answer rule. Timing is process-global, so the
cases want `--test-threads=1`, as CI runs them.

| Key summaries on a device | [tests::gpu_tests::key_stats_cases](../peacockdb-core/src/tests/gpu_tests/key_stats_cases.rs) | 16 |
|---|---|--:|

`KeyReader` on the device against the CPU, through `peacock_key_summary`. Each type of the
key-stats batch and each edge give the CPU's summary over uploaded lanes. cuDF's Arrow import
has no `DATE64`, so a `Date64` column is uploaded as `Timestamp(Millisecond)` and read as
`Date64`. Every build key of the corpus queries of tpch and tpcds at sf1 gives the CPU's
summary at each of the five modes. The counts are those in
`llm-wiki/artifacts/key-stats/builds.tsv`. A measured run whose observer reads every build
records what the run without it records. That is the calls, the regions per node, the run text
and the answer. The observer's regions, one per reading, are in their own total. tpcds q13 at
`tp4-single` and tpch q5 at `tp4-sized` are the two runs. A refused reading leaves the session
and the batch standing. A failed reading fails the run. The cases run about 650 corpus queries at
sf1 on both backends. They take 1181 s on the L40S, which takes `gpu-tests` to about 50 of its
150 minutes

| Join order on a device | [tests::gpu_tests::order_cases](../peacockdb-core/src/tests/gpu_tests/order_cases.rs) | 36 |
|---|---|--:|

the order alone on the device against the CPU, over the exact sidecar and the samples. The cases are
14 tpch and 4 tpcds queries the order moves, each at `tp1-single` and `tp4-sized`. The CPU's log
reorders a cluster, its guard keeps the ordered plan, and it holds no fallback. The run text and the
decision log equal the CPU's, and the answer is the written plan's

| Filter in flight on a device | [tests::gpu_tests::filters_cases](../peacockdb-core/src/tests/gpu_tests/filters_cases.rs) | 14 |
|---|---|--:|

the filter in flight on the device against the CPU over 13 corpus cells of tpch and tpcds at sf1.
The run text and the decision log equal the CPU's, and the answer is the run's without the filter.
Each load the observer reached executed the groups it held. Ten cells prune, and tpcds q16
fires a filter that prunes nothing. A failed key reading fails the run and names the build key

*component*

| Recipe walk on a device | [an_average_finalizes_to_the_digits_the_oracle_computes](../peacockdb-core/src/wire/gpu_tests/mod.rs), [an_avg_partial_holds_a_string_key_a_scale_2_sum_and_an_int64_count](../peacockdb-core/src/wire/gpu_tests/mod.rs)  | 28 |
|---|---|--:|

the recipe plan driven by hand — begin_plan, the calls each recipe names, handles threaded
between them, DataFusion on the same SQL as the oracle. One partition and one batch except the
aggregates, which take two so a merge happens; `avg` asserts digits, since cuDF takes a
divide's scale from its operands where arrow takes it from the declared type. A ROLLUP is here
because its masks and NULL placeholders are the one payload the plan line does not imply;
`GROUPING()` over every key, a summed quotient, a two-stage DISTINCT beside `avg` and `count`, a
keyless aggregate's identity row on a lane that saw no batch and over a scan of nothing, and no
done call over lanes with rows are walked too. One read re-walks every query to check the kinds a
device has run against the kinds the file claims, in both directions. Twelve spot-checks read what the device holds between calls, each
a literal schema written from the plan before any ran — `avg`'s partial, merge and finalize,
`sum`'s partial, the filter, the project, the inner and semi joins' session build, probe and finish, the nested
aggregates' inner finalize and outer `max`, the rollup's partial holding the `UInt8` id the plan
declares, and both inits of a DISTINCT under an eight-key rollup holding a `UInt16` id, whose `GROUPING()`
over the eight the oracle reads through the narrowing

*subcomponent*

| GPU↔comet murmur3 | [gpu_spark_partition_ids_match_rule_live](../peacockdb-core/src/executor/cpu_backend/gpu_tests/murmur_conformance.rs) | 19 |
|---|---|--:|

the linchpin gate: both sides place every row in the same partition, bit-exact, over every key
type the planner emits — and against production `rows_per_lane`, not a copy of the rule, which is
what [#201](archive/archived-tickets.md#t201) was. Two of the nineteen need no device, the comet
call and `pmod` on a negative hash, and ride here anyway, because the module is the gate and
splits nowhere

| Executors on a device | [an_aggregate_that_finalizes_runs_both_of_its_calls](../peacockdb-core/src/executor/gpu_backend/gpu_tests/exec.rs) | 42 |
|---|---|--:|

each one handed its node's recipe — the exec nodes one batch at a time (filter, project,
per-batch sort, the export with a row range, and an accumulator's recipe refused), the
accumulators a stream of them (the aggregate's init with and without its finalize, and refused
without its done calls, coalesce, the accumulating sort, the state merge, the Welford merge, the mid-plan limit), and the joins what the matrix says a device
runs on the session: its lifecycle, `Drop` releasing it, `owes_nothing`, the journal and region
per call and no finish call for the four types that owe nothing at done, its residency (a
RightSemi's distinct build keys among it) and call scratch (a LeftSemi probe's distinct keys), and
the scatter's N handles; plans hand-built over six rows the test writes itself, since the ABI
loads a table only by reading one. `backend.rs` is the caller `executors_for` otherwise has
none of: six of the seven categories built from a live session's recipes, and a node asked for
at the wrong post-order refused, so the number is an address. The partition accumulator is the
seventh and has no caller; its arm reads the child's lane count. The contract table's device
half is the one case in `contract.rs`; and under `Events`, a slice and an export are charged to
the node that produced the handle

| Per-call ABI | [executor::gpu_backend::gpu_tests::abi](../peacockdb-core/src/executor/gpu_backend/gpu_tests/abi.rs) | 6 |
|---|---|--:|

three of the four per-call symbols on a live GPU — a scan's row groups, an export range, a
slice; `handle_schema` is `test_support`'s schema read — and
the release skipped exactly where a call consumed the handle; and a `GpuBatch`'s share, through
`peacock_handle_duplicate`, reading the same rows under the same producer after the original
is dropped. `peacock_key_summary` reads the range of a scanned key and the values of ten rows of
it. The handle stays resident, and a refused column leaves the session standing

*module unit*

| Pinned host cache on a device | [executor::pinned_cache::gpu_tests](../peacockdb-core/src/executor/pinned_cache/gpu_tests.rs) | 2 |
|---|---|--:|

a session's `pinned_host_cache_bytes` reaching the cache, `0` as `Off` and unset as the default;
a prefill's files and bytes, a repeat reading nothing, a refusal of what does not fit that pins
nothing, a missing file as `Io` naming it, and `Off` at 0. With
`PEACOCK_PINNED_HOST_CACHE_BYTES` set, each checks only that the environment won


### Everything else

The C++ suites, the Python sets, `cost-report`, and the repo guards — cost-report's
`test_source_formatting` reads the workflow yaml and the source tree, `test_crate_privacy`
compiles a probe against the library, `test_golden_format` tests the harness's own format
reader — none of which runs engine code. `test_source_formatting` lives in cost-report because
that crate is never staged: no peacockdb-core test reads the checkout beyond testdata, and its
`no_core_test_reads_the_checkout` holds that.

| Category (lang) | Why | Examples | Runs | N |
|---|---|---|---|--:|
| Golden text format (Rust) | the one reader of the format, over strings: the differ must name what moved, what is missing and what is out of order, and a node line must yield its name, depth and fields — every golden assertion in the tree is a comparison through it. The comma traps are cases, since `on=[(a@0, b@1)]` and `Decimal128(38, 15)` each carry one inside brackets. The over-cap fingerprint round-trips here too: a column of either class, a row order that must not reach it, a mis-paired join that only the hash catches, and the triple's number format, which `testdata/test_duckdb_result.py` asserts from the Python side so the two writers' text is one | [a_section_that_moved_is_named_with_the_column_that_moved](../peacockdb-core/tests/test_golden_format.rs) | dataset-matrix (25.02 leg) | 41 |
| CI wiring guard (Rust) | every Rust target must be named by a CI step — CI does not glob, the three lists that decide where a GPU target runs must agree, and both GPU runners must pass `--test-threads=1`, which is the whole of the single-tenant invariant inside a process and is what a device test's `unsafe { set_var }` rests on. The rungs the `--test` sweep cannot see get one assertion each: cpu (`--lib` under `rust-only`), ffi (`--lib -- ffi_tests::`), device (the lib binary `stage-install.sh` stages and the `LIB_STAGED`/`LIB_RUNG` pair `run-tests.sh` hands it, `gpu_tests::` — the run image runs prebuilt binaries, so there is no command line), plus the CLI build, which its `cli` target's build counts as; `test_estimate_parity` runs in the cpu rung's own step, the one with the sf1 tables, which the samples' recount in that rung reads too. A target exempt as a manual prototype is named by no workflow line, build or run, and by neither staging list. CI's GPU job stages through `stage-install.sh`: its staging step must run `build-test.sh --gpu --build`, which runs `stage-install.sh`, so `stage-install.sh`'s `GPU_TESTS` is the list the three are checked against, and its `stage_cargo_lib_binary` stages peacockdb-core's own `--lib` test binary. The two runners must agree on the lib's staged name and rung too: the image path, whose name is the one `stage-install.sh` stages and whose rung is `run-tests.sh`'s, and `build-test-shadgpu.sh`. The rung must reach the binary: through `rung_args` in shad-gpu's loop, and in `run-tests.sh` appended to the arguments under its `LIB_STAGED`, which must be the staged name; that reader refuses a commented-out rung, a run without the arguments and another name. The reader is scoped to the rust loop: a file-wide search passes on the comment above the command, and the C++ loop above it shares the loop variable and rightly carries no flag; and the benchmark binary runs on CI without its `bench_` cases, `--skip bench_` read off the same loop. In `run-tests.sh` the flag is read off every `args=(` of its rust loop and `run_bench`, each `run_binary` there passing them. The GPU run step runs `run-gpu.sh … run list` attached, swallowing no status, with no `if:` or `continue-on-error`, and `run-tests.sh` cannot report success over a failure: it ends `exit "$rc"`, every `run_binary` is judged on the next line, `judge` fails a log holding `Segmentation fault`, and no library path is exported; that reader refuses each of those broken in a copy. The GPU job's `run-gpu.sh` calls all name the run step's `--dir`, which is not the checkout's `peacockdb`, a developer's clone's on the VM too; its `env:` sets `PEACOCK_TREE_ID` to a literal id, never an expression, and no other line of the job names it (a step's `env:`, an assignment, an `unset`, a `$GITHUB_ENV` line); its cleanup runs `run-gpu.sh … --dir <dir> cancel` under an `if:` that starts `always()`, followed on its line by `||` and only `echo`, `true` or `:`, and before any `nebius.sh stop`; and any `docker rm`, `kill` or `stop` in the job names `peacock-<dir>` alone. Two scripted guards ride here too, for want of anywhere else that reads the workflows: `generate_pbench.sh --check`, whose single `run:` line is all that holds pbench's committed parquet to `gen.sql`, and `batching_report.py … --report llm-wiki/reports/query-batching.md --check`, all that holds the query-batching page's tables to the committed results. Each matcher rejects a commented-out line — `fold_continuations` keeps a comment verbatim, and commenting a step out is the likelier way it stops running than deleting it — and the page's also a line without `--check`, which rewrites the page instead of checking it. The jobs `ci_images.rs` lists run in the build image: each uses `./.github/actions/build-image`, has no `container:` and installs nothing, and every `cargo`, `ctest`, `cmake` or python command in its `run:` lines, and every file of `scripts/`, `benchmarks/`, `testdata/` or `docker/` run by its path, goes through `scripts/build-test.sh`, but for a command `RUNNER_SIDE` names with its reason. A command is found inside `$(…)`, behind `timeout`, `env`, `exec`, `nice`, `nohup`, `command`, `sudo` or `xargs`, in `bash -c` text and as `bash <script>`; an array assignment over several lines is one line. Each `Swatinem/rust-cache` step of such a job is keyed by `${{ env.PEACOCK_BUILD_IMAGE }}`. A local action such a job uses, `./.github/actions/<name>`, is held to the same rules. A wrapped command may not name a runner path the image does not mount, `$GITHUB_OUTPUT` and `$HOME` among them; the runner's shell redirects into those. Each `- cudf:` leg of dataset-matrix has a `docker/conda/cudf-<v>.spec` and no `image:` key, and the job's build-image step takes `${{ matrix.cudf }}`, so a leg's label is its image. The cpu and ffi rung matchers read a wrapped line from its `cargo` on, past the wrapper's own `--`. Every job of every workflow is one of those or is in `HOST_JOBS` with its reason, and a host job runs no project command on the runner either, but for its `RUNNER_SIDE` commands (`nebius.sh`, `run-gpu.sh`, `image-ref.sh`, `image.sh` and the like). No workflow has a `container:` key, and no workflow or local action has a `conda install`, `pip install`, `rapidsai/` or `dtolnay/rust-toolchain` line | [every_rust_test_target_is_named_by_ci](../cost-report/tests/test_source_formatting/ci_coverage.rs), [the_batching_report_check_is_named_by_a_ci_step](../cost-report/tests/test_source_formatting/ci_coverage.rs), [each_rung_has_its_ci_line_and_the_cli_is_built](../cost-report/tests/test_source_formatting/ci_coverage.rs), [the_three_gpu_target_lists_agree](../cost-report/tests/test_source_formatting/runners.rs), [the_run_tests_reader_refuses_a_rung_that_cannot_reach_the_lib](../cost-report/tests/test_source_formatting/runners.rs), [a_manual_prototype_is_wired_nowhere](../cost-report/tests/test_source_formatting/ci_coverage.rs), [every_listed_job_runs_in_the_build_image](../cost-report/tests/test_source_formatting/ci_images.rs), [a_wrapped_command_writing_an_unmounted_path_is_refused](../cost-report/tests/test_source_formatting/ci_images.rs), [a_local_action_a_listed_job_uses_is_held_to_the_job_rules](../cost-report/tests/test_source_formatting/ci_images.rs), [every_cudf_leg_has_a_build_image](../cost-report/tests/test_source_formatting/ci_images.rs), [the_pipeline_stages_through_stage_install](../cost-report/tests/test_source_formatting/runners.rs), [the_gpu_step_cannot_report_success_over_a_failure](../cost-report/tests/test_source_formatting/runners.rs), [the_gpu_job_owns_its_dir_and_cancels_its_run](../cost-report/tests/test_source_formatting/ci_gpu.rs), [the_gpu_run_step_reader_refuses_each_way_to_hide_a_failure](../cost-report/tests/test_source_formatting/runners.rs), [a_project_command_behind_a_prefix_word_or_a_shell_is_found](../cost-report/tests/test_source_formatting/ci_images.rs), [a_runner_side_entry_names_a_command](../cost-report/tests/test_source_formatting/ci_images.rs), [a_rust_cache_is_keyed_by_the_build_image](../cost-report/tests/test_source_formatting/ci_images.rs), [every_job_runs_in_the_image_or_says_why](../cost-report/tests/test_source_formatting/ci_images.rs), [a_job_neither_in_the_image_nor_said_why_is_refused](../cost-report/tests/test_source_formatting/ci_images.rs), [the_estimate_parity_runs_in_the_cpu_rung_step](../cost-report/tests/test_source_formatting/ci_coverage.rs) | cost-report | 35 |
| Module layout rules (Rust) | the component walls, which the compiler mostly cannot check: where a `pub` may appear, that a subcomponent is declared `mod`, that no `super::` chain climbs out of its component, that no public signature names a type from a private module — `private_interfaces` reads a type's nominal visibility, so an unreachable type spelled `pub` passes it silently — and that no `pub` in `test_support/mod.rs` or `prototypes/mod.rs` names a type from an engine component, which is what keeps the harness a facade and not a rename. No file outside `prototypes/` and the tests names `prototypes`, `lib.rs`'s declaration aside, and the component builds only with `test-support`. Sibling reach is the case rustc refuses to have an opinion on at all: no visibility level means "my parent but not my siblings". Five more rules say where test code may live: a test module is named for the build rung it needs and gated for it, in both directions; its body is a file of its own; a `#[cfg(test)]` sits on nothing but a test-module declaration; and a path compiled only under a test gate says `test` in its name. Bare `pub` is checked against `SURFACE`, the CLI's API by file and name, in both directions, so a dropped-and-added pair cannot pass a count; `pub mod` is pinned to `lib.rs`, `test_support` and `prototypes` the two behind a feature. One register remains, the items that keep a `#[cfg(test)]` because no test module can hold them, checked in the reverse direction too, so an entry outliving its reason goes red. One rule here is a task spec's rather than the style guide's, and the same kind of claim: the device corpus tier records `gpu-result.txt` ahead of the three checks against the cpu's files (the decision log, `.cpu.txt` and the result), read as the order of four calls in `gpu_case`, because the divergence DuckDB settles is the one that makes those checks panic. Two more read the tree: a doc block a split left behind above another item's, and no peacockdb-core test naming `CARGO_MANIFEST_DIR` outside `testdata.rs` and `build.rs`, so none reads the checkout a staged binary's host does not have. Needs no dataset and no device | [no_public_signature_names_a_type_from_a_private_module](../cost-report/tests/test_source_formatting/privacy.rs), [the_device_case_records_its_answer_before_it_compares_with_the_cpu](../cost-report/tests/test_source_formatting/write_order.rs), [no_core_test_reads_the_checkout](../cost-report/tests/test_source_formatting/checkout_reads.rs), [no_engine_file_names_prototypes](../cost-report/tests/test_source_formatting/prototypes.rs) | cost-report | 27 |
| Crate privacy probe (Rust) | a probe crate compiled against the built library proves `wire::generated` is unreachable from outside, with a positive control so a probe that fails for the wrong reason cannot pass as proof. Its own binary because it needs the rlib, so it is never staged | [a_private_module_is_unreachable_from_outside_the_crate](../peacockdb-core/tests/test_crate_privacy.rs) | cost-report | 1 |
| Cost-report renderer (Rust) | glyphs, links and the anchors they resolve to, ratio bucket, regression gate, history, every tpch and tpcds registry query has DuckDB's figure, every micro-query PeacockDB's, by its hyphenated section; the PR comment under the body cap with no Features column and pbench as its summary line, while the html page and the `--widget-md` tables keep both. No comment row is wider than its header. The checked-in `testdata/report.html` has a Features header per dataset and a row per pbench query, so a page laid out from the comment's `--md` goes red | [bucket_threshold_is_1_4](../cost-report/src/main.rs), [regression_count_drives_exit_decision](../cost-report/src/main.rs), [every_refusal_names_a_ticket_that_exists](../cost-report/src/main.rs), [a_registry_row_with_a_quoted_oracle_parses](../cost-report/src/main.rs), [the_checked_in_report_keeps_features_and_every_pbench_row](../cost-report/src/main.rs) | cost-report | 49 |
| Variant goldens (Rust) | a variant's costs are held to the written plan's rather than to their own base, so a rule cannot ship a plan that moves more bytes: every section of every variant's `.cost.txt` at most 1.10 of the written `peacockdb_cost`, markers skipped and no exception list, red on a planted 1.11 in `opt` and in a second variant; every `opt` file holding the written `.cpu.txt`'s sections and markers over a floor of content sections, red on a missing section and on a marker where the written cell is enabled; the regression gate reading no variant's `.cost.txt`; a golden's name read as mode, variant and kind | [every_variant_costs_at_most_1_10_of_the_written_plan](../cost-report/src/variants/tests.rs), [every_opt_file_has_the_written_sections_and_markers](../cost-report/src/variants/tests.rs), [the_regression_gate_reads_no_variants_cost](../cost-report/src/variants/tests.rs) | cost-report | 8 |
| DPhyp join enumeration (Rust) | the optimum against a brute-force DP over every split, on chains, stars, cliques, cycles and hypergraphs; the connected pairs it enumerates against the paper's closed forms; the pair budget, malformed input, and the C ABI's postfix tree. Its callers are the prototype, over the C ABI, and `optimizer::order`, through `peacockdb_dphyp::solve` | [dphyp_finds_the_brute_force_optimum_on_every_shape_up_to_six_relations](../peacockdb-dphyp/src/tests.rs), [each_connected_pair_is_enumerated_once_as_the_paper_counts](../peacockdb-dphyp/src/tests.rs) | cost-report | 6 |
| DuckDB cost extraction (Python) | classifier / pruning / dynamic-filter logic — fails CI before generation | [scan_count_mismatch_fails_loud](../testdata/test_duckdb_cost.py), [compute_pruning_from_rowgroups](../testdata/test_duckdb_cost.py) | cost-report | 41 |
| DuckDB result rendering (Python) | the only side that can get the result oracle's rendering wrong on its own: a timestamp must read as arrow-rs prints it (`…00.001`, not `isoformat()`'s `…00.001000`) or every row carrying one is a false divergence, and the over-cap fingerprint must be the text `test_golden_format.rs` pins, byte for byte, or the two writers compare nothing; a `no_sort` query's rows kept in DuckDB's order, read off a quoted registry cell. sf40's answers database renders byte for byte as the sf1 parquet does, a query with no table `failed: no answer recorded`, an empty database refused, the file written under `goldens/<ds>.sf40/`; `--answers` needs `--sf` other than 1 and one `--dataset`, refused before DuckDB is imported. An answer over the cap by its row count alone (sf40's 96M-row filter-project) fingerprinted in batches through an outside sort and never rendered, the streamed fingerprint byte for byte the in-memory one. `--out` writes Sirius's answers to the file it names and leaves `duckdb-result.txt` alone, and needs `--answers`. The six that render need the duckdb wheel and `tpch.sf1`, and skip in CI, which has neither | [test_a_timestamp_renders_as_arrow_rs_prints_it](../testdata/test_duckdb_result.py), [test_both_writers_fingerprint_the_same_rows_the_same_way](../testdata/test_duckdb_result.py), [test_render_keeps_order_when_asked](../testdata/test_duckdb_result.py) | cost-report | 30 |
| Report widget (Python) | the registry read — a quoted oracle cell is one field, a registry older than `duckdb_oracle` or `stored` still renders, and the include fallback reads a line on the grammar — and the four columns after Query: Result stored (the registry's `stored`), DuckDB, cpu ↔ DataFusion and gpu ↔ cpu, each header's hover text saying what its comparison does. q2's stored and DuckDB cells divide into labelled halves, a one-word cell does not, a row with no line keeps four cells, and the fingerprint's text says what it compares. The widget's input flag is `--widget-md`; the old `--md` is refused before a page is written | [test_a_quoted_oracle_cell_is_one_field](../scripts/test_ticket_widget.py), [test_q2s_two_cells_split](../scripts/test_ticket_widget.py), [test_the_old_md_flag_is_refused_before_the_page_is_written](../scripts/test_ticket_widget.py) | cost-report | 11 |
| Exec-model prototype (Python) | the scheduler over mock traits, plus pandas-backed operators checked against a single-shot oracle at five partitioning configs, both limit lowerings, the scalar expressions pinned to what `expr.cpp` does rather than what pandas defaults to, and every join mode against an oracle written from the SQL — the hash join and the nested loop at all nine types, each streaming its probe and answering a call as the device's join session does, a residual on every family, `null_equals_null` counted by hand, a guard that the prototype names every join type `join_session.cpp` dispatches on, the hash table's bytes a row held to the Rust, and a residual crossing where a conjunct reads both sides — no project code. Over the committed `tpch.minimal`: `LayoutInjector`'s own guarantees (each preset a different layout, an unshuffled join's lanes kept, empty batches really emitted, a seed that reproduces), and a stream fitting a budget the collected table does not. And the optimizer's half, still without data: the engine's plan goldens of all three datasets read back, lowered and built node for node — pbench's types, `GpuEmpty`, a scan of no column, a LIKE against a column, a cast between timestamp units, a month interval, whole days of one on a date, and a remainder among them — the layout each node declares, statistics, selectivity, row estimates and C_out, every other mode's joins among the one mode the cardinality golden holds, the per-call model (a semi join's keys taken distinct per probe call at the device width, that width's rule held to the Rust), dynamic-filter candidates — a key lifted into every branch of a union and through every join type, a join equating NULLs pruning nothing by a build holding one and an anti or mark join without the flag pruning as an inner join does, a build filtered only by the planner's null-key filter no candidate, nested builds and builds over a scan another filter prunes probed after them, a second pass's names after the first's — and the second pass over toy tables: a joined build its estimate overcounts still pruning, a build that misses replanning inside its probe, a probe whose build holds its whole cluster costing no more than the plan without it, a probe's refused miss, a probe whose root is hashed on four lanes keeping that hash through its replan, and a probe with no miss equal to its side run whole; join clusters assembled, a non-inner join with a residual among them and a cross join with a one-row side (a wall beside a non-inner join or where a key or a residual reads that side), named — their ids kept through a reorder, a flip and a replan — read through the planner's null-key filter below a shuffle, which reassembly puts back on the sides `null_key_droppable` names (that table held to the Rust, and the empty-build table held to the Rust beside it), where it tests only columns the shuffle hashes and the join keys on, on a side that drops NULL keys of a join not equating them, any other filter rooting a relation, tp1 and tp4 holding the same clusters over every plan golden, and disassembled, non-inner joins in them placed by their TES — every order the conflicts admit over three relations and a sample over four, with NULLs, NULL held equal or not and residuals sampled, answering as the plan does — and the four named non-inner queries' shapes reordered over toy tables, a left join's estimate no lower than its preserved side and an anti join's above 0, build side or probe, where the key domain is wider than both key counts, the adaptive loop — its build events, the replan they stop a run for, and the memory sources it feeds the builds back through — and DPhyp through its C ABI — the files that call it need a build, the crate's `.so` named by `PEACOCK_DPHYP_LIB`. The optimizer's report of a run over toy tables, each rule recorded where it fires and nothing where it does not — each relation's rows, how they are known, width and key NDVs, an aggregate's output column, a non-inner join's type on both trees — its `.optimizer.txt` rendering, and its `.optimizer.md` page: a cluster reordered, flipped and replanned as one table of the orders that changed it, a kept one as a line, a probe's part of a cluster, legends closed over the sources they name, both passes' filters by scan and build, and the anchors GitHub gives its headings. The report's names: a relation by its table, filter and aggregate, the planner's null-key filter no filter, a table the plan reads twice numbered, an aggregate's column kept through a memory source, a join tree with its build bracketed and its kind as SQL names it, a missed join in words. A clustered join's id in the `cpu.txt` render, the answer compare `run.py` holds an optimized run to, and `run.py`'s section merge, a page's preamble and headings, corpus order, mode table, checks before any work and a failing query's section, a report no renderer can write among them. The engine's cost function read from `cost_model.conf` — a hand-priced run, the total summed and rounded as the Rust does, lines split as Rust's `lines()`, a kind the conf lacks, a memory source free, and every committed `-mini.cost.txt` derived again from its `cpu.txt` — the optimized cost as the final run's, the probe plans' and the stopped runs', and `cost_report.html` from hand-built rows: its columns, a skipped and a failed run, the ratios, a ratio other than 1.00 linking to its query's section of the mode's page, relatively or at a commit, the rules a line per mode — the multi-joins reordered, the filters applied per pass, the replans, or that the plan changed — each linking to its lines of the mode's log, and "nothing changed the plan" only where no log says it did, the summary counted by totals rather than the shown ratio, a cost file priced under another conf refused naming it; those counts and lines read from a `.optimizer.txt` section and from what `report_text` writes, a call inside a probe's replan and a replan keeping its order among them, and the committed page rendered with pandas, pyarrow and numpy blocked. A cost that raises stops DPhyp's solve with its exception. A scan's columns read once per task, and the shuffle's digests pinned per dtype. Behind `Fidelity.ENGINE`, the engine's run as the prototype makes it: a batch's bytes by `type_structural_size` for every type it names, the lane hash against comet's published vectors and the Rust function's bits for every key type, NULLs and decimals of each scale, the empty cases (a scatter's, an accumulator over no arrival, the keyless init's identity row, a join whose build lane got nothing draining or answering, the sink's zero-row answer), a cost and orientation rounded to whole bytes, a half away from zero and an infinity unrounded, and DPhyp's relations numbered by their loaders' ordinals over every cluster of the corpus. An answer against DuckDB's committed `duckdb-result.txt`, a table at the plan's declared types and a fingerprint as `fingerprint.rs` compares one. And the reference: a stage's section kept while its inputs stand and made again when one moves or under `--query`, an answer DuckDB's is not a failed section unless named, every committed section made over its present inputs, and the written stage held to the engine's `-mini.cpu.txt` per node less each side's batch overhead and per lane, a stage over it pricing the written run as planned with its own `fired` line. And the engine's composition behind the switch, over mocks and toy tables: the build gate with lanes that finish at different steps and an empty lane; the swap of an unstarted scan on every lane, its refusals, survivors intersected over two builds and none surviving, an observer recording builds without swapping, and a scan's skip as `.survivors.txt` writes it; a batch of row groups apart read alone; the default mark carried up through every node and cleared by a measured estimate, a `LIKE` read from a sample and a relation's defaults scaled; rule R's sets counted, keyed within the slack or by a counted subset, bounded and unknown, a key or filter column the sidecar lacks, a key of no base column, keys of several tables and a missing mean length no lack, an asked set's columns in schema order, and stage F's clusters recorded as written. And lost builds first: one lost candidate sending every candidate first, the pre-runs numbered from 1 by their lowest loader, a pair a weaker build reaches no loss, a pre-run's plan-time pruning with a non-inner join in the cluster answering as written, its measured figures over a four-lane build behind the null-key filter, the bound admitting every pre-run or none; a plan's estimated cost weighted by the conf; a measured overlay clearing the mark, standing in for the estimate through the order and the guard, and a key set's NDV read; a replan under the engine's fidelity keeping a build lane that got nothing and the mappings filters in flight swapped, and the stop read from a survivors line; a stage pricing its pre-runs and stopped runs, reusing another stage's section, refusing one priced under another conf by name, a stop with no build that would stop reusing OPF's run where it ran nothing first and running where it did, and made again when that section moves | [test_a_join_in_its_build_phase_holds_back_its_probe_subtree](../scripts/exec_model/tests/engine/test_scheduling.py), [test_every_join_type_matches_the_oracle](../scripts/exec_model/tests/operators/test_join_capability.py), [test_a_dphyp_call_records_its_input_the_sets_it_priced_its_tree_and_each_flip](../scripts/exec_model/tests/optimizer/test_report.py), [test_the_engine_s_cost_goldens_are_what_this_function_derives_from_their_cpu_runs](../scripts/exec_model/tests/plans/test_cost_model.py), [test_rule_r.py](../scripts/exec_model/tests/optimizer/test_rule_r.py), [test_in_flight.py](../scripts/exec_model/tests/optimizer/test_in_flight.py), [test_probe_first.py](../scripts/exec_model/tests/optimizer/test_probe_first.py) | cost-report | 676 |
| Exec-model statistics and estimates (Python) | each column the committed sf1 sidecars list served by the reader, pbench's among them — the recount is the engine's, `stats::tests::recount` — and every join's row estimate against the engine's own CPU run, one golden line per join. And `run.py` over two small tpch queries and a refused tpcds one, by two workers into a temp directory: each optimized answer the planned one, its three files per bench and the cost report, the engine's tree and join rows where no rule changed the plan, the optimized cost the planned one where nothing fired, and a filtered run of the query DPhyp is called for that leaves the other sections alone. And every tpch and tpcds golden plan at every mode ordered without a run: it builds, and no final aggregate at more than one lane meets its rows unhashed on its group keys. And `run.py --reference` over one cheap query per bench at every mode, its written stage byte for byte as committed, a stage stopped short resumed to the committed files, and a default run's sections what they were; stages F, O and OF over one query per bench at their modes byte for byte, and every tpch and tpcds golden plan decided at plan time as F, O and OF committed it, and stages OPF and stop over one query per bench at every mode byte for byte, each mode running what the stage adds (OPF's pre-runs, stop's stopped run) or reusing the stage it reads: tpch q2 reuses OF at OPF and stops only at the four-lane modes, tpcds q13 runs both at every mode; and tpcds q3 at `tp4-single`, whose pre-run leaves O's plan, reusing OF's run and paying for the pre-run. And rule R on the corpus: tpch q5 walled on lineitem's order and supplier keys, the guard keeping tpcds q54 written, q20's conditions on q20 and q9, tpch q7's key set asked through the stage's statistics. And tpcds q66 at `tp4-single` run through the build gate under `Fidelity.ENGINE` to a `BuildDone` per join. They ride dataset-matrix because that is where sf1 and its DuckDB are | [test_every_column_of_the_tpch_sidecar_is_served](../scripts/exec_model/tests/optimizer/test_stats_sidecar.py), [test_tpcds_join_estimates_match_the_golden](../scripts/exec_model/tests/optimizer/test_cardinality_corpus.py), [test_run_corpus.py](../scripts/exec_model/tests/test_run_corpus.py), [test_ordered_corpus.py](../scripts/exec_model/tests/optimizer/test_ordered_corpus.py), [test_reference_corpus.py](../scripts/exec_model/tests/test_reference_corpus.py), [test_reference_stages.py](../scripts/exec_model/tests/test_reference_stages.py), [test_reference_probe.py](../scripts/exec_model/tests/test_reference_probe.py), [test_rule_r_corpus.py](../scripts/exec_model/tests/optimizer/test_rule_r_corpus.py), [test_build_gate_corpus.py](../scripts/exec_model/tests/engine/test_build_gate_corpus.py) | dataset-matrix (25.02 leg) | 24 |
| Exec-model sidecar across embeddings (Python) | tpch sf1 generated with `--embeddings external`, counted by `peacockdb analyze --exact`, gives the committed sidecar byte for byte — the synthetic default is the engine's own recount. It generates the dataset, a minute or two, and needs the embeddings cache, which no CI host may fetch, and the CLI, named by `PEACOCK_CLI`; without either it fails rather than skips | [test_tpch_with_external_embeddings_gives_the_committed_sidecar](../scripts/exec_model/tests/optimizer/test_stats_embeddings.py) | manual — a host with the embeddings cache | 1 |
| S3 dataset sidecar check (Python) | what the `s3-datasets` job holds a committed sf40 sidecar to, over local parquet: each table's fingerprint made again from its footer through `stats.py`, a footer whose statistics moved or that was not read named, and a committed sidecar whose bucket has no manifest a failure rather than a skip | [test_a_footer_whose_statistics_moved_is_named](../scripts/test_check_s3_datasets.py), [test_a_bucket_without_a_manifest_passes_unless_its_sidecar_is_committed](../scripts/test_check_s3_datasets.py) | cost-report | 5 |
| Exec-model engine plans (Python) | the engine's own plan goldens run by the prototype over sf1 against DuckDB: as planned (130), pruned by their dynamic filters before and after join order (73), with every join cluster disassembled and rebuilt (111), and reordered by DPhyp and oriented (111) | [test_engine_answers.py](../scripts/exec_model/tests/plans/test_engine_answers.py), [test_engine_optimized.py](../scripts/exec_model/tests/optimizer/test_engine_optimized.py) | manual — exec-model-corpus.yml, 3 shards | 425 |
| Exec-model per-call model, measured (Python) | the per-call model fitted from the sf40 calibration record orders each query's modes as the device did: at least fifteen pairs of modes whose measured times differ by more than 10 %, none the wrong way round — 25 of the record's 30 today. The record is not in git: the job fetches it from S3, and the test fails naming the fetch script when it is absent | [test_the_measured_record_orders_each_query_s_modes_as_they_were_measured](../scripts/exec_model/tests/optimizer/test_call_cost_measured.py) | manual — exec-model-corpus.yml, call-cost job | 1 |
| Calibration scripts (Python) | the three capture readers and the plotter over a synthetic two-case Nsight export written by the test: two cases stay two row sets, each case is checked against its own dataset's plan golden, a join's build, probe and finish calls checked as the `CudfJoin` its recipe declares, a `key_summary` call read as a bare call of the seq that produced its handle, a region's walk reading its own calls and not the rest of its thread, by index and never by a slice or an `islice`, and the reader walking every region that way, a golden's first section found, a load pruned to nothing and the filter over it not refused as never driven when the benchmark tree shows no batch for them, a load with a batch of no rows still refused, and a tree of another shape, a tree without `batch_rows`, a missing tree and a tree directory without `--plans-dir` refused, `hbm_bytes` lands on the right tuple, a call is the median of its executions, a capture of two datasets joins onto their two records, a case captured alone is refused under another case's name and parts merge into one file only when they cover the record, or that mode's calls of it under `--mode`, and a missing `--peak-bw` exits non-zero, a gap in the sampling after the case's last range accepted and one inside it refused, and a ten-row record draws the six panel directories and `index.html`, two datasets as two series in every pooled panel, a kind one dataset makes in that dataset's run-wide colour, an hbm file a row per execution draws the same per-call points as its fold, and a fold takes rows of both shapes each by its own. And the split a record is published by: a run of one dataset is its file byte for byte, two datasets are two files under one heading, a query is spelled as the benchmark macro spells it, and a run missing a declared case, timing an undeclared one, captured under Nsight or naming no device or two is refused naming why, with nothing written; each file lies under its device's slug, the harness's rule. And the fetch: a device's record from its own key into its own directory, the H200's pin, which names no device, as it was, and a name that is not a pin path refused before any fetch; over `--ssh`, a refused connection tried again. A capture is refused unless every GPU it lists is the card the record's heading names, a record naming none being the H200's, and refused naming the table when it has no GPU table or lists no GPU. And the load breakdown: a load's copies split from its decompression and decode, pinned from pageable, with the reader thread's work counted as the load's; work after the load is not its own, a read or kernel reaching past it is clipped to it, and a launch where two loads are open is neither's, printed as ambiguous; the median over executions and the sum of a batched load's calls; OS reads preferred over kvikio's ranges; a load with no copies at zero rates; and a capture without kernel names, without a load, or with copies but no memory-kind enum refused, with nothing written; a copy's kind read off the export's own enum. And the device list's reader for scripts: the shared fixture reads to the values Rust reads, a note keeps its commas, the rows Rust refuses are refused, and the CLI prints the `ok` and `wrong` rows in file order, narrowed by `--dataset` and `--mode`, and exits 1 naming a refused line; the split reading a device list's `ok` and `wrong` rows as its cases. And a run's segments joined, every segment after one `--record` or each after its own: a case's rows from its highest attempt, by the number in its name and never by argument order, a joined record counting as attempt 0; the pool's free memory spanned as `<min>-<max>`; another device, a capture, an allocator that differs otherwise and two segments of one attempt refused, with nothing written. And the publish from dev, over a fake aws: each file under its sha256, read back, pinned in name order with the other pins kept and moved home; a republished name replaces its own line; a missing file or a bad name refused before any upload; a read-back that differs not pinned. And the query-batching page's generator, over a fixture tree: a batch is its fused section's own queries, and today's prefix of the device list's counted queries, the TPC-H micro queries out, is what it is held to. A section that is not that prefix (reordered, a query gained or lost, a marker either way) is named stale under its table, never refused. A missing fused section, and a batched query with no timed unfused section or no profile row, are refused, naming them. A batch the list does not exceed reads `same set as all`, and an out-of-memory batch its cap. A shared load's folded scans count a query's own repeats apart. A failed DuckDB or tp4_sized query is counted out as `(n/N)` and named, and a DuckDB time not warm named. DuckDB's `SELECT 1` floor is named, a file without it refused, and a ratio of its own takes it off each query. A failed profile's reason is the row when its loads file is missing, and a line under the table when both exist. The largest prefill names every section that ties. Its DuckDB reader reads the shared fixture as Rust does. The provenance lists every distinct value, and names each section whose cache was not on, was not prefilled, or fell back. `--check` fails a stale page. No project code, no device | [test_calls.py](../scripts/calibration/tests/test_calls.py), [test_hbm.py](../scripts/calibration/tests/test_hbm.py), [test_loads.py](../scripts/calibration/tests/test_loads.py), [test_plot.py](../scripts/calibration/tests/test_plot.py), [test_split.py](../scripts/calibration/tests/test_split.py), [test_fetch.py](../scripts/calibration/tests/test_fetch.py), [test_device_cases.py](../scripts/calibration/tests/test_device_cases.py), [test_join_records.py](../scripts/calibration/tests/test_join_records.py), [test_publish_record.py](../scripts/calibration/tests/test_publish_record.py), [test_batching_report.py](../scripts/calibration/tests/test_batching_report.py) | cost-report | 127 |
| Nebius scripts (Python) | `nebius.sh` against fake nebius, ssh and ssh-keyscan: every exit code, and the host-key rule; the soft stop refused while the card lock is held, and let through when nvidia-smi fails, its text logged, and not for another user's lock that is free, which a probe that may create the file reads as held; `ssh` tried again while it fails before authenticating, a changed host key repaired without a retry, and that text from the remote command repairing nothing and running nothing twice, `rsh` one attempt, `start`'s wait for ssh bounded by the wall clock, and the whole usage on an unknown verb; every CLI call naming its config, `~/.config/peacock/nebius.yaml` by default with `~/.nebius/config.yaml` at mode 000 where it exists; a missing one cut first by `nebius-profiles.sh` from `~/.nebius/config.yaml`, mode 600, and then used, the cut's refusal exit 1 naming the profile with nothing left, one that exists never cut again, a usage error cutting nothing, a browser-login profile refused by that cut, and a Ctrl-C mid-cut stopping a bash loop around it; and, with no `~/.nebius/config.yaml` or for a config `GPU_HOST_NEBIUS_CONFIG` names, a missing one exit 1 naming `nebius-profiles.sh` before any call; the CLI on PATH before `~/.nebius/bin`'s, and none exit 1 naming the installer and `bootstrap-vm.sh`; `~/.config/peacock/gpu_ed25519` as the ssh key without `GPU_HOST_KEY`, and `GPU_HOST_KEY` over it; `--instance-id`/`--profile`, the per-instance alias, and the soft stop on a CPU VM; `install-watch`'s one profile, through the cut `nebius-profiles.sh` shares, made in `~/.config/peacock` and removed there after a success and a refusal, a key path's file embedded and one naming no file refused, an embedded key refusing `--key-file`, the active profile asked of the config it cuts from and one of another shape refused unshown, in a `bash -x` trace too, a refusal's reason in its log, and the install file, its rsyncs through `nebius.sh rsh` with the options it was given, and an rsync that exits 255 run again; the idle watcher's decision over a process snapshot and a clock, for both kinds, a fused benchmark run among the test processes, and the hourly checker's verdict over the watcher's last log line; `watch.sh` and the hourly workflow's three legs, each skipped with a notice rather than failed; the setup action naming the config it makes in `GPU_HOST_NEBIUS_CONFIG`; that only an actor on `GPU_ALLOWED_ACTORS` reaches the host; `nebius-sync.sh`'s transport with the instance passed through, and no data generated with or without `--no-data`. No VM, no secret | [test_nebius.py](../scripts/nebius/tests/test_nebius.py), [test_idle_watch.py](../scripts/nebius/tests/test_idle_watch.py), [test_install_watch.py](../scripts/nebius/tests/test_install_watch.py), [test_watch.py](../scripts/nebius/tests/test_watch.py), [test_nebius_instances.py](../scripts/nebius/tests/test_nebius_instances.py), [test_idle_watch_kinds.py](../scripts/nebius/tests/test_idle_watch_kinds.py), [test_watch_workflow.py](../scripts/nebius/tests/test_watch_workflow.py) | cost-report | 187 |
| Images (Python) | the images' committed inputs and the scripts that build and run them: `docker/pins.env` against the specs, the specs' hashes and the venv lock; every pin a Dockerfile declares defaulting to its value, `CUDF` to 25.02 before the first `FROM`, `CUDF_SUBMODULE` to the index's commit, and the run image's PTX driver label; `image.sh`'s build line, its tags, its `peacockdb.inputs` label holding every `docker/` file its Dockerfile reads and only the pins it declares, a pin left out only where another version's stage declares it, the same in every locale (failing, not skipping, where no locale sorts unlike C), and the pushes it refuses; the cmake wrapper's redirects to the prefetched rapids-cmake and flatbuffers; the DuckDB extension directory; the static-cudart guard; `images.yml` started by a dispatch alone, its five steps unconditional and of a fixed shape, building and pushing through `image.sh` with the job's own token, and the Sirius build also with the storage keys, a run image tested with `test_run_tests.py` on the image of the job's cuDF between the two, its disk gate run over fakes, and the reader it is parsed with refusing what it does not read. The embeddings cache over its pinned origins, with a fake curl: CI, GITHUB_ACTIONS and PEACOCK_NO_FETCH refusing before any call; nothing fetched that a full cache holds, and a missing query set fetched from its origin, resumed; through a symlink, the cache beside the link; an unzip killed midway leaving no GloVe text a re-run accepts; and the committed pin naming each artifact once. The calibration bucket's endpoint and region from `AWS_ENDPOINT_URL` and `AWS_REGION`, keeping the old storage when no endpoint is named and refusing an endpoint without a region. `bootstrap-vm.sh` over a fake docker and sudo: what it refuses before its first install, root among it; a `--ref` the clone is not on refused, naming both branches; one `apt-get update` before any install; the machine-wide data directory, `/var/lib/peacock` unless `PEACOCK_DATA_DIR` names another, before any download; the pinned nebius CLI installed when none is on PATH or another version is, a binary of another sha refused naming `NEBIUS_SHA256` and one it cannot download naming its URL, each with nothing installed, and no temp file left by those two or by a failed install; no gh download left by one that fails or a tarball of another sha; the pinned version skipped; superpowers installed where it is absent, from a marketplace copy updated first or added where unknown, updated to the pin from an older version, a project's install at the pin not counted, a marketplace that gives another version refused naming it and the pins to bump, after an install and after an update, and an update that changed nothing, an install that recorded nothing, each failed `claude` step and a record of another shape refused by name; and a whole run: no marker, `DISABLE_AUTOUPDATER=1` in `~/.bashrc` and no `CLAUDE_CONFIG_DIR`, no other script named; the image of the clone's inputs, by its inputs tag, and a clone older than that tag refused; an unpublished one exit 2 naming the `images.yml` dispatch; a pull that fills this machine's disk exit 2 naming `docker system df`, `df -h` and `df -i`; an image of other inputs refused naming each input that differs, and one without the label, a plain build's, naming `image.sh`, both before any run in it; the registry fetched with the clone read-only at `/peacock/tree`; sf1 chosen by generator inputs and generated once, offline, the stage at `/peacock/stage`; the clone's `testdata/<ds>.sf1` linked to it, ignored by git, repointed when the inputs move, and a set of the clone's own, a directory or a link elsewhere, kept and named; the clone's own `third_party/cudf` checked out last and shallow, a rerun after its origin is gone included, under a lock in the clone's git dir with the sf1 links, which a run started while another holds it waits for before making either, a clone whose `.git` is a file included, and one it cannot fetch refused naming the commit after sf1, the tree left as it was; what it writes in the data directory group-writable; two runs at once generating once and fetching in turn. `provision-vm.sh` over a fake ssh and VM: one shared connection per user, a user per key in `authorized_keys` with bash, passwordless sudo and its key, an existing one keeping its own keys and getting bash with no key twice, a key named for the developer joining the login's, and a key with no `<user>@<host>`, with options or for root refused by line before any ssh, every session through it and both closed at the end, the laptop's files and their modes, the developer's user, groups and keys, bootstrap on every run, the GPU key `--gpu-key` names copied to the VM and a missing key or `.pub` refused with no key made, the secrets on ssh's stdin alone, staged in `~/.config/peacock` and removed there after a success and a failure, `nebius.yaml` among them, mode 600 and in no argv, the PAT in no argv and not in the VM's env file, which is the laptop's byte for byte, a missing `nebius.yaml` cut first from a readable `~/.nebius/config.yaml` and then checked and shipped, and that cut's refusal exit 2 with its own message, before any ssh and with nothing kept, a bad argument or a missing env file cutting nothing, `nebius.yaml` checked with the laptop's CLI through `--config` alone, `~/.nebius/config.yaml` at mode 000 where `nebius.yaml` exists, and refused missing where there is no `~/.nebius/config.yaml`, with a profile more or less, with a browser-login profile (naming the service-account recipe), with a key path, unreadable as a list (naming the CLI's version) or with no CLI (naming the installer), before any ssh and with nothing of the CLI's printed, another key in `peacock.env` refused by name, an incomplete env file, a missing git identity and a token it cannot use refused, the env file kept with no CR and a final newline, `--env` naming the laptop's own file too, and its comments skipped, a `--ref` the VM's clone is not on refused, a rerun skipping what is done and writing the sudoers file again, with an `install` that refuses `/dev/stdin` onto a file that exists, as uutils' does on Ubuntu 26.04, without a terminal Claude's login named as a command that works rather than run, `--new-pat` on every VM it reaches, help printed without sed and a bash older than 4.4 refused, by `nebius-profiles.sh` too, a refused connection tried again, six attempts in all, with the root step's stdin whole, and a session that authenticated never run twice. `fetch-sf40.sh` over a fake aws and buckets: the endpoint and region from the env file, the keys in no argv and in no environment but aws's, from a file or stdin, one missing refused; a second run fetching nothing; a short file refetched, a short download refused and not kept; a parquet the manifest does not name, a manifest naming a path, an unknown dataset refused; the aggregate in C order against its pin, a wrong one refused, an unpinned one printed; the pinned aws CLI installed when there is none, a zip of another sha refused. `install-duckdb.sh` over a fake curl: the pinned CLI installed, a zip of another sha or version refused with nothing installed, a failed download named, the pinned version skipped, another replaced, sudo where the prefix is not writable. `run-gpu.sh` over a fake `nebius.sh` and VM: every call through `nebius.sh`, with `--instance-id` and `--profile` as given, none without `--instance-id`, and never `start` or `stop`; its exit 64 as 2, and 69 and 75 passed on; a stale build or run image refused naming the file, `run` too, an unpublished one exit 2 naming the `images.yml` dispatch of its kind, a pull that fills the VM's disk exit 2 naming `docker system df`, `df -h` and `df -i` through `nebius.sh ssh`, a VM found not RUNNING at a pull named so, any ssh that drops, at a pull or at sf1's step, exit 255 naming `nebius.sh status` and `start`, while a command's own 255 on the VM arrives as 254, so nvidia-smi's is the driver query's failure and not a dropped ssh, and another failed pull docker's exit, reading the label without a pull, and a VM without the run image refused as `prepare` first; one read of the run image's ID and labels a run, the run given that ID, a staged binary's too, so a tag moved since is not run; every card's driver held to the image's minimum, and a card past 9.x to the higher of it and the PTX minimum, as 3 naming both versions, a card below compute capability 8.0 as 3, and an answer of another shape, a driver query that fails, named with its exit and answer, one that lists no GPU and a run image without the PTX label refused, `nebius.sh`'s 69 and 75 at that query passed on; admin-only counters as 4 after `update-initramfs`; a second `prepare` writing the profiling conf again under that `install`; the storage keys on stdin alone; `prepare --no-sf40` with no env file, no sf40 and none of Nsight's setup; the images of the tree's inputs, by their inputs tag, and those `PEACOCK_RUN_IMAGE` and `PEACOCK_BUILD_IMAGE` name pulled, checked and run in their place; CI's four calls against nebius-gpu's id with `PEACOCK_TREE_ID=ci`, in `~/peacock/ci/` as container `peacock-ci`, the cleanup's `cancel` finding the run ended and no `.run-gpu-tree` made in the checkout; the cuDF prefix copied once per image, from the ID read with the labels; the install shipped by `--dir`, the staged one by default, a missing one or one without `lib/` or `rust-tests/` refused; the committed testdata shipped, the datasets linked at their absolute paths and mounted at their own, sf40 only when the VM has it; four rsync streams at once, each with zstd, `--partial-dir` and `--checksum`, a failed one retried and resumed, one failing five times exit 1 naming it; symlinks and exec bits kept, a rebuilt file of the same size and second sent, a committed file a run changed restored; `run --detach` returning while the run goes on, and `status` as `none`, `running` with its log's tail, then `exited <code>` with the log kept under the run's stamp; the run's hostname, filter, resume, case timeout, answer switch and the pinned cache's and scan reader's switches passed on when set, a run in progress refused naming `follow`, its exit as the run's; every run, a staged binary's too, held by a runner on the VM with `--init`: a run whose session is killed going on and followed from its first line, Ctrl-C or a TERM on an attached run exit 130 or 143 naming `follow` with the run going on, a TERM to the script alone too, and a dropped ssh exit 1 naming it, `follow` the step after a VM start; a runner judging a staged binary's way only when its caller says so; a runner's start in a dir never shipped making `cpp/install` and `testdata` as the user, so Docker makes no bind's source as root; two runs started at once in one dir starting one, a run waiting, and saying so, while its dir's run is being started, and a run of the boot before a restart or a pid another process took not going, its exited container cleared; `follow` giving an ended run's log and status, and with no run exit 2; `cancel` stopping the container, then removing it, `run-gpu.sh: cancelled` last in the log and `exited 143`, ending a run that waits for the card with no device run, stopping a container its client is still making, removing one a killed runner left, leaving other dirs and another user's run in a container of the same name alone, landing as the runner starts, and saying when nothing goes; a container no runner holds refusing a run and `ship`, naming `cancel`, and another dir's of the same name, ended or with its runner killed, refusing a run and kept, while `ship` beside it ships; one card lock for every dir and user of the VM, mode 666, a waiting run said in its log and `status` as `waiting`; and `create_nsys_profile.sh`'s capture waiting for that lock; results, record, the device's answers and log pulled home; each run's log under its stamp, and its record as `records-<stamp>.tsv` once it ends, cancelled, its container killed or its runner killed, a record of a runner that died kept under its run's stamp and one from before the runner under its time, so the next bench is not refused; `ship`'s stamp holding the VM copy's sha256 of each committed file `pull` brings home and of no file a run wrote, and a failed ship leaving it as it was; `pull` skipping a file the VM has not changed since its stamp, silent whatever its time here, taking each section a run adds to a shipped file, and a file a run wrote before a ship, keeping and naming, exit 1, a file changed here and on the VM, a local record that differs, stamped or not, and, in a dir with no stamp, each file that differs here; `pull --clear` removing from the VM each record and log home with the same sha256, and its `.shipped` line, keeping and naming the rest, never `records.tsv` or the metrics pass's `records-metrics.tsv`, and refused, exit 2 naming `follow`, while a run goes, with nothing synced or touched, a run started while it waits for `run/lock` included, its log kept, while a plain `pull` takes what is home-able; `status` and `follow` of a run whose log was cleared saying so and exiting as its status; a binary staged in `rust-benchmarks/` run by name as the run image's entrypoint with run-tests.sh's environment and no mode word, a filter or `--exact`, judged as run-tests.sh judges (a failed exit, a segfault, no test run), an unstaged name refused on the VM and `--exact` beside a filter before any call; a `prepare` or `pull` sync whose transport drops run again whole; `prepare`'s sf1 generated with the stage at `/peacock/stage`; each VM dir one tree's: the tree's id made at its first claim and kept with its path, and one id across its dirs; another tree of the same name refused its `prepare`, `ship`, `run`, a staged binary's run, `pull`, `pull --clear` and `cancel`, naming `--dir`, with nothing synced, run or touched in the dir and the owner's run going on; a copied tree refused its record, naming the fix, before any call, `status` and `follow` too; a dir from before `.tree` claimed by the first tree to reach it, said once; a fixed `PEACOCK_TREE_ID` shared by two trees, with no record read or written, and an empty or malformed one refused before any call; a record that cannot be made, a dangling link or a directory in its place, refused before any call, and the VM refusing an empty id; and `status` and `follow` claiming nothing. `check-build-image.sh` over the same fakes: the build image of the tree's inputs pulled, then its label read, on the VM, the one `PEACOCK_BUILD_IMAGE` names in its place, and the ref alone printed; one of other inputs or without a label refused; an unpublished one exit 2 naming the `images.yml` dispatch, a full disk exit 2, a dropped ssh exit 255 at the pull or the label's read, and a VM found not RUNNING, each named for what it is, and another failed pull docker's exit naming the dispatch too; none without `--instance-id`. `stage-install.sh` over a fake cargo: four gpu binaries and two release benchmarks, the fused prototype's with `gpu,test-support`, staged from empty and stripped, `--no-release-bench` building neither benchmark and leaving no `rust-benchmarks/`, a failed build named, another image's cuDF refused. `create_nsys_profile.sh --ssh`: every call and rsync through the given command, the two switches exported on the host, and the load breakdown written when the call breakdown refuses the capture; `--cases` a device list's `ok` and `wrong` rows as both passes' cases, the trace pass by name and narrowed by a filter, a missing list refused, and `--device` the records from the device's directory; `--mode` one mode of a two-mode list for both passes, with the merge held to that mode, refused without `--cases`, with `--fused`, or naming a mode the list does not know or no row carries. `--fused`: a capture per batch by `--exact`, in batch order, a batch's derived files beside its record, each batch joined against its own record with the captured run's rows elsewhere, the merge over the batches that joined, a failed capture or join listed in `failed.tsv` while the next batch runs, and a filter, `--cases` or `--device` beside it refused before any call. `bench-each.sh` over a fake `run-gpu.sh` and `nebius.sh`: one process per query in file order, at its mode's lines only and within a device list's `ok` and `wrong` rows; resume, the case timeout and the answer switch on every run, `--dir` to `run-gpu.sh` alone; a failed section kept on a rerun; the device learnt from the section a run kept, by the VM's host, when no pull changes the tree; each run's record set aside by attempt, the VM's cleared by `pull --clear`, with no ssh of its own for records; a record a killed run left, or one a run left unpulled, set aside first; a case's record set aside when its pull stops the run on a file changed on both sides, exit 1; the metrics pass's record never set aside; a run whose ssh dropped followed to its end before the next case; a killed case measured again and exit 1 until it is; a host it cannot reach stopping the run with that exit; bad input, and a run without `--instance-id`, refused before any call. `image-ref.sh` over a fake docker: the local image of the tree's inputs tag before the published one, the published one as its digest, and none, a label of other inputs (each named) or none, naming `image.sh`, and the run image of a build-only version refused; `--ref` holding a given image to the same checks, a 25.02 one for 26.02 refused. `build-test.sh` over a fake docker and cargo: outside the image one `docker run` as the caller, the tree and a worktree's git dir at their own paths, a tree or a worktree's git dir under the image's home refused for a uid other than 1000 before any docker call, and a tree there taken for 1000, the target dir per version and inside the tree, the forwarded variables and `--pass-env` names by name and never by value, `RUNNER_TEMP` mounted when set, a `testdata/` link out of the tree with its target mounted read-only where it points, a relative one resolved from its own directory and one through an alias mounted at the path it names, one into the tree and a directory there given no mount, and a dangling one refused before any docker call, a stale image, found or given, refused before any run, the container with `--init`, `-it` only on a terminal and not for a background job of it, named by tree, version and pid, killed on HUP, INT or TERM with exit 129, 130 or 143, a signal before the container exists included, and one a gone `build-test.sh` left refused, the removed flags each naming what replaced it, and a cpu or gpu build or run in a tree without `third_party/cudf` checked out refused before any docker call; inside, a `--cudf` other than the `PEACOCK_CUDF` the docker run names refused, and any taken when it names none, `/opt/cudf/lib` first on a command's loader path as on `--run`'s, before the caller's, `cpp/build` stamped with its version and one of another version or a host configure refused, the cpu build's C++ then every derived target and the CLI, `--rust-only` leaving `cpp/build` alone, `--gpu --build` as `stage-install.sh`, `--gpu --run` refused naming `run-gpu.sh`, every target run after a failure, a target with no test failed unless a filter excuses it, and a command's exit as the script's. `ssh-retry.sh` over a fake ssh that writes its log, and the real ssh at a closed local port: four attempts, 5, 10 and 20 s apart, each named, while ssh fails before authenticating, or the caller's own attempts and pauses, the last pause repeated and `PEACOCK_SSH_PAUSES` overriding them; a 255 after it, one with nothing logged, a host-key refusal and the command's own status returned at once; `-E`, `-q`, `-S` and `-y`, bundled or after the destination, refused before any attempt, and a command's own flags and `-v` let through; each attempt with a log and a connection of its own, or, with `SSH_RETRY_CONTROL_PATH` set, through the master `ssh_retry_share` opened, retried like any connection and leaving stdin, a session through it that ends in 255 not retried, the real ssh taking its options, and `ssh_retry_unshare` closing it and never failing; a retry's stdin reaching the remote whole; `ssh_retry_up_to` leaving the caller's variable, whatever its name outside the helper's `_sru_` prefix, 1 when the attempt returned had authenticated and 0 otherwise, a refused flag included, and naming its own bound in each retry line; on stderr what plain ssh prints at the caller's log level, but for INFO lines other than the known-hosts warning below INFO; `sync_retry` running a command again on 255 or 30 alone, four times at most. `nebius-profiles.sh` over a fake nebius CLI that keeps its state in the config it is given: editor-eu and eu-west1 cut from four, one key embedded already and one embedded from the file its path names, every call on a temp copy and never the source, the copy mode 600 from the start, a source of 644 included, the file mode 600, a rerun replacing the file; a missing profile, a browser-login (federation) profile under either name, a token's, one whose `auth-type` is empty or another than `service account`, and one lacking either id, each refused naming the service-account recipe, a key path naming no file, a missing source and a failed update, activate or delete refused with nothing left behind, and a TERM, HUP or INT mid-cut, while the CLI is in `update`, `profile list` or `config get`, to the process group or to bash alone, which waits for that CLI, leaving only what was there and dying of that signal, and no CLI naming the laptop's installer and `bootstrap-vm.sh`; the CLI from `~/.nebius/bin` without one on PATH; a profile list of another shape refused naming the CLI's version, never the list, and a version of another shape named `unknown`; only the names and a count printed, of all the CLI says on either stream, and no answer of the CLI's in a `bash -x` trace; the list's parser; and `peacock_nebius_config_checked`, refusing a missing file naming `nebius-profiles.sh`, each extra and missing profile, a key path, and a list it cannot read. The Sirius image (*Sirius on the H100*): built at 26.08 alone, and 26.08 for it alone; its label naming its files and pins; the storage keys as BuildKit secrets, from `peacock.env` for a local build, refused before docker when missing, given to its build alone, mounted in the fetch stage alone and in no argv, output, label or input; a fetch of another sha256 or size installing nothing; `images.yml` running its self-test; the mirror named by its content; Sirius's LICENSE at its commit committed, pinned by its sha256, checked by the build and installed beside the extension. `sirius-bench.py` over a fake DuckDB that writes a Sirius-shaped log: the self-test and each way it fails; every table pinned once, outside the timeout; ten runs and the second-smallest; the answer the `SELECT`'s Arrow result; an error, a hang and a crash each a `failed` row, the next query on a fresh worker that pins again; `--resume` keeping this commit's and host's rows alone; `--list` replacing a narrowed run's own rows and answer tables alone, in the list's order, a query's old answer dropped before it runs, and a file of another commit or host refused; a kept timed row whose answer the database lacks refused, and with no row kept the old answers removed; ten runs timed on a scripted clock; a row of seven fields, the windows beside the walls; each timed run's window between its `timed` and `done` labels, the second-smallest beside the wall's, across midnight by the full stamp, and not an earlier run's, nor that of a query before it that failed with a run still unflushed; a window ended other than `ok`, an unpaired window, a count unlike the runs' and no `done` line in time each a `failed` row, a rebuilt plan kept and noted; a file of another column line kept by no `--resume` and refused by `--list`; `--config` reaching Sirius, and refused beside `--resume`, `--list` or `--self-test`; a warm-up judged without the lines of a query before it that failed with a run still unflushed; a row `ok` only where its own warm-up's log shows GPU execution with `GPU_SCAN` and no fallback, across an older run's log, a rotated file and a crash; the file parsing as the Rust fixture does. `run-sirius.sh prepare` and `run` on the fake VM: prepare after `run-gpu.sh prepare`, the image pulled and the profile shipped, a short disk stopping before the pull, an old driver, other inputs and a VM without sf40 refused; a run held by the runner, in the Sirius image by the ID its labels were read from, needing no install, waiting for the card's lock and waited for; `run-gpu.sh follow`, `cancel`, `status` and `pull` of it; the results a resume keeps and the answers database for `--list` or `--resume` sent and stamped, a newer file on the VM kept and pulled home, one changed on both sides a conflict; a whole run's answers taken over a local database the dir never pulled, the VM's old one and its `.wal` removed first, and a run that writes none leaving the local one; a same-day Sirius log from another dir coming home with the run's lines; its exit 0 or 2 as the runner's, never judged as a staged binary's; a card below the image's minimum refused, exit 3; a dir never shipped left the user's; `run-gpu.sh sirius` and `prepare --sirius` refused naming `run-sirius.sh`; the profile Docker's default and one rule. `bench-sirius.sh` over a fake `run-sirius.sh` and `run-gpu.sh`: `run-sirius.sh … run`, `run-gpu.sh … pull` and the render per dataset, tpch first; each flag reaching the runner; `--query` by ident or stem, with the dataset's whole list as `--list`; a `skipped` list row run like any other; bad input refused and `--dry-run` calling nothing; a failed `run-sirius.sh` or `run-gpu.sh` call stopping the run with its exit. With the images built: each image as a uid it does not know with no network, every library the staged binaries need resolving in the run image, and `run-tests.sh` over fake binaries, in the image `IMAGE` names | [test_image.py](../scripts/env/tests/test_image.py), [test_image_ref.py](../scripts/env/tests/test_image_ref.py), [test_build_test.py](../scripts/env/tests/test_build_test.py), [test_images_workflow.py](../scripts/env/tests/test_images_workflow.py), [test_embeddings.py](../scripts/env/tests/test_embeddings.py), [test_s3.py](../scripts/env/tests/test_s3.py), [test_bootstrap.py](../scripts/env/tests/test_bootstrap.py), [test_provision.py](../scripts/env/tests/test_provision.py), [test_fetch_sf40.py](../scripts/env/tests/test_fetch_sf40.py), [test_install_duckdb.py](../scripts/env/tests/test_install_duckdb.py), [test_run_gpu.py](../scripts/env/tests/test_run_gpu.py), [test_run_gpu_vm.py](../scripts/env/tests/test_run_gpu_vm.py), [test_run_gpu_runs.py](../scripts/env/tests/test_run_gpu_runs.py), [test_run_gpu_records.py](../scripts/env/tests/test_run_gpu_records.py), [test_run_sirius.py](../scripts/env/tests/test_run_sirius.py), [test_check_build_image.py](../scripts/env/tests/test_check_build_image.py), [test_stage_install.py](../scripts/env/tests/test_stage_install.py), [test_run_tests.py](../scripts/env/tests/test_run_tests.py), [test_bench_each.py](../scripts/env/tests/test_bench_each.py), [test_sirius_bench.py](../scripts/env/tests/test_sirius_bench.py), [test_bench_sirius.py](../scripts/env/tests/test_bench_sirius.py), [test_ssh_retry.py](../scripts/env/tests/test_ssh_retry.py), [test_nebius_profiles.py](../scripts/env/tests/test_nebius_profiles.py) | cost-report, five files on the runner; the 35 that need the images, by hand, and `test_run_tests.py` in `images.yml`'s run job | 638 |
| DuckDB benchmark script (Python) | `duckdb_minimal.sh` against the real DuckDB CLI 1.5.4 over the sf1 parquet: a device list's `ok` and `wrong` rows timed in file order, the `skipped` row not, saying once that nothing is verified; the answers one table per query, in DuckDB's row order, under the oracle's integer division; the results file's preamble (version, threads as DuckDB reports them, host, a one-word CPU, the `SELECT 1` floor in whole ms) and its columns, in the shared fixture's shape; tpcds's tables every parquet file; `--answers` without `--cases` or with `--skip-verify`, tpcds without a query set and a missing list refused with nothing written; `--build-only` checking the row counts and timing nothing; the default run's minimal set unchanged. Needs `duckdb` on PATH and the generated sf1 | [test_duckdb_minimal.py](../benchmarks/tests/test_duckdb_minimal.py) | dataset-matrix (25.02 leg) | 10 |
| C++ CPU/FFI unit | decimal binop typing, AST routability, lifecycle, the row-range clamp rule over the same shared case table the Rust clamp reads, the two refusals of the test-only upload symbol, `peacock_handle_duplicate` refused with no plan loaded, a session indexing a node two parents hold once and several roots in order and refusing a plan that sets both `root` and `roots`, and the timing switch — its mode round-trips, the ABI refuses a mode it does not name and a null region buffer with a capacity, and a second harness NVTX push replaces the first rather than nesting; `peacock_key_summary` refused with no plan loaded, and refused for an unknown handle with the session left standing; `TableResult::of`'s two refusals, Final and Single modes refused by name, and a `ColumnRef` resolved by index and name, and `MERGE_M2`'s count type — `INT32` before cuDF 25.06, `INT64` from it, and the type this build's headers pick. The pinned host file cache over a counting `malloc` allocator: a hit reuses the buffer; eviction is least recently used, never of a leased entry, also while another thread reads one; a second reader waits for a fill, and a failed fill wakes its waiters; concurrent fills stay under the capacity; a changed file is reloaded while a reader keeps the old bytes; short and interrupted reads are looped, a short read at EOF is a changed file; a scan that does not fit, a refused allocation and a capacity of 0 read every path, the fallback said once; the default capacity and the cgroup parse; the device classification; the prefill: idempotent, refusing before pinning anything with leases counted against its limit, reloading, evicting, and its `Io` and `Off` outcomes; and the process's cache: `PEACOCK_PINNED_HOST_CACHE_BYTES` a decimal count or refused by name, the environment over the session over the default, nothing pinned without a device or on an integrated one, and the line its first use says. The scan's reader switch, `PEACOCK_SCAN_READER`: unset or `chunked` is the chunked reader, `read_parquet` the whole-file call, any other value refused by name, and the variable read once per process; no GPU needed | [DecimalScale.BinopOutputType](../cpp/tests/cpu/test_executor.cpp), [AstRouting.CudfAstCanEvaluate](../cpp/tests/cpu/test_executor.cpp), [PinnedHostCache.ConcurrentReadAndEviction](../cpp/tests/cpu/test_pinned_host_cache.cpp), [ScanReader.TheSwitchIsReadOnce](../cpp/tests/cpu/test_scan_reader_switch.cpp) | dataset-matrix (`ctest -L cpu`) + shad-gpu | 69 |
| cuDF GPU smoke (C++) | the GPU is alive; the RMM pool reserves the budget the binary declared; `peacock_device_info` names the device, gives the runtime's version, and refuses a null output; the pinned cache's allocator returns host-pinned memory, and a refused `cudaHostAlloc` leaves no CUDA error for cuDF's next read. The two hardcoded-comet partition-id cases are gone: they were a third copy of the lane rule, and the live gate proves the kernel against the production rule instead | [CudfGpu.SequenceSum](../cpp/tests/gpu/test_cudf.cpp), [RmmPool.ReservesTheDeclaredBudget](../cpp/tests/gpu/test_cudf.cpp), [PeacockGpu.DeviceInfoDescribesTheDevice](../cpp/tests/gpu/test_cudf.cpp), [PinnedHostCache.RefusedAllocationClearsTheCudaError](../cpp/tests/gpu/test_cudf.cpp) | shad-gpu | 5 |
| Plan-executor (C++) | hand-built plan IR through the C++ executor, node by node — a join through the session's build, probe and finish, laid out as the wire lays it, its two sides and the `CudfJoin` leaf under one structural union — plus the per-call entry points at their contract edges (row-group override, export range, slice), a scan of no column answering its row count from the footer — whole, one row group, under a limit — and a project of no expression refused, the sqrt arm on both evaluators, a value-form CASE with and without ELSE — the first match winning, a NULL comparand or WHEN never matching — `date_part` answering in the type the wire names for three fields, a merge that emits state rather than a value, the literal arm — a typed null on the AST path, the decimal literal's scaled double, a decimal literal under a cast to `Float64` or `Int64` kept on the AST, every wire type walked through the dispatch, the LIKE guard, `IS [NOT] DISTINCT FROM` against a typed null on each evaluator — and the timed regions: `Off` records none, every entry point opens one per output partition, a second call of one seq counts up, a slice and an export are charged to the node that produced the handle, a handle from before timing was on and an adopted one each refused a charge, an export of no rows opens one too, and collecting drains; and the NVTX switch on its own: ranges without timing record no region. `peacock_handle_duplicate` is four: it allocates nothing and its handle reads the rows after the original is released, either handle is released on its own, an export of the duplicate is charged to the original's producer and the duplicate opens no region, and an unknown handle is refused by number and ends the session. The handle's own rules are ten of these: a slice and a selection share their columns' owners, and five shapes are refused — a table of no columns, a name count that does not match, an ordinal past the columns, a selection of no ordinals, and a column appended at the wrong row count, a slice's string bytes are its own rows' and not its parent's, a scatter's partitions share one table and outlive their siblings and concatenate back to the input, an empty lane is a zero-row slice of no string bytes, two input handles are refused rather than concatenated, a scatter's peak and its requested total are those of partitioning the same input alone, measured with the RMM statistics adaptor over a fixed-width table and a string one; the total is the bound that discriminates on both shapes, since a string column's gather in cuDF already costs more than the copies did and so set the peak all along — and `slice_handle` still owns its rows; and the operator exit paths, nine of these: a bare `ColumnRef` evaluates to a view of the input's own column and allocates nothing, a non-AST predicate allocates no more than the comparison and the filter alone, a fused filter projection no more than the same filter without one, a project of column references nothing at all, a window no more than its own result column, and an aggregate no more than cuDF's groupby — each bound measured on the same input, since a hand formula would bake a cuDF cost into a constant; plus a filter whose projection repeats an ordinal, which answers both columns over one owner, and two that bound a release rather than an allocation, since no allocation bound can see an operator retaining what it should drop: a filter narrowed to one column gives back the dropped column's own bytes, and a project holds its shared column exactly once and frees the rest; and the grouping id's value and width from one key to sixty-four, each width boundary from both sides, and its refusal past them; and an aggregate's init handed no input answering over its declared input's zero-row table, where a merge handed none still refuses; the aggregate's request builder per function and phase, the Welford state with no NULL over an all-NULL group or merge, and a keyless Welford through the builder, with rows and over none, and a `ColumnRef` refused past the width, with no name, or under another column's name; and a date or timestamp ± an interval literal, each expected value DataFusion's: the month-end clamp in a leap and a common year, both ways, a mixed interval at every timestamp unit in the months-days-nanoseconds order, a sub-day part truncated on a date and floored on a timestamp, the interval on the left, a NULL interval, zero rows keeping the type, and any other interval use refused naming #249; a scan from the pinned host cache equal to the path's, column by column, and a prefilled file scanned three times with no fill, fallback or reload, a cached scan that reads the cached bytes and not the file overwritten under it; and the scan's reader: the one-chunk chunked reader equal to `read_parquet` column by column, over every row group and over one, and several chunks from a small limit concatenating to the same table; and `peacock_key_summary`: each signed integer, `DATE32` and timestamp type with a NULL, each unsigned type zero-extended and a `UINT64` above `INT64_MAX`, a `DECIMAL128(38, 4)` past 64 bits, an empty and an all-NULL column, 50 values, 50 and a NULL, 51 values, a refused column with the session and the handle left standing, and the call on a scatter's partition as a region of the scatter at seq 1 | [PlanExecutor.HashJoinNationRegion](../cpp/tests/gpu/test_plan_executor.cpp), [ExitCopies.AProjectOfColumnRefsAllocatesNothing](../cpp/tests/gpu/test_plan_executor.cpp), [test_grouping_id.cpp](../cpp/tests/gpu/test_grouping_id.cpp), [test_aggregate_no_input.cpp](../cpp/tests/gpu/test_aggregate_no_input.cpp), [test_column_refs.cpp](../cpp/tests/gpu/test_column_refs.cpp), [test_aggregate_builder.cpp](../cpp/tests/gpu/test_aggregate_builder.cpp), [test_interval_arithmetic.cpp](../cpp/tests/gpu/test_interval_arithmetic.cpp), [test_pinned_scan.cpp](../cpp/tests/gpu/test_pinned_scan.cpp), [test_scan_reader.cpp](../cpp/tests/gpu/test_scan_reader.cpp), [test_handle_duplicate.cpp](../cpp/tests/gpu/test_handle_duplicate.cpp), [test_key_summary.cpp](../cpp/tests/gpu/test_key_summary.cpp) | shad-gpu | 143 |
| Join session (C++) | the four `peacock_join_*` symbols through the C ABI alone — plan bytes in, Arrow batches up, IPC answers down — over the matrix of [join-rewrite-design.md](tasks/join-rewrite-design.md) §5.6: all nine join types against keys only, a cross residual the AST takes and one it refuses, a residual reading one side alone, a nested loop whose conjuncts are all AST-able, partly so, or not at all, and a cross join; NULL keys on both sides under either `null_equals_null`, many-to-many keys, a composite key with a NULL in its second column; a build that is absent, zero rows or all-NULL keys, a probe that is absent, one batch, or three with a zero-row batch between; a projection absent, crossing sides, or empty and refused. Left and Full pad a NULL-key build row rather than dropping it. Five cases probe three batches with a zero-row batch between, no batch matching what another did, because `matched` is an OR folded across calls and a single batch cannot tell that from the last call's answer — which is the whole of #136. Four properties no answer can show get a case each — hoisting a one-side operand keeps a nested loop off the cross product, bounded by the same join whose condition needs no hoisting plus the build's own bytes; a probe hands its gathered columns over without a copy (#154), its peak bounded by the same cuDF calls on tables of the same shape and its `net` bounded *both* ways, since an upper bound is the only thing that sees a session retaining the batch it consumed; releasing a session, and ending the plan under a live one, give back the build side's own measured bytes; each call opens exactly one region; and the two `size_type` ceilings refuse by name rather than wrapping, asked on sizes because no test host holds a table that big | [JoinSession.LeftPadsEveryBuildRowNoProbeMatchedIncludingANullKey](../cpp/tests/gpu/test_join_session.cpp), [JoinSession.HoistingKeepsANestedLoopOffTheCrossProduct](../cpp/tests/gpu/test_join_session.cpp) | shad-gpu | 56 |
| TPC-H sf40 bare-cuDF (C++) | hand-written cuDF pipelines vs DuckDB sf40; the benchmark vehicle | [TpchSf40.Q1GroupByAggregates](../cpp/tests/gpu/test_tpch.cpp), [Q3JoinsGroupByTopN](../cpp/tests/gpu/test_tpch.cpp) | manual: shad-gpu alone, which holds sf40 and is down; `run-gpu.sh` skips it | 4 |
| TPC-H+V sf40 bare-cuDF (C++) | the same for the vector-embedding queries | [TpchSf40.Q11VectorBruteForce](../cpp/tests/gpu/test_tpchv.cpp) | manual: shad-gpu alone, which holds sf40 and is down; `run-gpu.sh` skips it | 4 |
| TPC-H sf40 streamed (C++) | the same four queries and the same DuckDB goldens with nothing held resident — a chunked reader under a byte budget, so it answers whether the query fits rather than how fast the operators are | [TpchSf40Streamed.Q1Streamed](../cpp/tests/gpu/test_tpch_streamed.cpp) | manual | 4 |
| Per-operator cuDF timings (C++) | one operator at a time over real sf40 columns, so a query cost reads as a sum of parts; asserts row counts only, so a benchmark cannot time an empty column | [CudfNodes.OperatorTimings](../cpp/tests/gpu/test_cudf_nodes.cpp) | manual | 1 |
| Multi-GPU TPC-H (C++) | WorkerPool, hash_shuffle, per-device RMM pools across GPUs | [TpchSf40.Q3MultiGpu](../cpp/tests/gpu/test_multi_gpu_tpch.cpp) | manual, 2gpu | 4 |
| Multi-GPU TPC-H+V (C++) | the same for the vector queries | [TpchSf40.Q10VectorCustomerTopNMultiGpu](../cpp/tests/gpu/test_multi_gpu_tpchv.cpp) | manual, 2gpu | 4 |
| Multi-GPU basics (C++) | device-local streams + destruction on the owning worker | [BasicMultiGpu.CudfAndCuvsAcrossTwoGpus](../cpp/tests/gpu/test_basic_multi_gpu.cpp) | manual, 2gpu | 1 |
| Dataset validators (Python) | row counts / clustering / embedding stats over whatever dataset they are pointed at; each check tags itself `EXHAUSTIVE` or `SAMPLED` | [validate_tpch.py](../scripts/validate_tpch.py), [check_s3_datasets.py](../scripts/check_s3_datasets.py) | dataset-matrix (sf1) · validate-large (sf40/sf200) | n/a¹ |

¹ Data-driven — the check count depends on the dataset and SF, so these are excluded from
the total above. Everything else in the repo that can be enumerated as a test case is counted.

Notes

- A mode is one of the five `tp<N>-<sizing>` shapes. A `corpus_query!` line declares
  which of them a query is correct at, per engine, and whether the device run is
  schema-validated; the mode name is the golden's name;
  the tier (`mini`) is the budget those plans are priced at, and it rides in the execution
  goldens' filenames so a budget and a filename cannot name different tiers.
- Execution goldens are per mode, not per query: `<mode>-<tier>.cpu.txt` with a
  `== <query>` section each, the derived `.cost.txt` beside it, and `<tier>.result.txt`
  for the answers. A device run reads the cpu's sections read-only. Result validation is
  `golden(sort|no_sort, exact|approx_std)` | `live_cpu` on the device,
  `data_fusion(sort, exact|approx)` | `data_fusion_subset` | `data_fusion_disabled` against
  DataFusion, and `duckdb(sort|no_sort, exact|approx|rel(<tol>, "<column>", …)[, date("<column>",
  …)][, gpu: fingerprint])` | `duckdb_fingerprint` | `duckdb_none` against DuckDB. The first argument says whether
  both answers are sorted before comparing. `exact` is every cell equal; DuckDB's `approx` is a
  decimal within one unit in our last place and a float within 1e-11 relative, DataFusion's 1e-12
  relative, and `approx_std` 1e-11 relative on every numeric cell. `rel` holds the named columns
  to its tolerance relative to the larger magnitude, for a known numeric divergence, and takes no
  ticket; `date` compares the named columns' DuckDB timestamps by their date part. `gpu:
  fingerprint` compares the device's sections by fingerprint, for a query whose device rendering
  alone crosses the cap, and leaves the cpu's under the rest of the spelling. Neither side falls
  back silently: a fingerprinted device section without the part fails, and so does one holding
  rows with it. Columns are
  named as our result header prints them. Each grammar is held to the lines by an `ALL` or
  `FACETS` test, so a value nothing uses is deleted rather than carried.
- **Row order is compared for an `ORDER BY` query.** The cpu at its authoring mode: its
  rendering equals the committed section text for text, and that section meets DuckDB's by the
  answer rule, except under `duckdb_fingerprint`. The device at every mode through
  `golden(no_sort, …)`, and against DuckDB as of the last recording of `gpu-result.txt`, except
  under `gpu: fingerprint` (tpcds q2), whose fingerprint carries no order. The written cells'
  other four cpu modes are compared through `data_fusion` only, and `live_cpu` compares as a
  multiset, so both stay order-blind; the `opt` cells compare every mode's order with the committed
  answer by the rule, all five modes green with `filters` on.
  **The answer rule** (#306, `test_support/answer_rule.rs`): the query's `ORDER BY` keys come
  from DataFusion's plan at one partition, the topmost sort's, each mapped through the projections
  above it to an output column (sf40 lines take them planned at sf1). The key tuples must match
  row by row and the rows tied on them as a multiset, NULL keys tying; the run at a sort's `fetch`
  cut is held by its keys and count only. A key outside the output compares the rows in
  sequence. An unordered `LIMIT` is held by its count, or as a multiset where the answer is
  shorter than the `fetch` and nothing is skipped. Cells compare under the line's class, exact or
  `approx_std`'s 1e-11. `sort` lines keep `same_multiset`.
- The crate has no doctest today, so `--doc` runs nothing. The gap #128 names is still open:
  no CI step passes it and the meta guard enumerates only `--test` targets plus `--lib`, so
  the first doctest written would be unrun with nothing saying so.

## Datasets

Host columns are audited, not assumed: they say whether the bytes were actually found
there (`ls` + `sha256sum`, 2026-08-05). tpch.minimal and pbench.sf1 are in git; everything
else is generated or fetched per host. S3 is Nebius object storage, endpoint
`https://storage.eu-north1.nebius.cloud:443`. It accepts region `eu-north-1` and `eu-north1`
alike; both were checked against it. `scripts/lib/calibration-bucket.sh` takes the endpoint and
region from `AWS_ENDPOINT_URL` and `AWS_REGION` (`scripts/lib/s3.sh`). `upload_datasets.sh` and `check_s3_datasets.py` still name the
endpoint themselves. With `AWS_ENDPOINT_URL` unset, the calibration bucket uses the endpoint and
region above, for `build-test-shadgpu.sh`.

| Dataset | Shape | <sub>local</sub> | <sub>verda</sub> | <sub>shad-gpu</sub> | <sub>nebius-h100</sub> | <sub>nebius-cpu128</sub> | S3 bucket | Used by |
|---|---|:-:|:-:|:-:|:-:|:-:|---|---|
| tpch.minimal | 5 tables, 19 MB, git-committed | ✓ | ✓ | ✓ |  |  | — | C++ plan tests, plan serializer, node executor |
| pbench.sf1 | 5 tables, 588 KB, git-committed | ✓ | ✓ | ✓ |  |  | — | plan + CPU corpus subsets, the join-rewrite chain's shapes |
| TPC-H+V sf1, external vectors | 8 tables, 987 MB; GloVe 100-d + DEEP1B 96-d | ✓ | ✓ | ✓ |  |  | — | most CPU/GPU rust tests |
| TPC-H+V sf1, synthetic vectors | same tables, hash-generated FLOAT[8] | — | — | — |  |  | — | CI only — regenerated every run |
| TPC-DS sf1 | 24 tables, 764 MB | ✓ | ✓ | ✓ |  |  | — | plan + CPU + GPU subsets |
| TPC-H+V sf40 | 8 tables, 40 GB | — | — | ✓ | ✓ | ✓ | `tpch-sf40` | `peacock_tpch(v)_tests`, `peacock_gpu_benchmarks`, multi-GPU (manual) |
| TPC-DS sf40 | 24 tables, 15.8 GB | — | — | ✓ | ✓ | ✓ | `tpcds-sf40` | `peacock_gpu_benchmarks` |
| TPC-DS sf200 | 24 tables, 80 GB | — | — | ✓ |  |  | `tpcds-sf200` | no tests — S3 check, validate-large |
| TPC-H sf200 | not generated yet | — | — | — |  |  | `tpch-sf200` | nothing yet |
| embeddings cache | 1.8 GB local / 129 GB shad-gpu | ✓ | — | ✓ |  |  | — | generator input, not a test input |
| calibration record | the sf40 benchmark run's per-call rows, a file per dataset: tpch 254 thousand, 26 MB; tpcds 1,060, 106 kB | — | — | — |  |  | `calibration` | `test_call_cost_measured`, `plot.py` |

Paths: `testdata/{tpch.minimal,pbench.sf1,tpch.sf1,tpcds.sf1,embeddings-cache}`; sf40 and sf200 live
outside the repo on shad-gpu, under `/home/info/peacock-datasets/testdata/`. The two Nebius
columns track sf40 alone. `fetch-sf40.sh` puts both sets in `/var/lib/peacock/<dataset>/` there
("Build and run", "What a VM holds"). Each ✓ there is a fetch checked against both pins, on 2026-11-04. **+V** means
the TPC-H tables carry vector columns — `part.p_text_embedding` and
`partsupp.ps_image_embedding` + `ps_text_embedding`; TPC-DS does not have embeddings.

The three sf1-class datasets are byte-identical on all three hosts (aggregate parquet
sha256 matches local). Notes on the rows above:

- **The sf1 parquet is generated** in the build image, by its DuckDB:
  `scripts/build-test.sh -- testdata/generate_testdata.sh --bench tpch`, then `--bench tpcds`.
  `/tpch.sf*` and `/tpcds.sf*` are gitignored (on a VM, links to the machine's set), so CI
  regenerates them every run. That is why the two sf1 rows differ: `--embeddings synthetic` is the
  default, so a vector query in CI runs against hash-generated FLOAT[8], not the vectors a dev
  host has.
- **pbench is the exception, and is committed** — `testdata/generate_pbench.sh` writes it from
  `testdata/pbench/gen.sql`, and dataset-matrix runs `generate_pbench.sh --check` rather than
  regenerating, so the bytes under review are the bytes the tests read. It is in no S3 bucket, and
  `check_s3_datasets.py` and `dataset_checks.py` key on the tpch and tpcds table specs, so neither
  sees it. A dataset this small is committed because its point is the values in it — NULL keys on
  both sides, every hashable key type, skew, empty sides — and a regenerated one would let those
  move without a diff.
- **The embeddings cache is a per-host intermediate and is NOT syncable.**
  `fetch_embeddings.sh` fetches it from the origins by hand only: CI, GITHUB_ACTIONS and
  PEACOCK_NO_FETCH refuse it. The check is on the environment, not the host, so a manual run on shad-gpu passes, and automation that shells into a host sets
  PEACOCK_NO_FETCH=1. Regenerate it where you need it, or ship the augmented parquet instead.
- `testdata/embeddings.sha256`, committed, pins the four files `fetch_embeddings.sh` checks.
- **The calibration record is fetched, not generated**, and fetched where it is used, so no host
  column holds it. Objects are keyed by device and content,
  `<device>/<dataset>.sf<sf>/<sha256>.tsv`, and never replaced. The H200's predate devices and
  are `<dataset>.sf<sf>/<sha256>.tsv` until [#226](tickets/benchmarks.md#t226) moves them.
  `testdata/calibration/records.sha256`, committed, names the sha256 each device's dataset tree
  was measured beside. `scripts/calibration/fetch_record.sh tpch.sf40` fetches the H200's object
  into `testdata/calibration/tpch.sf40/records.tsv` and checks its sha256;
  `fetch_record.sh <device>/tpch.sf40` fetches another device's into
  `calibration/<device>/tpch.sf40/`. The aws CLI it runs is `$AWS`, `aws` by default: on shad-gpu `/home/info/bin/aws` with credentials in `~/.aws`; in
  CI the build image's, the `S3_*` secrets passed by name (`exec-model-corpus.yml`'s call-cost job); a dev box without credentials runs it on
  shad-gpu, `AWS=/home/info/bin/aws scripts/calibration/fetch_record.sh --ssh shad-gpu tpch.sf40`.
  Two scripts write the bucket: `build-test-shadgpu.sh --pull-benchmarks` through shad-gpu, and
  `scripts/calibration/publish_record.sh` from dev, with the keys from `peacock.env`.
- **sf40 lives on shad-gpu**, and `fetch-sf40.sh` fetches it to nebius-h100 and nebius-cpu128.
  tpch.sf40's aggregate is
  `d9e4a8fe74e1923fc6f5fc47c0fc4b20d7d4e55b82e0a94090e2e37071bb8713`. It was pinned from the CPU
  VM's fetch, and the H100's own fetch matched it.
  CI's `gpu-tests` runs on the L40S and reads no sf40; the sf40 goldens are committed (see
  below), so a comparison never touches 40 GB.
- **tpcds sf40 is the benchmark's alone**: no test tier reads it, only the s3-datasets check
  (`check_s3_datasets.py`) checks its bucket, `tpcds-sf40`. It is made by `generate_testdata.sh
  --bench tpcds --sf 40` (DuckDB 1.5.4, one thread). On shad-gpu: 9 min 41 s, peak RSS 60 GiB,
  nothing spilled. With 62 GB of RAM DuckDB holds about 50 GiB and spills the rest to its temp
  directory (8 GB at most): 14 min 37 s, peak RSS 50.5 GiB, 15.8 GB of parquet. Single-threaded
  with total-order sorts, the bytes follow from the script and DuckDB alone; the bucket's copy is
  published by `upload_datasets.sh tpcds.sf40`, and the sha256 of its 24 files, sorted, sums to
  `58610fc16152a12ea9769d645a6e72a4e03002e2498ec8d357862fcbd9bebb36` (`sha256sum *.parquet | sha256sum`). The benchmark run links
  each sf40 dataset the case list names into its testdata, as it does tpch's.

## Golden files

All goldens are committed, under `testdata/goldens/`: `tpch.sf1` (81 files), `tpcds.sf1`
(132), `pbench.sf1` (33), `tpch.sf40` (19), `tpcds.sf40` (3), plus `recipe-payloads.txt` at the top, the recipe
payloads with a digest each. pbench's 33 are the five `.plans.txt`, the five `-mini.cpu.txt`, the
five `-mini.cost.txt`, the fifteen `opt` files (*Opt cells*), `mini.result.txt`, `duckdb-result.txt`
and `gpu-result.txt`: `gen_duckdb_cost.sh`
profiles tpch and tpcds only, so it has no per-query DuckDB cost oracle. Most of each sf1 count is the
per-query DuckDB cost oracle (48 + 99), one per query file; the engine's own are 31 apiece, one plan,
one execution and one `opt` set per mode. Outside that bucket sits one file per engine that answers:
`duckdb-result.txt` and `gpu-result.txt` in all three sf1 dirs, every one of them now having a device
cell on. The committed DuckDB profile inputs live beside them in `testdata/duckdb-profiles/{tpch,tpcds}`
(48 + 99) and `testdata/duckdb-dynfilters/{tpch,tpcds}` (48 + 99), and the per-column statistics
sidecars (NDV, strings' mean length) in `testdata/stats/` (*Table statistics* below). The
prototype's goldens live in its own tree, `scripts/exec_model/testdata/goldens/<bench>/`, and its reference — each stage
of the optimizer's port priced as the engine prices it — in
`scripts/exec_model/testdata/reference/<bench>/<stage>/`.

The generator scripts live in `testdata/`.

| Golden | Produced by | Depends on | Asserted by |
|---|---|---|---|
| `<mode>.plans.txt` | `planner::tests::plan_goldens` (in `--lib`) with `UPDATE_CANONICAL=1` | sf1 parquet — row-group counts and per-column bytes decide `partition_groups` and the lane rules | the plan golden tiers, section by section |
| `recipe-payloads.txt` | `planner::tests::plan_goldens` with `UPDATE_CANONICAL=1`<br>**and** `PEACOCK_REWRITE_RECIPE_BYTES=1` | sf1 parquet, and a fixed `/tmp` symlink for the testdata root — without it the payloads carry this machine's paths and so does the digest | <sub>the_payload_golden_carries_<br>what_each_call_hands_the_executor</sub> |
| `<mode>-<tier>.cpu.txt` | the corpus cpu tier under `UPDATE_CANONICAL=1` (merge and prune) or `PCK_UPDATE_SECTIONS=1` (merge only) — never the GPU | sf1 parquet; one file per mode, a `== <query>` section each | the corpus cpu tier writes and verifies; the device tier verifies read-only |
| `<mode>-<tier>.cost.txt` | derived from the sibling `.cpu.txt` **section**, × `cost_model.conf` | that `.cpu.txt`, `cost_model.conf` | the corpus cpu tier + `test_cost_model`, which re-derives every section independently |
| `<mode>-<tier>.<v>.cpu.txt`, `.<v>.cost.txt`, `.<v>.decisions.txt` | a variant `v`'s cpu cells (`cpu_opt_…` for `opt`), under the same two variables; the cost derived as the written one's, the decisions the run's log | sf1 parquet and the variant's knobs; the sections and markers are the written `.cpu.txt`'s | the variant's cpu cells write and verify, its device cells verify read-only; `test_cost_model`; cost-report's bytes and coverage checks; `test_corpus_goldens`' node-line and stage F checks, while `filters` is the one switch on |
| `<tier>.result.txt` | the last mode a query declares, under either variable; a run without that mode leaves the section alone. Its rows are in engine order where the line's row order is `no_sort` — its `duckdb(…)`'s where that compares rows, else its `golden(…)`'s — and sorted otherwise; `gpu-result.txt` follows the same rule. Over the 262144-byte cap the section holds a **fingerprint** instead of its rows | sf1 parquet; one section per query, its `mode=` line naming the author | the corpus cpu tier; the device tier where `gpu_oracle` names a golden (`golden(sort|no_sort, exact|approx_std)`; `live_cpu` reads none); the DuckDB `duckdb_<ds>_<q>` cases; `the_registry_stored_column_matches_the_goldens_in_both_directions` |
| `<q>.duckdb_cost.txt` | `gen_duckdb_cost.sh --gen`<br>(DuckDB 1.5.4, `threads=1`, pyarrow 19.0.1) | committed pass-1 profiles ∩ pass-2 dynamic-filter bounds ∩ parquet row-group stats | the cost-report widget (directional signal); `every_registry_query_has_a_duckdb_cost` asserts each tpch and tpcds registry query has one |
| `duckdb-result.txt` | `testdata/duckdb_result.py`<br>(DuckDB 1.5.4, `threads=1`); timestamps rendered as arrow-rs prints them, rows sorted or in DuckDB's order where the registry's `duckdb_oracle` says `no_sort`, and a **fingerprint** over the cap. At sf40, `--dataset <ds> --sf 40 --answers <db>` renders the tables `duckdb_minimal.sh --answers` stored, one per query, by the same rules; a query with no table is `failed: no answer recorded` | sf1 parquet, the query text in `<bench>-queries/`; at sf40 the answers database | `test_cpu_corpus`'s `duckdb_<ds>_<q>` cases, per the line's `duckdb_oracle`; `the_registry_stored_column_matches_the_goldens_in_both_directions` |
| `gpu-result.txt` | the corpus **device** tier under `PCK_WRITE_GPU_RESULT=1`, **before** it asserts, so an answer the cpu rejects is still recorded; one section per (query, mode), a fingerprint over the cap; `--pull-results` brings it home. At sf40 the benchmark under the same variable, its chosen run's answer, which `run-gpu.sh pull` brings home. A record, never an authority | sf1 parquet, the device's cuDF — the committed file holds cuDF 25.02's answers and says so in a `cudf=` first line, read from `$CUDF_ROOT`'s `version_config.hpp` at build time. It was recorded on nebius-gpu's L40S, not shad-gpu, which was down; the stamp carries the cuDF and not the card, so a regenerator on a third card has only this sentence to tell it the baseline moved. `PCK_WRITE_GPU_RESULT=<v>` writes `gpu-result-<v>.txt` beside it, gitignored | the `duckdb_gpu_<ds>_<q>_<mode>` cases , `every_enabled_device_cell_has_its_gpu_result_section_and_no_other` and `the_registry_stored_column_matches_the_goldens_in_both_directions`; at sf40, `every_sf40_device_answer_meets_duckdb` |
| `stats/<bench>.sf<N>.json` | `peacockdb analyze testdata/<bench>.sf<N> --exact`, sf1 only | the parquet's flat columns and the benchmark's `.composites`. Each table records its rows and the sha256 of its footer's statistics text (rows, NULL count, min, max per flat column and row group); the catalog refuses a table whose statistics moved. Data can change with none of them moving, so only a recount catches every stale NDV. Vector columns are left out, so both `--embeddings` modes give one file | `stats::tests::recount` counts it again in the cpu rung; `test_stats_embeddings` from external embeddings, by hand |
| `stats/<bench>.sf<N>.hll.json` | `peacockdb analyze testdata/<bench>.sf<N>`: exact up to 65,536 values, HyperLogLog above, held between the footers' bounds | as the exact file | at sf1 `stats::tests::recount`, byte for byte and within 2.1 % of the exact file; at sf40 the `s3-datasets` job, each table's fingerprint against the bucket's footers |
| `stats/<bench>.composites` | by hand, or `analyze --asked <decision log>`, which inserts the sets the estimator asked for | — | `test_stats.py` in cost-report: every committed sidecar's sets are its benchmark's list |
| `stats/<bench>.sf<N>.samples` | `peacockdb analyze testdata/<bench>.sf<N>`, beside the sidecar it writes, sf1 only | the parquet's top-level string columns: per column its NULL share in parts per million and 1,024 values at fixed positions, every row of a smaller table; the same data gives the same file | read by the engine's estimate (`stats::Samples`) and by the reference's stages F, O, OF, OPF and stop, whose estimates take a `LIKE` from it (q20's condition), its digest among their inputs; `stats::tests::samples` writes the three again from the data byte for byte in the cpu rung, and `cli` pbench's through the CLI |
| `<bench>/tp1-single.cardinality.txt`, in `scripts/exec_model/testdata/goldens/` | `test_cardinality_corpus.py` with `UPDATE_CANONICAL=1` | the plan golden, `tp1-single-mini.cpu.txt`, the stats sidecar and the sf1 footers, `optimizer/cardinality.py`. One line per join: its estimate, its rows in the engine's run, the q-error | `test_cardinality_corpus` in dataset-matrix, the whole file |
| `<bench>/<mode>.cpu.txt`, `<mode>.optimizer.txt`, `<mode>.plandiff.txt`, `<mode>.costs.txt` and `<mode>.optimizer.md`, in `scripts/exec_model/testdata/goldens/` | `scripts/exec_model/run.py`; with `--query` it rewrites only its own sections | the plan golden, the sf1 tables and sidecar, the whole optimizer, `cost_model.conf`, and pandas' byte counts. A `== <query>` section each: the optimized run in the `.cpu.txt` format plus each clustered join's `mj=`, what each rule did, the plan's diff, and both runs priced by the engine's cost function with the rules counted. The page has a `## <query>` section each, from the same report as `.optimizer.txt`: each cluster's successive orders and the dynamic filters. `.costs.txt` is not a function of the `.cpu.txt` beside it: it prices the planned run, the probe plans and the stopped runs too | nothing: generation only |
| `<bench>/<stage>/<mode>.cpu.txt` (written), `.ordered.txt` and `.survivors.txt` (F, O, OF, OPF) and `<mode>.costs.txt`, `inputs.txt`, in `scripts/exec_model/testdata/reference/` | `scripts/exec_model/run.py --reference [--stage <stage>]`, one stage per run, `written` by default, resuming over every section whose recorded inputs stand; `--query` makes its sections again whatever they record. `differences.txt` beside them is kept by hand | the plan golden's section, the sidecar's counts (rows, NDVs, mean lengths, composites; not the footers' hash or a count's method), `cost_model.conf`'s categories, for F, O, OF, OPF and stop the `.samples` file, and the section of the stage it is made over, and for OPF and stop the sections of the stage whose run they reuse (OF's, OPF's), digested per section in `inputs.txt` with the code's digest beside them (not an input); the sf1 tables and DuckDB's `duckdb-result.txt`, which each answer is held to. Stage `written` is the written plan run under `Fidelity.ENGINE`: the engine's widths, lane hash and empty cases. It orders nothing, so the switch's rounding and numbering are not reached from it. `.costs.txt` has the goldens' five lines and `pandas`, the same runs in pandas' bytes. Stages F (five modes), O (`tp1-single`) and OF (five modes) are made over `written`, its run their `planned` line, with no replan: F the filters in flight on the written plan, O the order under rule R, q20's condition and the guard, OF both; their `fired` line counts filters, pruned scans, reordered and walled clusters and guard reverts. OPF (five modes) is O with the builds O lost run first under the bound, their pruning and figures, O again and filters in flight, OF's run where nothing runs first or the pre-runs leave O's plan, then paying them, its pre-runs on `probes` and counted in `fired`; stop (five modes, `.costs.txt` alone) is OPF replanned at a build more than twice off, OPF's run where none is and nothing ran first, its stopped runs on `stopped` and counted in `fired` | the cheap tier: `test_reference.py` red on a stale section, `test_reference_cost.py` holding `written` to the engine's `-mini.cpu.txt` per node less each side's batch overhead and per lane; dataset-matrix: `test_reference_corpus.py`, a sample byte for byte and a stopped stage resumed; `test_reference_stages.py`, a sample of each stage byte for byte and every `.ordered.txt` section made again at plan time (the drift test); `test_reference_probe.py`, a sample of OPF and of stop byte for byte. The Rust tests that read stage F, compiled in: `every_opt_cost_is_stage_f_s` and `no_fewer_filters_fire_than_in_stage_f` (`test_corpus_goldens`), `the_compiled_reference_holds_stage_f_s_counts` (`--lib`), and parity in the tpch and tpcds `cpu_opt_` cells of `test_cpu_corpus` |
| `cost_report.html`, in `scripts/exec_model/testdata/goldens/` | `run.py` at the end of every run, or `scripts/exec_model/cost_report.py` alone; committed with relative links | every `<bench>/<mode>.costs.txt` and `.optimizer.txt` beside it, the engine's `-mini.cost.txt` and the `<q>.duckdb_cost.txt` | the cost-report job renders it again with `--sha`, its links at the commit, and on master publishes it at `join-optimizer/` |
| `benchmark-report.html` | `the_benchmark_report_matches_the_trees` in `test_corpus_goldens` with `UPDATE_CANONICAL=1`, published by rename | every device tree under `testdata/benchmark-results/` and its `cases.csv`, and its fused files; the registry's row order, which is the main list's | that test, byte for byte |
| `benchmarks.csv` | the same test and run as `benchmark-report.html`, beside it | the same trees: every result the page holds but the fused batches, one row each (*The page*) | that test, byte for byte |
| `benchmark-results/h100-80gb-hbm3/<ds>.sf40/sirius.tsv` | `bench-sirius.sh` on the H100 (*Sirius on the H100*); `every_sf40_sirius_status_meets_its_answer` with `UPDATE_CANONICAL=1` sets each timed row's status | the Sirius image, the sf40 parquet, the H100's `cases.csv` | that test, against the answers; `parse_sirius_results` refuses a malformed file |
| `<ds>.sf40/sirius-result.txt` | `bench-sirius.sh`'s render at home: `duckdb_result.py --dataset <ds> --sf 40 --answers testdata/calibration/sirius/<ds>.sf40/answers.duckdb --out …`, in the build image | the Sirius runner's answers database, rendered by `duckdb-result.txt`'s rules | `every_sf40_sirius_status_meets_its_answer`, against `duckdb-result.txt` |
| `peacockdb-core/tests/common/corpus_benchmark_cases.inc` (source, not testdata) | `the_benchmark_cases_follow_the_registry` in `test_corpus_goldens` with `UPDATE_CANONICAL=1`, published by rename | `testdata/cost-registry.csv`'s `gpu_*` columns, tpch and tpcds rows, timed at sf40 | that test, byte for byte |
| `tpch.sf40/duckdb_<q>.csv`, `.count.csv` | `gen_duckdb_goldens.sh --sf 40`<br>on shad-gpu | sf40 parquet, query text from `tpch_query_sql.sh` | `peacock_tpch_tests` / `peacock_tpchv_tests` |

How they hang together — parquet at the top, goldens derived left to right:

```
testdata/{tpch,tpcds}-queries/*.sql        testdata/pbench/gen.sql
        │                                         │
        └── generate_testdata.sh                  └── generate_pbench.sh
              (DuckDB, --embeddings                     (DuckDB; CI runs --check
               synthetic|external)                        and never regenerates)
                 ▼                                         ▼
        tpch.sf1 / tpcds.sf1   (parquet, gitignored)   pbench.sf1  (parquet, committed)
          │
          │   all three feed every branch below, except the duckdb_cost
          │   one: pbench's queries are named rather than qN
          │
          ├── planner::tests::plan_goldens (--lib), UPDATE_CANONICAL=1
          │     ├──► <mode>.plans.txt
          │     └──► recipe-payloads.txt  [also needs PEACOCK_REWRITE_RECIPE_BYTES=1,
          │                                   and the fixed /tmp symlink]
          │
          ├── the corpus cpu tier, UPDATE_CANONICAL=1   (the author; a device never writes)
          │     ├──► <mode>-<tier>.cpu.txt        (a == <query> section each)
          │     │       └──× cost_model.conf ──► <mode>-<tier>.cost.txt
          │     ├──► <tier>.result.txt   (one section per query, from its last mode; over
          │     │         │               256 KB a fingerprint, asserted like the rows it stands for)
          │     │         ▼  read-only, never written
          │     └── its opt cells (cpu_opt_…): <mode>-<tier>.opt.{cpu,cost,decisions}.txt, the
          │           answer held to <tier>.result.txt by the answer rule, no result section
          │     the corpus device tier (test_gpu_corpus, the L40S)
          │       ├── <mode>-<tier>.cpu.txt, .cost.txt ──► every device cell, per node
          │       ├── <tier>.result.txt ──► the device's answer, per gpu_oracle:
          │       │     golden(sort, exact)     text for text, both sides' rows sorted
          │       │     golden(no_sort, …)      by the answer rule, in engine order
          │       │     golden(…, approx_std)   numeric cells within 1e-11
          │       │     live_cpu                not read: a cpu run at the same mode instead,
          │       │                             for a query whose section holds no rows
          │       └──► gpu-result.txt   only under PCK_WRITE_GPU_RESULT=1, before asserting:
          │                              a cudf= line, then one section per (query, mode), a
          │                              fingerprint over the cap; run-gpu.sh pull brings it
          │                              home; a record, never an authority (=<v>:
          │                              gpu-result-<v>.txt, gitignored)
          │
          ├── duckdb_result.py  (DuckDB 1.5.4, threads=1; timestamps as arrow-rs renders them)
          │     └──► duckdb-result.txt   (one section per query; a fingerprint over the cap)
          │           at sf40: --sf 40 --answers <db>, the tables duckdb_minimal.sh stored on
          │           the 128-core VM ──► <ds>.sf40/duckdb-result.txt
          │
          │   test_cpu_corpus, rust-only (CI), per the line's duckdb_oracle
          │   (exact | approx | rel | date | gpu: fingerprint | fingerprint | none):
          │     duckdb_<ds>_<q>             <tier>.result.txt ↔ duckdb-result.txt
          │     duckdb_gpu_<ds>_<q>_<mode>  gpu-result.txt   ↔ duckdb-result.txt
          │     coverage   every enabled device cell has its gpu-result section, and no other;
          │                and the committed file's cudf= line is 25.02's
          │     every_sf40_device_answer_meets_duckdb   at sf40, per the H100's cases.csv row:
          │                <ds>.sf40/gpu-result.txt ↔ <ds>.sf40/duckdb-result.txt
          │
          ├── peacockdb analyze --exact ──► stats/<bench>.sf1.json   (NDV, string length; committed)
          │     └── test_cardinality_corpus.py, UPDATE_CANONICAL=1, with tp1-single's
          │         .plans.txt and -mini.cpu.txt
          │           └──► scripts/exec_model/testdata/goldens/<bench>/tp1-single.cardinality.txt
          ├── peacockdb analyze ──► stats/<bench>.sf1.samples   (string columns' samples; committed)
          │
          ├── scripts/exec_model/run.py, with each <mode>.plans.txt, the sidecar and cost_model.conf
          │     └──► scripts/exec_model/testdata/goldens/<bench>/<mode>.cpu.txt, .optimizer.txt, .plandiff.txt, .costs.txt, .optimizer.md
          │           └── with each -mini.cost.txt and <q>.duckdb_cost.txt
          │                 └──► scripts/exec_model/testdata/goldens/cost_report.html
          │
          ├── scripts/exec_model/run.py --reference --stage written, with each <mode>.plans.txt,
          │   the sidecar, cost_model.conf and duckdb-result.txt
          │     └──► scripts/exec_model/testdata/reference/<bench>/written/<mode>.cpu.txt, .costs.txt, inputs.txt
          │           (held to each -mini.cpu.txt by test_reference_cost.py)
          │     └── --stage F, O, OF over it (each with stats/<bench>.sf1.samples)
          │           └──► scripts/exec_model/testdata/reference/<bench>/<stage>/<mode>.ordered.txt, .survivors.txt, .costs.txt
          │                 └── --stage OPF over OF, then --stage stop over OPF
          │                       └──► reference/<bench>/OPF/<mode>.ordered.txt, .survivors.txt, .costs.txt; stop/<mode>.costs.txt
          │
          └── gen_duckdb_cost.sh --gen  (DuckDB 1.5.4, threads=1, pyarrow 19.0.1)
                ├── pass 1, JFP off ──► duckdb-profiles/<bench>/<q>.json     (committed)
                ├── pass 2, JFP on  ──► duckdb-dynfilters/<bench>/<q>.json   (committed)
                └── duckdb_cost.py extract
                      (pass-1 profile ∩ pass-2 bounds ∩ parquet row-group stats)
                        └──► <q>.duckdb_cost.txt

embeddings-cache ──► generate_testdata.sh --embeddings external   (local only, per host)

tpch.sf40 (shad-gpu only) + testdata/tpch_query_sql.sh
    └── gen_duckdb_goldens.sh --sf 40 ──► goldens/tpch.sf40/duckdb_<q>.csv (+ .count.csv)
```

Consequences worth knowing before you regenerate:

- **The registry is the write-side authority, so it moves first.** `declared_sections` reads
  `cost-registry.csv`, not `corpus_cases.inc`, so a golden section for a newly enabled cell cannot
  be written until the CSV says `enabled` — and a regeneration run reports that case **`ok` while
  writing nothing**, which reads exactly like a cell that had nothing to write. Order is registry,
  then regenerate, then read the file back. This cost `repartition-keys` a round.
- **Read `git diff --numstat` after any scripted edit of `cost-registry.csv`.** Python's
  `csv.writer` rewrites every line with CRLF, and the whole suite still passes: nothing in the tree
  reads the line endings. The numstat is what shows 198 lines changed where you meant 11.
- **The registry's `stored` column says what each side's result section holds**, after
  `tickets`: `result` or `fingerprint` where every side with a section agrees, else
  `cpu|duckdb|gpu` with `—` for a side with none (`skipped:` and `failed:` count as none) and
  `mixed` for device modes that disagree; `na` for a row with no corpus line. A recording that
  moves a section across the cap moves the cell, and
  `the_registry_stored_column_matches_the_goldens_in_both_directions` names the side until it
  does. The same test refuses a line that says `gpu: fingerprint` while its cell's gpu part is
  anything but `fingerprint`, such as a line whose device cells are off. The report shows it as
  Result stored.
- **The prototype's cardinality goldens follow the engine's** —
  `scripts/exec_model/testdata/goldens/<bench>/tp1-single.cardinality.txt` holds each join's
  true rows from tp1-single's `-mini.cpu.txt` beside the estimate from the plan and the sidecar,
  so regenerating that `.plans.txt` or `.cpu.txt`, or a sidecar, obliges it too:
  `UPDATE_CANONICAL=1` over the sf1 tables.
- **A plan golden answers to the prototype too.** Adding or regenerating a `<mode>.plans.txt`, of
  any dataset, goes through these gates, and a node kind, type or expression the prototype's reader
  (`scripts/exec_model/plans/`) does not know turns them red:
  - the cheap tier, in the cost-report job: every section parses, every expression renders back and
    lowers, every plan builds with the engine's layouts, every join cluster disassembles to the
    same layout, and every other mode's joins are among tp1-single's.
  - dataset-matrix: `test_ordered_corpus` orders every tpch and tpcds plan at every mode, and the
    cardinality golden above is compared whole, so a new query with a join is red until rewritten.
  - the cost-report crate: `every_registry_query_has_a_duckdb_cost` wants a `.duckdb_cost.txt` for
    each tpch and tpcds registry row, so a new query there needs `gen_duckdb_cost.sh --gen` first.
  - the cheap tier's `test_reference.py`: a moved section is a moved input of the reference, red
    until `run.py --reference` makes the moved sections again, once per stage (the moved-input rule
    below); a moved `-mini.cpu.txt` turns `test_reference_cost.py` red the same way.

  All in the build image, as CI runs them: `PEACOCK_DPHYP_LIB` names the library the first line
  builds, and reaches the image by name (`--pass-env`). The two after the loop read the sf1 tables.
  `gen_duckdb_cost.sh` uses the image's DuckDB 1.5.4, and warns that the image's pyarrow is not its
  pinned 19.0.1:

  ```
  scripts/build-test.sh -- cargo build --release -p peacockdb-dphyp
  export PEACOCK_DPHYP_LIB=$PWD/target-img-25.02/release/libpeacockdb_dphyp.so
  py() { scripts/build-test.sh --pass-env PEACOCK_DPHYP_LIB -- python3 "$@"; }
  for f in plans/test_engine_plan plans/test_engine_expr plans/test_engine_ir \
           plans/test_engine_corpus optimizer/test_disassembly_corpus \
           optimizer/test_cardinality_modes; do
    py scripts/exec_model/tests/$f.py || break
  done
  py scripts/exec_model/tests/optimizer/test_ordered_corpus.py
  UPDATE_CANONICAL=1 py scripts/exec_model/tests/optimizer/test_cardinality_corpus.py
  scripts/build-test.sh -- testdata/gen_duckdb_cost.sh --gen    # a new tpch or tpcds query only
  scripts/build-test.sh -- cargo test -p cost-report every_registry_query_has_a_duckdb_cost
  # the moved queries' sections of the reference; --stage runs one stage, written by default;
  # --jobs 1 for tpcds on a small host
  py scripts/exec_model/run.py --reference --bench <bench> --query <moved queries> --jobs 2
  ```
- **The engine's `<mode>-<tier>.cost.txt` is a pure function of its `.cpu.txt` and
  `cost_model.conf`** — regenerating one `.cpu.txt` obliges the sibling `.cost.txt`, and
  `test_cost_model` re-derives every one of them, so a hand-edited `.cost.txt` goes red. The
  prototype's `<mode>.costs.txt` is not: it prices runs no file holds, so only `run.py` makes it.
- **`cost_model.conf`'s category list is read back from the prototype's committed costs.**
  Each run's line in a `<mode>.costs.txt` names the conf's categories in order, and
  `cost_report.py` refuses a file whose names or order differ. So renaming, adding, dropping or
  reordering a category turns `test_cost_report.py` and the cost-report job's "Generate report"
  step red until a full `scripts/build-test.sh --pass-env PEACOCK_DPHYP_LIB -- python3 scripts/exec_model/run.py` writes them again: 620 runs, about
  five hours at `--jobs 1`, over the sf1 tables with `PEACOCK_DPHYP_LIB`, under Python 3.13,
  pandas 3.0.6 and pyarrow 25.0.1. Moving a node kind between existing categories raises nothing:
  the report re-totals the bytes each category held before the move, so its figures are stale
  until that run. Any change to the categories, a move included, also moves an input of every
  section of the reference: `run.py --reference` makes them all again.
- **A moved input makes the reference's moved sections again, in the same commit.** A plan golden,
  the statistics sidecar's counts, `cost_model.conf`'s categories or an upstream stage are each
  section's inputs, digested in its stage's `inputs.txt`, and so is the `.samples` file for
  stages F, O, OF, OPF and stop: a moved samples file makes them all again. A moved OF section
  makes OPF's again, and a moved OPF section stop's. `test_reference.py`
  recomputes them and is red on a stale one. `run.py --reference` resumes over the rest, so a run
  of the moved queries at each stage's modes is what it costs. A code change is not an input: the
  samples in `test_reference_corpus.py`, `test_reference_stages.py` and `test_reference_probe.py` show where it moves a stage,
  and the drift test in `test_reference_stages.py` where it moves what F, O, OF or OPF decide at
  plan time, OPF's lost verdict, pre-run plans and shares against the bound among them; that change makes the moved sections again with `--query`. A moved engine `-mini.cpu.txt` makes the written stage's moved
  queries again with `run.py --reference --stage written --query`.
- **A device never authors a golden.** The device tier reads the sections the cpu tier
  wrote, which is what makes a divergence a red test rather than a quietly rewritten
  expectation.
- **`golden(sort, exact)` on a `data_fusion_subset` line is the extra claim that the query's own modes
  return the same rows**, and only the device compare tests it — the cpu tier asserts the result
  section at one mode, `authoritative_mode`'s. So that pairing is unchecked until a card runs,
  which is worth knowing while the `gpu-tests` job is red. `tpch/scan-limit` is the only such line,
  measured on 2026-10-09 and again on master on 2026-10-16.
- **The byte-level golden needs a second, deliberate variable**
  (`PEACOCK_REWRITE_RECIPE_BYTES=1`). Under plain `UPDATE_CANONICAL=1` the test verifies
  instead of rewriting, and says so — a bulk regen that moved the wire format goes red
  during the regen, before the goldens are pulled home. It pins what the C++ is handed, and
  it is the file a bulk regen must not quietly rewrite: the diff would come home among the
  others.
- **Two writers can lose a section** ([#213](archive/archived-tickets.md#t213)): the merge locks the inode
  it opened and the publish renames over it, so a whole-corpus regeneration can drop one
  query's section from a `.cpu.txt`. Read the regeneration's `git diff --stat` for a section
  that vanished, and refill it with `PCK_UPDATE_SECTIONS=1` and `--exact <case>`.
- **The `.duckdb_cost.txt` path is re-runnable without DuckDB**: `--extract-only` rebuilds
  the goldens from the committed profiles plus the parquet, so only a genuine oracle change
  needs the 1.5.4 pin.
- **`gpu-result.txt` is regenerated whenever a device answer might move.** After a device
  code change, a cell turned on or off, or a cuDF update, run a cycle with
  `PCK_WRITE_GPU_RESULT=1`, then `run-gpu.sh … pull` (*Nebius host*). Read
  `git diff testdata/goldens/*/gpu-result.txt` before committing it, the `cudf=` line included. A
  value that does not name the cuDF the binaries were built against is refused before anything is
  written, so `PCK_WRITE_GPU_RESULT=1` on a 26.02 host fails rather than overwriting 25.02's
  answers. A moved section the
  change did not intend is a finding, not a regeneration. Float cells move a little from run
  to run — GPU reductions are not reproducible, nor across cuDF versions — which is why
  nothing compares the file with its previous version; the `duckdb_gpu_*` cases and
  `every_enabled_device_cell_has_its_gpu_result_section_and_no_other` are what CI checks. The
  writer keeps a section the registry still enables and drops one it does not, so a cell turned
  off loses its section on the next recording cycle — read the diff for a disappearance too.
- **An over-cap result section is a fingerprint**, written by both result writers and
  compared under `duckdb_fingerprint`, or on the device's side alone under `gpu: fingerprint`: `rows=`, each column's `nonnull` and — where the
  column is a declared float — its `sum`/`min`/`max`, then a SHA-256 over the rest. A float
  is the one type the two engines print to their own precision; a decimal renders at its
  declared scale on both sides, so it is hashed. That is what makes an over-cap join checked
  row for row rather than by sums.
  Regenerating one is `PCK_UPDATE_SECTIONS=1` with a filter naming the query, as any other
  section is.
- **`duckdb_result.py` needs the `duckdb` Python module at 1.5.4** and refuses any other. The
  build image's venv has it: `scripts/build-test.sh -- python3 testdata/duckdb_result.py …`.

### Table statistics

The sidecars in `testdata/stats/` are `peacockdb analyze`'s (`architecture.md`, *Table
statistics*): exact at sf1, `<bench>.sf1.json`, which the opt cells and the prototype read, and
estimated, `<bench>.sf<N>.hll.json`, at sf1 to measure the estimate and at sf40 where an exact
count is too big. A set of columns is counted only where its benchmark's list,
`<bench>.composites`, names it. Every run also writes the dataset's samples beside the sidecar,
`<dir name>.samples`, which the estimate and the prototype's stages read; the three sf1 files are
committed (sf40's wait for the first task that commits sf40 plans with the order on), and
`stats::tests::samples` writes them again from the data byte for byte.

```
scripts/build-test.sh -- cargo build --features rust-only -p peacockdb
cli=target-img-25.02/debug/peacockdb
$cli analyze testdata/tpch.sf1 --exact      # → testdata/stats/tpch.sf1.json
$cli analyze testdata/tpch.sf1              # → testdata/stats/tpch.sf1.hll.json
$cli analyze <dir>/tpch.sf40 --composites testdata/stats/tpch.composites \
    --out testdata/stats/tpch.sf40.hll.json
```

The CLI runs in the build image as well: `scripts/build-test.sh -- target-img-25.02/debug/peacockdb
analyze …`, with the dataset under the tree or linked from `testdata/`. The dev profile builds
the dependencies at `opt-level` 3, and the times below are its.

- **The bound.** At sf1 the estimated files are held byte for byte to `analyze` and, entry by
  entry, to within 2.1 % of the exact files — the largest measured, tpch's
  `lineitem(l_partkey, l_suppkey)` at 1.0209 (`artifacts/table-stats/`) — and a key whose exact
  NDV is its rows reads at least 0.98 of them. An estimator change that moves the measured
  figure moves `BOUND` in `stats/tests/recount.rs` and this line together.
- **A list change counts every sidecar of that benchmark again**, sf40 included: a sidecar's sets
  are held to its benchmark's list in the cost-report job (`test_stats.py`), so a list ahead of
  its sidecars is red there. `analyze --composites L --asked <decisions.txt>` inserts the sets a
  decision log's `asked` lines name into `L` where they sort, then counts.
- **sf40 is counted once, from the bucket's data**, on a host that holds it: about 40 times
  sf1's estimated time, which is 7 s for tpch and 14 s for tpcds on one core, and sf1's memory,
  69 and 88 MiB: a batch and the counters, each of which turns into a sketch above 65,536 values.
  The exact count keeps every value, 460 and 580 MiB at sf1, and is not run at sf40.
  Only flat columns are read, so `partsupp`'s embeddings cost nothing. `analyze` refuses a file
  whose footer records no column orders. The `s3-datasets` job then holds each table's
  fingerprint to the bucket's footers.
- **The fingerprint has two writers**, the engine and the prototype's `stats.py`, held to each
  other by `testdata/fixtures/fingerprint.parquet` and its committed text: both tests make the
  text from the file and compare it with `fingerprint.txt`.

### Opt cells

A **variant** names a set of optimizer switches (`test_support`'s `VARIANTS`): `written`, every
switch off, is the cells above, and `opt` is the switches the optimizer's rules run under:
`filters` on, and the others off until a task turns its rule on. Every `cpu_<mode>` and
`gpu_<mode>` cell of the registry has an `opt` twin at the same mode, from the same `corpus_query!`
line: `cpu_opt_<ds>_<q>_<mode>` and `gpu_opt_<ds>_<q>_<mode>`, so `PCK_TEST_FILTER=cpu_opt_`
selects them. Each corpus binary holds the `opt` registrations to the written ones one for one,
state included.

- **What an opt cell holds.** Its answer meets the committed written answer of its line by the
  answer rule (*Notes*), at every mode and on both engines, an unordered `LIMIT` by its count
  whatever the line's order; a `live_cpu` device line is held to a cpu run of its own variant.
  Under a regeneration, which rewrites that answer in the same run, it is held to a run of the
  written plan at the author mode instead. A cpu cell writes
  `<mode>-mini.opt.cpu.txt`, the derived `.opt.cost.txt` and `.opt.decisions.txt`, the run's
  decision log, under `UPDATE_CANONICAL=1` or `PCK_UPDATE_SECTIONS=1` as the written ones; it
  writes no result section. A device cell holds its render to `.opt.cpu.txt` and its log to
  `.opt.decisions.txt`, and records no answer: `gpu-result.opt.txt` is named and never written.
  There is no opt plan golden.
- **Statistics.** A cpu opt cell plans with its dataset's committed sf1 sidecar,
  `testdata/stats/<ds>.sf1.json`, opened once per binary and asserted to list nothing, its
  committed samples, `testdata/stats/<ds>.sf1.samples`, opened once per binary, and a footer cache
  of its own (`planner::PlanStatistics`). Only `order` reads them, while it plans, and the opt
  cells keep it off.
  The filter in flight reads that footer cache when it is made. A device cell plans without them,
  and its filter in flight has a cache of its own.
- **Node lines.** `filters` moves no plan. So the node lines of each `.opt.cpu.txt` section equal
  those of the written one, less `output_rows=` and `output_bytes=`
  (`every_opt_section_has_the_node_lines_of_its_written_one`). Figure lines are not compared. The
  check holds while no rule that moves a plan is on.
- **Held to stage F.** Stage F is the prototype's written plan run with filters in flight and no
  other rule (`scripts/exec_model/testdata/reference/<bench>/F/`). `test_support` compiles it in, so
  no test reads `scripts/`. pbench has no stage F.
  - `every_opt_cost_is_stage_f_s`: each tpch and tpcds `peacockdb_cost` equals stage F's
    `optimized` one. The two hold the same queries, and stage F planned each at the written cost.
  - `no_fewer_filters_fire_than_in_stage_f`: per mode, the `fired` sums are at least stage F's.
  - Parity: each cpu cell holds its run's `build`, `scan` and `fired` facts to stage F's, per
    query. A pbench cell must say `fired filters=0 pruned=0`.
  - A known difference is a line of stage F's `differences.txt`, in the grammar of
    `scripts/exec_model/reference.py`: `cost`, or `fact:<kind>.<field>`. The comparison leaves it
    out, and a listed difference that is equal is red. Both lists are empty.
- **Bytes.** cost-report's `every_variant_costs_at_most_1_10_of_the_written_plan` holds every
  variant's `.cost.txt` section to at most 1.10 of the written section's `peacockdb_cost`, markers
  skipped, with no exception list. `every_opt_file_has_the_written_sections_and_markers` holds
  each `opt` file to the written `.cpu.txt`'s sections and markers, over a floor of content
  sections a task may raise and never lower (1047).
- **A dark run.** `PCK_OPT_KNOBS=<switch>,…` (`filters`, `order`, `probe_first`, `replan`) runs
  the cpu `opt` cells under those switches, reads and writes no `opt` golden, and holds each
  answer by the rule, each cost by the bytes rule against the written `.cost.txt`, and each log's
  `rules=` line to the switches given. A log with a `fallback` fact is red. Every dark cell prints
  a `dark cost` line to stderr, and a `dark …` line with its `cluster` facts and its pinned
  clusters. With `filters` on, the cell runs with the filter in flight and holds its facts to the
  run's counts. With `filters` alone, it also holds its facts to stage F's, as the `opt` cells do.
  With `order` alone, at `tp1-single`, tpch and tpcds, it holds its cost to stage O's. It also
  holds its `build` and `scan` facts, `estimated=` included, its `fired` fact and its `walled=` and
  `reordered=` counts. The `cluster` facts on the `dark …` line carry the verdicts. The line also
  carries the `guard` and `budget` facts.
  An unknown or empty switch is refused, and so is the variable beside `UPDATE_CANONICAL` or
  `PCK_UPDATE_SECTIONS`. `build-test.sh` forwards it:
  `PCK_OPT_KNOBS=filters PCK_TEST_FILTER=cpu_opt_ scripts/build-test.sh --rust-only --run`.
- **Time.** The opt cells double both corpus tiers. In the pipeline, `test_cpu_corpus` takes about
  430 s per leg for its 3574 cases. On the L40S, `test_gpu_corpus` takes 1518 s for 2077 cases.
  The `gpu_tests::` cases other than the 36 `order_cases` take 1234 s for 784, and the 16
  `key_stats_cases` take about 1180 s of these. The
  `gpu-tests` job takes about 50 of its 150 minutes.

### Benchmark data flow

A second tree with its own producers. Nothing here is a golden — no run asserts against it
— so the arrows say which script writes each file rather than which test reads it.

```
tpch.sf40, tpcds.sf40 (on the GPU host, outside the repo; each symlinked in as testdata/<dataset>.sf40)
  │
  ├── build-test-shadgpu.sh --run-benchmarks        (peacock_gpu_benchmarks, event timing)
  │     ├──► benchmark-results/<device>/<dataset>.sf<sf>/<mode>.benchmark.txt   the chosen run, per node
  │     ├──► goldens/<dataset>.sf<sf>/gpu-result.txt    the chosen run's answer, under PCK_WRITE_GPU_RESULT=1
  │     └──► calibration/records.tsv                one row per cuDF call × execution
  │           └── --pull-benchmarks brings both home  (the record gitignored), and
  │               split_record.py: a whole, plain, passing run per dataset, or nothing
  │                 ├──► s3://calibration/<device>/<dataset>.sf<sf>/<sha256>.tsv
  │                 └──► calibration/records.sha256      that sha256, committed with the tree
  │                       └── fetch_record.sh <device>/<dataset>.sf<sf>
  │                             └──► calibration/<device>/<dataset>.sf<sf>/records.tsv   (gitignored)
  │
  ├── bench-each.sh over run-gpu.sh (the H100), one process per query: the same files, and
  │     each process's record set aside as a segment; join_records.py joins the segments (after
  │     the device's published records, so a run of one mode keeps the other's rows),
  │     split_record.py --cases <the device's cases.csv> cuts the result, and publish_record.sh
  │     uploads and pins it from dev, as above. PCK_WRITE_GPU_RESULT=1 on every run:
  │     └──► goldens/<dataset>.sf40/gpu-result.txt   the H100's answers, held to DuckDB's below
  │
  └── create_nsys_profile.sh [--host …]             (the same binary, under Nsight)
        ├── --trace     nvtx and cuda only; PEACOCK_BENCHMARK_CAPTURE=trace
        │     └──► calibration/capture.sqlite          (not committed)
        │           ├── nsys_calls.py × goldens/<dataset>.sf1
        │           │     └──► calibration/calls.tsv   what one ABI call splits into, per case
        │           └── nsys_loads.py
        │                 └──► calibration/loads.tsv   where each parquet load's time goes (committed per device only)
        │
        └── --metrics   the same cases under the memory counters, one capture per case;
              │         PEACOCK_BENCHMARK_CAPTURE=metrics
              ├──► calibration/capture-metrics.sqlite  on the host, one case's, deleted after its join
              ├──► calibration/records-metrics.tsv     stays on the host; its microseconds are unusable
              └── nsys_hbm.py --case, on the host (that capture × that case's pinned rows)
                    └──► calibration/hbm-parts/bench_<dataset>_sf<sf>_<query>_<mode>.tsv
                          └── nsys_hbm.py --parts (every part × every pinned record)
                                └──► calibration/hbm.tsv   a row per call, its executions' median

calibration/<dataset>.sf<sf>/records.tsv (one --record each) + calibration/hbm.tsv
  └── plot.py ──► calibration/plots/{load,compute,spread,query,icicle,hbm}/*.png
                  calibration/plots/index.html      one call, every panel

create_nsys_profile.sh --cases <ds>.csv --mode <mode> --device <device>   (by hand, a pass per mode)
  └──► calls.tsv, loads.tsv, hbm.tsv: the mode's rows into calibration/<device>/<dataset>.sf<sf>/   (committed)

prototype_fused_benchmarks over run-gpu.sh (the H100), one process per batch (Fused batches, below)
  ├──► benchmark-results/<device>/fused/<dataset>.sf40/tp1_single.fused.txt
  └──► calibration/fused/<dataset>.sf40/<batch>.records.tsv   one run's record per batch (gitignored)
        └── create_nsys_profile.sh --fused <dataset>.sf40   one capture per batch and pass, by --exact
              ├── --trace   ──► calibration/fused/<dataset>.sf40/capture-<batch>.sqlite   (not committed)
              │               └── nsys_loads.py, nsys_calls.py (no goldens)
              │                     └──► <batch>.loads.tsv, <batch>.calls.tsv
              ├── --metrics: each batch's capture × its <batch>.records.tsv, on the host; the
              │             captured run's own rows to records-metrics.tsv there
              │               └── nsys_hbm.py --parts over the batches that joined ──► hbm.tsv
              └──► failed.tsv   batch, pass, reason: a batch whose capture or join failed
                    └── copied, but for the records and captures, to
                        calibration/h100-80gb-hbm3/fused/<dataset>.sf40/   (committed)

tpch.sf40, tpcds.sf40 on nebius-cpu128, as DuckDB databases (duckdb_minimal.sh --build-only)
  └── duckdb_minimal.sh --cases <the H100's cases.csv> --answers <db> --results <tsv>
        ├──► benchmark-results/duckdb-cpu128/<dataset>.sf40/duckdb.tsv   warm 2nd-min of six, 128 threads
        └──► answers-<dataset>.duckdb (threads=1), copied to dev
              └── duckdb_result.py --sf 40 --answers <db>
                    └──► goldens/<dataset>.sf40/duckdb-result.txt
                          └── every_sf40_device_answer_meets_duckdb ↔ the H100's gpu-result.txt

tpch.sf40, tpcds.sf40 on the H100, under the Sirius image (bench-sirius.sh over run-sirius.sh run)
  ├──► benchmark-results/h100-80gb-hbm3/<dataset>.sf40/sirius.tsv   one worker per dataset
  └──► calibration/sirius/<dataset>.sf40/answers.duckdb and log/   (gitignored)
        └── duckdb_result.py --sf 40 --answers <db> --out
              └──► goldens/<dataset>.sf40/sirius-result.txt
                    └── every_sf40_sirius_status_meets_its_answer ↔ duckdb-result.txt sets sirius.tsv's statuses
```

`<device>` is the card's slug, `h100-80gb-hbm3` for `NVIDIA H100 80GB HBM3`. The H200's two
records predate it: they are keyed, pinned and fetched as `<dataset>.sf<sf>`, one level up.
`create_nsys_profile.sh` reads the pinned records at that level,
`calibration/<dataset>.sf<sf>/records.tsv`, one per dataset the case list names; `--device <slug>`
reads them a level down, under the device's slug.

What the arrows are there to make checkable:

- **Every file says what it ran on.** A trailer and a record heading end with `device=`,
  `driver=`, `cuda=`, `cudf=` and `host=`, in that order:
  - the device is `cudaDeviceProp::name` and CUDA is `cudaRuntimeGetVersion` as `major.minor`,
    both read through `peacock_device_info`;
  - the driver is the kernel module's release, `580.95.05`, from `/proc/driver/nvidia/version`;
  - cuDF is the release the binary was built against, `25.02.02`;
  - the host is the kernel's host name. Inside a container that is the container's own name,
    unless the container was started with `--hostname`.

  The tree is one directory per device, so two card models never write one file. An append to a
  record under another device, driver, CUDA, cuDF or host is refused. `nsys_hbm.py` refuses a
  capture unless every GPU it lists is the record's device. A record naming no device predates
  provenance and is taken as the H200's (`PREDATES_PROVENANCE`): both hosts that ran the
  benchmark before, shad-gpu and verda-gpu, are H200s, and only shad-gpu published.
  The H200 files predate all this and carry none of the five.
- **Three runs, and only one of them is timed.** A capture serializes what it traces and the
  counters pass costs several percent more, so neither writes the tree, and the metrics pass's
  own record is read for its coordinates and never for its microseconds. The passes meet on the
  record's tuple — `(dataset, sf, query, mode, node_seq, recipe_seq, call_index, run_index)` —
  which is why the record carries one rather than a node number.
- **`calls.tsv` is keyed by case.** The harness names each `(dataset, sf, query, mode)` in an
  NVTX range around the run, and `nsys_calls.py` reads the case off that range; keyed on the
  node alone, three cases fold into one row set. Each case is checked against its dataset's sf1
  plan golden, so a case the planner orders differently at sf40 cannot be read. The H100's
  tpcds `calls.tsv` leaves out 14 such queries ("sf40 baseline").
- **`loads.tsv` splits each parquet load.** `calls.tsv` gives a cuDF call one `device_us`, so a
  load's copy cannot be told from its decode there. `nsys_loads.py` writes one row per load node
  per case: every partition region of a `CudfScan` call. Each number is computed per execution,
  then the median over executions is taken, column by column. A device operation is the load's
  when its launching API call starts inside one of the load's windows, on any thread. The
  parquet reader launches from threads of its own, which `calls.tsv` leaves as `(off-thread)`.
  A launch where two loads are open is credited to neither; the run prints that total as
  `ambiguous`. A capture without kernel names (`demangledName`) or without a `CudfScan` region is
  refused, and nothing is written. So is one with copies but no `ENUM_CUDA_MEM_KIND` table.

  | column | meaning |
  |---|---|
  | `dataset sf query mode` | the case, as in `calls.tsv` |
  | `recipe_seq` | the load's fb seq: the `GpuLoadParquet` node's `CudfScan` recipe |
  | `executions` | executions in the capture |
  | `calls` | call indices per execution: the batches the load was driven for |
  | `load_us` | the sum of the load's partition region spans in one execution. The same quantity as the tree's `GpuLoadParquet` `time_us` |
  | `host_read_source` | `osrt` if the capture has `OSRT_API` rows; else `kvikio` if it has a `libkvikio` domain; else `none` |
  | `host_read_us` | wall time inside the windows, a union over threads, in `pread*` and `read` OS calls, or else in `libkvikio` ranges. kvikio's ranges contain its bounce copies, which the `h2d_*` columns also count |
  | `h2d_count h2d_bytes h2d_us` | the HtoD copies launched in the windows, from any thread. `h2d_us` sums their durations |
  | `h2d_gbps` | `h2d_bytes / (h2d_us·1000)`: the per-copy rate, comparable with a probe's pinned and pageable rates. `0` with no copies |
  | `h2d_pinned_bytes h2d_pinned_gbps h2d_pageable_bytes h2d_pageable_gbps` | the same, split by `srcKind`, read through the export's `ENUM_CUDA_MEM_KIND`: nsys numbers pinned 1 and pageable 0, not CUPTI's 2 and 1. A copy of another kind counts in the totals only |
  | `h2d_max_bytes` | the largest single copy. It says whether a copy was too small to reach the link rate |
  | `decompress_us decode_us other_device_us` | kernel durations matching `DECOMPRESS_RE`, then `DECODE_RE`; then everything else: other kernels, memsets, copies that are not HtoD |
  | `off_thread_device_us` | the part of the device time above launched from a thread other than the load's own. It is included in the columns above |
  | `pinned_alloc_count pinned_alloc_us` | the `cudaHostAlloc`-family calls (`PINNED_ALLOC_RE`) that start in the windows, from any thread, and their summed host span |
  | `unattributed_us` | `load_us` less the union of host reads, device operations and pinned allocations, each clipped to the windows |
- **Every derived file has exactly one producer, and the scripts above run it.** A file that
  only a human regenerates goes stale in silence: nothing checks it against the capture it
  claims to describe, and a panel drawn from a stale one looks exactly like a fresh one.
  `plot.py` is the only thing that draws, for the same reason. One exception: the H100's
  tp4-sized rows, whose tpcds passes ran a case at a time on the VM by uncommitted drivers
  ("sf40 baseline", step 7, says how).
- **The derived text is committed; the record and the captures are not.** The
  `.benchmark.txt` tree, `calls.tsv`, `hbm.tsv` and every panel are in git, rewritten in place
  by each collection, so `git diff` shows how the numbers moved. The top-level `loads.tsv` is
  not: it is one host's scratch profile; a device's own `loads.tsv` is (below). The record is 26 MB at sf40 and grows with
  every case, so it lives in S3 and git holds its sha256: `--pull-benchmarks` writes both, and
  the commit that moves the tree moves the pin. The two `.sqlite` exports are
  undiffable binary that only the scripts above read. The counters one grows ~27 MB a second
  of run with the whole gh100 set at 20 kHz, ~100 GB over the corpus, so it is taken a case at a
  time and never leaves the host: each case is joined there and deleted before the next, and
  only `hbm.tsv` comes home.
  `testdata/.gitignore` is deny-by-default over `calibration/`, re-including the pin and the
  committed derived files only, so `loads.tsv` stays out without a line of its own. A device's
  directory, `calibration/<device>/<dataset>.sf<sf>/`, re-includes its `calls.tsv`, `loads.tsv`
  and `hbm.tsv`, and keeps the fetched `records.tsv` out ("sf40 baseline").
  `calls.tsv` and `hbm.tsv` in git cover three cases of an earlier run — q6 at `tp1-single` and
  `tp4-sized`, q19 at `tp1-single` — whose record is in git's history.
  The panels are drawn from the two published records, all twenty-six cases; `hbm.tsv` joins a
  record by call, not by execution, so its three cases are drawn beside them, and it is still
  a row per execution. The two derived files cover the H200's twenty-six only after step 5 runs
  over them, and that step runs from a checkout carrying the 26-case list: a5c852e4 on
  master, whose case lines are `h200/cases.csv`'s rows. `create_nsys_profile.sh --metrics`
  takes every case of the list and checks its merge against the pinned records, which hold the
  twenty-six.
- **`hbm.tsv` is a row per call, not per execution.** Each reading is the median over the
  call's executions, and `executions` says how many. A row per execution would be ~255
  thousand rows and 25 MB over the corpus; a row per call is the record's 25,522 calls.
  Nothing the file is read for is lost. Across the ten executions of the three-case capture, a
  call with ten samples or more sits a median 2.3 % from its own median in any one execution.
  Weighted by bytes, one execution sits 0.5 % from the ten's median. Under ten samples a call
  moves by up to its whole value from one execution to the next, at any count. The median and
  not the mean, since one execution in ten can read several times the others. `plot.py` folds
  a file still a row per execution the same way, so either shape draws the same picture.
- **A record is published whole or not at all, and keeping it is a commit.** Every pull
  uploads under the record's own sha256, so nothing in the bucket is replaced: committing
  `records.sha256` beside the tree keeps the run, and `git checkout` of it drops the run,
  leaving an unused object. A run truncates the record when it starts, so a filtered run's is
  a fraction of the full one under the same name; `split_record.py` cuts the pulled record
  into one file per dataset and refuses the lot unless each holds exactly the (query, mode)
  set `corpus_benchmark_cases.inc` declares, under `capture=none`. Before that, the pull
  requires the host's record to be the one it pulled (no run started since) and the run to have
  exited 0, since a failed case is missing from it. A refused record leaves the
  pin as it was, and the pull exits 1 with the tree home. A record that names no device, or two,
  is refused too: its rows are filed under the device that measured them. shad-gpu publishes
  through `build-test-shadgpu.sh`. A run under `bench-each.sh` is published from dev, joined,
  split and uploaded ("The H100's device run"). nebius-gpu runs no benchmark.

## CI structure (`.github/workflows/pipeline.yml`)

`pipeline.yml` runs on pushes to master and on every PR, but not on documentation —
`**.md` and `llm-wiki/**`, less `llm-wiki/reports/query-batching.md`, which a step checks
against its inputs. It takes two layers. The triggers'
`paths:` lists skip a wholly-documentation diff. Each is `'**'`, the two docs patterns negated,
then the page re-included; GitHub documents `!` for `paths:`, not for `paths-ignore`. The
**changes** job skips a documentation-only push to a PR that carries code, which the trigger
cannot see because it judges the whole PR diff. The job's grep and the lists must name the same files. Both fail
open. A `workflow_dispatch` always runs in full.

No peacockdb-core test reads `llm-wiki/`, so a tickets-only commit cannot turn the rust tier
red. cost-report's tests do read the ticket files; a ticket move that breaks one fails on the
next code push, which runs the cost-report job.

Every job that compiles or runs project code does it in a build image, on `ubuntu-latest`,
through `scripts/build-test.sh -- <command>`. The image is the one built from the tree's inputs:
`image-ref.sh` finds it by its inputs tag (*Build and run*, "Images"). A tree whose inputs were
never published fails there, naming them.

Five independent job chains:

```
changes ──► everything below
dataset-matrix (2 legs)          cpp-build-2502 ──► gpu-tests
cost-report ──► deploy-pages (master push only)          s3-datasets
```

- **changes** — the documentation gate above; every other job carries `needs: changes`
  and runs only on its `code == 'true'`.
- **dataset-matrix** — two matrix legs, `cudf: 25.02` and `cudf: 25.10`, each in the build
  image of its `cudf:`. A leg has no image key of its own: the label is the image, and
  `ci_images.rs` fails a leg with an `image:` key or no `docker/conda/cudf-<v>.spec`. The
  `./.github/actions/build-image` action runs with `ccache: 'true'`, and the
  `./.github/actions/cpp-build` action builds the C++ into `cpp/build` and `cpp/install` with
  `scripts/build.sh`, the gcc of `GCC_<v>` in `docker/pins.env` and ccache. The image has cmake
  and ninja at their pins. Then each leg runs `ctest --test-dir cpp/build -L cpu`, generates sf1
  with the image's DuckDB (the pinned release build: the TPC-DS dsdgen column types drift between
  releases and would move every plan golden), checks pbench and validates sf1. Then the CPU rust
  tiers: the ffi rung as `--lib -- ffi_tests::` (which links the FFI but
  touches no device), `peacockdb-ffi --test test_ffi`, plus rust-only `--lib` (which carries
  the plan goldens, the planner's own tests and the executor contract's cpu half),
  `test_cpu_corpus` and `test_estimate_parity`, which plans every sf1 query against the
  prototype's reference. The `peacockdb` CLI is built and run here by its own target, `cli`:
  nothing else compiles it.
  The steps that do not need cuDF run on the 25.02 leg alone, since a rust-only test cannot see
  cuDF and a second leg would report the same failure twice: `test_cost_model`,
  `test_golden_format` and `test_corpus_goldens`, the exec-model python, which reads the
  generated sf1 tables and builds DPhyp for itself, `batching_report.py --check`, which
  fails when `llm-wiki/reports/query-batching.md` is not what its committed inputs make, and
  `benchmarks/tests/test_duckdb_minimal.py`, the DuckDB timing script over the generated sf1.
  Cargo's target dir is the leg's own, `target-img-<v>`, cached by `Swatinem/rust-cache` per leg.
  Each of the three Rust caches is keyed by `PEACOCK_BUILD_IMAGE` too: the image built what it
  holds.
  `CMAKE_GENERATOR` and `RUSTFLAGS` are job-level, and build-test.sh hands both to the image:
  cargo's fingerprint includes RUSTFLAGS, and CMAKE_GENERATOR reruns the build scripts that run
  cmake, so a step carrying its own copy recompiles. Build and run are separate steps. Both set
  `LD_LIBRARY_PATH: /opt/cudf/lib`. The FFI test binaries need `/opt/cudf/lib` on the loader
  path, and `build-test.sh` puts it first there itself, so the steps' value only repeats it. Their
  env must stay byte-identical or the run step recompiles.
- **cpp-build-2502** — on the runner, in the 25.02 build image, as dataset-matrix's legs are:
  the `build-image` action with `ccache: 'true'`, whose key it shares with the 25.02 leg (the
  second save in a run is refused with a warning), then `scripts/build-test.sh --gpu --build
  --no-release-bench`, which is `stage-install.sh` in the image. It builds and installs the C++
  into `cpp/install` and stages the device rung, built `--features gpu`, into
  `cpp/install/rust-tests/`: `test_gpu_corpus`, `test_node_timing`, `peacock_gpu_benchmarks` and
  the crate's own unit-test binary as `peacockdb_core_gpu_lib`, whose `gpu_tests` modules exist
  only under that feature. No release benchmark: CI runs none. No Arrow or Parquet is bundled:
  the run image's `/opt/cudf` holds them. Its cargo cache is its own, `rust-gpu-build-image`, over
  `target-img-25.02`. The install goes up as the `cpp-install-25.02` artifact. Separate from
  dataset-matrix so the GPU job can start without waiting for the CPU tests.
- **gpu-tests**, "GPU Tests (nebius-gpu)" (needs cpp-build-2502) — runs on a push to master
  and on a `workflow_dispatch`, never on a PR. A PR still runs the build job. A dispatch is
  `gh workflow run pipeline.yml --ref <branch>`, and it runs the whole pipeline. The job sits in
  the `nebius-gpu` Environment and the `nebius-gpu` concurrency group, one run at a time across
  every ref, with a 150-minute limit. The tests run in the run image on the VM, through
  `scripts/env/run-gpu.sh --instance-id computeinstance-e00tnrse7ayntnzcyt --dir ci` (*Nebius host*,
  "The H100's device run"); the runner pulls no image. `--dir ci` on every call: the default is the
  checkout's name, `peacockdb`, which a developer's clone on the VM has too. The job's `env:` sets
  `PEACOCK_TREE_ID=ci`. The checkout is new on every run, so a random tree id would be refused
  `~/peacock/ci/` on the next run; the fixed one keeps the dir the job's. Its steps:
  - the actor check against `GPU_ALLOWED_ACTORS` (*Nebius host*), before any project code runs;
  - the `cpp-install-25.02` artifact, unpacked, and `nebius-setup`. The artifact is a tarball
    of `cpp/install/`, because upload-artifact copies every symlink's target in full and drops
    the exec bits;
  - the run and build images of the tree's inputs, found with `image-ref.sh` before the VM
    starts and written to `PEACOCK_RUN_IMAGE` and `PEACOCK_BUILD_IMAGE`;
  - `nebius.sh start`, retried on exit 75 for 30 minutes, then a failure;
  - `prepare --no-sf40`, with a 40-minute limit: Docker and the toolkit if missing, both images
    pulled and checked against the tree, and sf1 generated in the build image once per generator
    inputs. A VM that holds them already only checks them;
  - `ship --install cpp/install`, with a 50-minute limit: the install and the committed testdata
    into `~/peacock/ci/`, which persists between runs, so only what changed crosses. The
    runner-to-VM path is slow and lossy, 0.24 MB/s for one stream when measured, so it runs four
    rsync streams at once, with zstd, `--checksum`, and retries that resume through
    `--partial-dir`;
  - `run list`: the run image's `run-tests.sh list` as container `peacock-ci`, its log
    followed, the step's exit the run's. That is the L40S list (*Nebius host*). Its guards each
    closed a hole that shipped. Every `peacock_*_tests` binary runs by glob, because a
    hand-written list once let `peacock_tpchv_tests` be built and shipped but never run. A binary
    that runs 0 tests fails, because one whose tests all skip exits 0. The rust binaries run with
    `--test-threads=1`, because cuDF/RMM share one process-wide pool. `peacockdb_core_gpu_lib`
    alone takes `gpu_tests::`, which selects the device rung and leaves its CPU and FFI rungs
    to dataset-matrix. `peacock_gpu_benchmarks` runs under `--skip bench_`. The step has no
    `if:` and no `continue-on-error`;
  - whenever the start step ran: `run-gpu.sh … --dir ci cancel`, then a soft stop. A cancelled job,
    or one whose ssh dropped, leaves its run going on the VM. The run holds the card and its lock,
    which keep the soft stop and the idle watcher off, and the next run's `run` would be refused.
    `cancel` ends this dir's run alone. Its failure is echoed and does not fail the job. A stopped
    VM fails it after one CLI call, and one out of reach after ssh's four attempts, about a minute
    and a half. The soft stop runs either way.

  No glibc patch: the binaries run in the run image. No sf40 check: the sf40 pair is out on an L40S.
- **nebius-watch.yml** — hourly and on dispatch: the hourly checker, which hard-stops an
  unused Nebius VM, one matrix leg per VM (*Nebius host*). GitHub reads its schedule from master
  only.
- **images.yml** — on dispatch only: builds and publishes the build, run and Sirius images
  (*Images*). A run image passes `test_run_tests.py` before its push, and the Sirius image its
  self-test. GitHub can dispatch it only once
  master holds it.
- **cost-report** — the report crate and its inputs, and the cheap script tests, in the 25.02
  build image. The `./.github/actions/build-image` action frees the runner's disk, stopping short
  of 25 GB, finds the image of the tree's inputs with `image-ref.sh` and pulls it. Every project
  command then runs through `scripts/build-test.sh -- <command>`, as the runner's uid, its cargo
  target `target-img-25.02` cached by `Swatinem/rust-cache`. Only `shellcheck`, `curl`, the
  comment upserts and four script test files that need a named user or a locale (*Images*) run on
  the runner. The suites: python
  `testdata/test_*.py` by glob (the two DuckDB generators' own tests), the report widget's
  `scripts/test_ticket_widget.py`, the `scripts/exec_model/tests/**/test_*.py` prototype set
  less the files its step names as run elsewhere (with DPhyp built for it), the
  `scripts/calibration/tests/test_*.py` cases over a synthetic capture, the Nebius
  script tests `scripts/nebius/tests/test_*.py`, then, on the runner, `shellcheck -x` over
  `nebius.sh`, `nebius-sync.sh`, `nebius/check-actor.sh`, `nebius/watch.sh`, `build-test.sh`,
  `run-gpu.sh`, `run-gpu-vm.sh`, `gpu-vm-client.sh`, `run-sirius.sh`, `run-sirius-vm.sh`,
  `image-ref.sh`, `stage-install.sh` and `nebius-profiles.sh` (*Nebius host*); elsewhere,
  `docker run --rm -v "$PWD:/mnt:ro" -w /mnt koalaman/shellcheck:stable -x <the same files>`
  runs it. Then the image and run script tests `scripts/env/tests/test_*.py` but the three
  that need the images built (*Images*), `cargo test -p cost-report --bin cost-report`, `-p peacockdb-dphyp`,
  `--test test_source_formatting` (the CI wiring, layout and checkout guards, named so the
  wiring guard counts it) and peacockdb-core's `--test test_crate_privacy`. Then report
  generation, the PR-comment upsert and the cost-regression gate against the base SHA, which
  reads the written plan's `.cost.txt` alone: a variant's, which a task enabling a rule moves
  whole, is held to the written plan by the bytes check instead (*Opt cells*). Every
  query whose PeacockDB CPU Σout grew is a regression and shows 🔴 in the comment, but the job
  fails only on growth of more than 10% (`REGRESSION_FAIL_PCT` in `cost-report/src/main.rs`), or
  on growth from a zero base. A change to how rows split across lanes moves Σout by a few bytes
  of padding without changing an answer, and the tolerance is what lets that through.
  Generation also renders the prototype's `cost_report.html` from the committed files, its links
  at the commit, into `report/join-optimizer/`. On a master push it uploads the Pages artifact,
  so the join optimizer's page is published beside the engine's. The comment has a 65,536-byte
  body to fit — `COMMENT_MAX_BYTES` in `cost-report/src/main.rs`, asserted over the real
  registry — so every anchor but the query cell is dropped from the markdown. The file's FIRST
  LINE is its sentinel and the workflow reads it from there, so the string exists once.
- **deploy-pages** (needs cost-report; master pushes only) — publishes that artifact.
- **s3-datasets** — reads parquet footers of the large S3 datasets over ranged GETs
  (schema, embedding dims, row counts), in the 25.02 build image as cost-report does, the keys
  passed in by name. Skipped on fork PRs, where the secrets do not
  exist, and exits 0 loudly if the credentials are absent anyway.
- **validate-large.yml** — `workflow_dispatch` only, gated on the same repo: validates the
  named datasets in place on shad-gpu with the scale-safe validators, then runs the S3
  metadata check. The `datasets` input defaults to `tpch.sf40 tpcds.sf200`; `tpch.sf200` is
  allow-listed but deliberately not defaulted, because it does not exist yet. The shad-gpu half
  runs over ssh with shad-gpu's own venv. The S3 check runs after it, in the 25.02 build image,
  as s3-datasets does.
- **exec-model-corpus.yml** — `workflow_dispatch` only, with an optional `filter` input. Both
  jobs run in the 25.02 build image, as cost-report does. **corpus**, three shards: it builds
  DPhyp, generates sf1 with the image's DuckDB, as dataset-matrix does, and runs the four
  engine-plan files with `PCK_SHARD=<k>/3`. The oracle is the image's `duckdb` on PATH. A shard
  that selects no test fails, so a filter must match at least three tests in each file.
  **call-cost**, only when no filter is given: it fetches the sf40 calibration record with
  `fetch_record.sh` and the image's aws, the S3 keys passed by name, then runs the per-call check.

The pipeline runs neither a `rustfmt --check` nor a clippy step, the repo has no `rustfmt.toml`,
and the tree is not rustfmt-clean — files are formatted one at a time as a task touches them.
Closing that takes three things together: a config, a one-time sweep of the whole tree, and a
step; the sweep rides in a commit of its own, never in a behaviour change, so a diff stays
readable. Not a ticket, since nothing behaves wrongly.

Two traps before adding a step: a `run:` with no shell is `bash -e`, without `-o pipefail`,
so dataset-matrix and cpp-build-2502 declare `defaults.run.shell: bash`; and a step of a job
in the build image runs on the runner unless its command goes through `scripts/build-test.sh`,
so a bare `python3` gets the runner's Python and none of the image's venv. A variable the
command reads goes in by `--pass-env <name>`. Of the step's environment `build-test.sh` forwards
only a fixed list, by name (its `--help`): `RUSTFLAGS`, `LD_LIBRARY_PATH`, `PCK_TEST_FILTER` and
the like.

Which Rust targets run where is not folklore — `test_source_formatting` fails when a target
exists that no workflow step names. Doctests are the one class outside that guard (#128).
The python steps need no such guard: `testdata/test_*.py`, the prototype step's
`**/test_*.py`, and the calibration and GPU host script steps glob, and each errors when its glob
matches nothing; the prototype step also fails on any `elsewhere` name that no longer exists, and the
dataset-matrix step names its files, so a missing one fails it. Inside a prototype file the equivalent
hole — a test defined below the `__main__` footer, which pytest collects and direct execution would
not — is closed by `tests/harness.py`, which reads the source back and fails naming what it missed.

## What `rust-only` means

A cargo feature (`peacockdb-core/rust-only` → `peacockdb-ffi/rust-only`, an empty marker),
and the definition lives in `peacockdb-ffi/build.rs`: under it the build script **skips
cmake entirely**, so nothing links `libpeacock_gpu` and neither cuDF nor a CUDA toolchain
is needed. Everything that reaches the FFI is compiled out behind
`#[cfg(not(feature = "rust-only"))]` — the GPU backend and its batch type, the extern
declarations, `test_gpu_corpus` at file level, and the `ffi_tests` modules. The device tests
sit one rung higher, in `gpu_tests` modules that exist only under `--features gpu`
(`coding-style.md`, the rung ladder).

So it is the Rust half built against DataFusion alone. That is why it is the fast loop,
and why anything a rust-only binary can do is by definition CPU-only.

**It selects a *build*, not a set of tests.** `cargo test --features rust-only -p
peacockdb-core` runs every target that compiles under it — including the full CPU
execution suite — not just the golden/meta tier. Naming a tier takes `--test`. This has
been mis-transcribed at least once; see the "refactor is verified with a subset" rule
below.

**A third feature, `test-support`, is passed by one script only.** It gates `src/prototypes/` and
`src/test_support/`, the shared harness — the testdata root, the modes, the golden-text reader, the link-time
registry, the result comparators, the corpus goldens and the corpus case itself — which the
crate's unit tests reach as `crate::test_support::…` and the `tests/*.rs` binaries as
`peacockdb_core::test_support::…`. The crate's dev-dependency on itself turns it on, so `cargo
test` in every shape sees the module and `cargo build` cannot name it. No CI step passes the
flag; `stage-install.sh` does, to build `prototype_fused_benchmarks` ("Fused batches"). The corpus binaries and `test_corpus_goldens` reach it directly through
`cpu_case`, `gpu_case`, `duckdb_case`, `duckdb_gpu_case` and `authoritative_mode`, whose
signatures name no engine type; the other suites name `test_support` directly. `tests/common/` holds only the two case
lists, `corpus_cases.inc` and `corpus_benchmark_cases.inc`: each corpus binary `include!`s its
own so `corpus_query!` expands, and `inventory::submit!` runs, in that binary alone. The crate's
own test binary also `include!`s `corpus_cases.inc` (`src/tests/corpus_lines.rs`), and its
`corpus_query!` submits each line's `CorpusDeclaration` alone.

## Local build workflows and caches

Every shape builds in the build image, through `scripts/build-test.sh`, in a git checkout on dev
or a CPU VM alike. Cargo's target dir is `target-img-<v>`, one per cuDF version, inside the tree. A build
script bakes `CARGO_MANIFEST_DIR`, so a target dir is never shared across worktrees.

The lines a developer needs. Each works from the host and from a shell in the image; a `--cudf`
other than the image's is the host's (below).

| To | Line |
|---|---|
| rebuild, rust-only | `scripts/build-test.sh --rust-only --build` |
| rebuild, cpu: the C++ library and its tests into `cpp/build`, then the FFI | `scripts/build-test.sh --build` |
| rebuild the install a device run ships | `scripts/build-test.sh --gpu --build` (`scripts/env/stage-install.sh`); `--no-release-bench` skips the release benchmarks |
| rebuild against another cuDF | `rm -rf cpp/build cpp/install && scripts/build-test.sh --cudf 26.02 --build`. `cpp/build` is stamped with its version, and a build of another is refused; going back is the same line with 25.02 |
| run the rust-only tier | `scripts/build-test.sh --rust-only --run` |
| run the cpu tier: the rust-only targets, the FFI's and `ctest -L cpu` | `scripts/build-test.sh --run` |
| one Rust test | `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --test test_cost_model -- every_node_kind_is_in_exactly_one_cost_category`. Drop `--test` and it runs every target that compiles, not a tier |
| one FFI test | `scripts/build-test.sh -- cargo test -p peacockdb-ffi --test test_ffi -- test_version_is_nonempty` |
| one C++ test | `scripts/build-test.sh -- cpp/build/peacock_cpu_tests --gtest_filter=PeacockGpu.Version`. `ctest -R` would name a whole binary: each suite is one ctest entry |
| a filter across a tier | `PCK_TEST_FILTER=tpch_q6_ scripts/build-test.sh --rust-only --run` |
| a shell in the image | `scripts/build-test.sh -- bash` |
| cost-report | `scripts/build-test.sh -- cargo test -p cost-report`; preview: `scripts/build-test.sh -- scripts/cost-report-preview.sh`; checked-in report: `scripts/build-test.sh -- python3 scripts/ticket_widget.py` → `testdata/report.html`, which runs `cargo run -p cost-report`, laid out from `cost-report --widget-md` (the comment's tables whole), regenerated by any commit that changes `testdata/cost-registry.csv` |

- `--build --run` does both in one call.
- The cpu and gpu shapes need `third_party/cudf`: the C++ configure reads its cmake files. A clone
  made with `--recurse-submodules` has it. A worktree or a plain clone gets it with
  `git submodule update --init --depth 1 third_party/cudf`; without it they are refused, exit 2.
- A shell in the image is one cuDF version's: `--cudf` naming another is refused there, exit 2.
  Run that line from the host.
- On a 15 GiB-class host, put `RUST_TEST_THREADS=2` before a `--run` (*Memory constraints*).

A host needs only Docker. A CPU VM gets it from `bootstrap-vm.sh` (*Build and run*), a Nebius GPU
VM gets it and the NVIDIA Container Toolkit from `run-gpu.sh prepare`, and a developer's own
machine installs Docker by hand. shad-gpu is the one exception (*Remote hosts*).

`build-test.sh` runs itself in the build image of `<v>` (`scripts/env/image-ref.sh build <v>`, or
`$PEACOCK_BUILD_IMAGE`), as the caller's uid, with the tree at its own path: `cpp/build`'s CMake
cache and `compile_commands.json`, which host tools read, name it. So a tree under the image's home,
`/home/peacock`, mode 750 and uid 1000's, is refused for any other uid, exit 2 before any docker
call; clone it elsewhere. A worktree's git dir, in its main clone, is mounted at its own path too,
so a worktree of a clone there is refused the same way. It refuses an image
built from other inputs than the tree's for `<v>`, naming them, a given one too: a stale ref, or
a 25.02 ref under `--cudf 26.02`, is exit 2 before any `docker run`. The cargo registry and ccache
live under `~/.cache/peacock/`, ccache one directory per version; ccache wraps the host compilers
only (ccache + nvcc is unreliable). HOME in the image is `<tree>/.home-img`. Run `--help` for the
rest.

The container runs with `--init`, and with `-it` only when stdin and stdout are terminals and
`build-test.sh` is not a background job of its terminal (`… &`): `-it` sets the terminal's modes,
and SIGTTOU stops a background job that does. It is named `peacock-build-<tree>-<v>-<pid>` and
labelled with the tree, the version and the pid of `build-test.sh`. A HUP, INT or TERM (a closed
terminal, Ctrl-C, `timeout`) kills the container: an interrupted build would otherwise run on and
hold cargo's lock. One that comes before docker has created the container still kills it:
`build-test.sh` kills it by name for as long as `docker run` lives. The exit is then 129, 130 or
143; else it is the container's. A container that outlived its `build-test.sh`, after a `kill -9`, is refused by the
next run in that tree and version, exit 2, naming the `docker kill` that removes it. A second run
beside a live one goes ahead.

Note the C++ side is built *twice* on the FFI path, into two dirs that are both used:
`build-test.sh --build` runs cmake into `cpp/build` for the installable lib and the C++ tests,
while `peacockdb-ffi/build.rs` runs cmake again into cargo's `OUT_DIR` for the copy the Rust
binaries link against.

Rules that keep this healthy:

- **A refactor that must not change behavior is verified with a representative subset**
  — one query per mode/tier per binary, plus the full rust-only tier — not a full
  CPU/GPU suite run: the goldens are the invariant, so unchanged golden bytes and a
  green rust-only tier prove more per minute than re-running everything.
- **Day-to-day iteration is the rust-only loop**, one target or test at a time:
  `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --lib -- planner::tests::plan_goldens`
- **A python script runs in the image too** when it needs more than the standard library: pandas,
  pyarrow, matplotlib, the `duckdb` module or a library the tree builds. That is
  `scripts/build-test.sh -- python3 <file>`, every path it names inside the tree. A script of the
  standard library alone runs with the host's `python3` as well: `join_records.py`, `split_record.py`, and the tests under `scripts/env/tests/` and
  `scripts/nebius/tests/`.
- **A one-off cudf/FFI cargo command runs in the image too**:
  `scripts/build-test.sh -- cargo test -p peacockdb-core --lib --features gpu --no-run`.
  The image sets `CUDF_ROOT` and its `CC`/`CXX`, and the target dir is the one `--build` uses,
  so it shares its warm cache. Both matter: cc-rs emits `rerun-if-env-changed` on `CC`/`CXX`, so
  entering a target dir with a different C compiler re-runs every native build script
  (zstd-sys, bzip2-sys, lzma-sys, psm, blake3) and rebuilds the whole DataFusion stack above them.
- **A cudf-shape binary needs `LD_LIBRARY_PATH` to run at all.** Inside the image,
  `build-test.sh` puts `/opt/cudf/lib` first on it, before a caller's value, for a command and
  for `--run` alike. So every tool there loads the cuDF env's libraries first: in the 25.02 image
  `curl` loads conda's libcurl and warns "no version information available" on each call, and
  `ssh` uses conda's OpenSSL. `cargo test` adds the FFI crate's `OUT_DIR`, where
  `libpeacock_gpu.so` lives (`target-img-<v>/debug/build/peacockdb-ffi-*/out/lib`). A Rust test
  binary run by hand, not through cargo, lacks that dir, so it exits 127 with a loader error on
  stderr and prints nothing on stdout. It is loud, but a tool that reads stdout and ignores the status sees an empty list,
  which reads exactly like a target the `rust-only` cfg compiled out. Prepend that dir before
  listing or running one by hand.
- The FFI crate caches its cmake `cudf_DIR` in OUT_DIR. In the image the root is always
  `/opt/cudf` and the target dir is per version, so nothing needs cleaning.
  `build-test-shadgpu.sh` cleans it **only when the cuDF root changed** (stamp file
  `.peacock-ffi-cudf-root`); `PEACOCK_FFI_CLEAN=1` forces.
- `cpp/build` is the image's, stamped with its cuDF version in `cpp/build/.peacock-cudf`.
  `build-test.sh --build` refuses a `cpp/build` of another version, naming both, and one with
  no stamp, which is a host configure (`build-test-shadgpu.sh` makes one). It never
  reconfigures over either: remove `cpp/build` and `cpp/install` first. `--rust-only` does not
  touch `cpp/build`.
- `-Dcudf_ROOT` is the one prefix the scripts pass. `cpp/CMakeLists.txt` copies it into
  `CMAKE_PREFIX_PATH`, so cuVS and Arrow come from the same env and a fresh build dir needs
  nothing on PATH.
- cuDF version scope: a functional GPU run on **25.02** (the GPU host) is sufficient
  verification; a newer cuDF needs only to compile and pass the CPU tiers. CI does both on its
  two legs, 25.02 and 25.10.

## Inspecting the tree

Four scripts answer questions about the shape of the tree rather than about a build. They take
no arguments beyond what is shown and need no dataset or device.

| Script | Question | Invocation |
|---|---|---|
| `scripts/case-inventory.sh` | every test case a shape compiles, one per line — `--lib` and every `--test` binary for `rust-only` and `cudf`, `--lib` alone for `gpu`, since the only `--test` target that reads the `gpu` feature, `prototype_fused_benchmarks`, is not a `test_*.rs` file it lists, and the others' `cudf` listing stands | `scripts/build-test.sh -- scripts/case-inventory.sh rust-only\|cudf\|gpu`; `cudf` and `gpu` refuse to run outside the build image |
| `scripts/compare-inventory.sh` | did any case stop compiling into its target | `scripts/compare-inventory.sh <shape> <baseline> <current>` — the baseline is an argument, so it outlives whichever task took it |
| `scripts/visibility-dump.py` | every `pub`/`pub(...)` item with its declaring file; `--items` drops the file and visibility, giving the set a move cannot change | `scripts/visibility-dump.py peacockdb-core/src` |
| `scripts/residue-gate.sh` | does a retired name survive anywhere, tracked or not | `scripts/residue-gate.sh` |

`residue-gate.sh` resolves paths against the repo root and checks that the result is non-empty.
It reported a clean tree from the wrong directory once, because `git` rejected the pathspec and
every section came back empty — a gate that finds nothing and a gate that cannot look are the
same output otherwise.

## Memory constraints (15 GiB-class hosts)

- **At most one binary links at a time**: the cmake configures set a Ninja
  `link_pool=1` job pool (parallel links OOM the host; compiles stay parallel). The
  build-test scripts also serialize rust test-binary builds one `--test` per invocation.
- Cold cudf cargo builds are throttled to `CARGO_BUILD_JOBS=3` on <20 GiB hosts
  (override via env).
- Full local CPU suite: `RUST_TEST_THREADS=2 scripts/build-test.sh … --run`, or less; the heavy
  golden suites OOM at default parallelism.

## Nebius host

Three Nebius VMs, each with its own role. A chain needs no host override: these roles are the rule.

| VM | instance | region | profile on dev | machine | role |
|---|---|---|---|---|---|
| nebius-gpu | `computeinstance-e00tnrse7ayntnzcyt` | eu-north1 | the active one, `editor-eu` | L40S, 46 GB | correctness: the L40S list below; no sf40, no benchmarks |
| nebius-h100 | `computeinstance-e00e6yena4nzjgaym0` | eu-north1 | `editor-eu` | H100 80GB HBM3, 16 vCPU, 196 GB | sf40, the benchmarks and Nsight, through `scripts/env/run-gpu.sh` |
| nebius-cpu128 | `computeinstance-e01t2mm4265y8x88ey` | eu-west1 | `eu-west1` | 128 cores, no card | DuckDB, and the H100's staged install ("The CPU-VM build") |

Each is a paid VM. A VM starts right before its first remote command and stops right after its
last pull. It is never left up across a local build, CI, a review or the human. Two guards stop
it when nobody does. The login is `dmitry` on all three, with one key:
`~/.config/peacock/gpu_ed25519` on dev and on a provisioned CPU VM, `NEBIUS_GPU_SSH_KEY` in CI.
`dmitry` on each must accept `gpu_ed25519.pub` ("The scripts", the ssh key).

Every script names a VM by `nebius.sh`'s two options. With neither, it is nebius-gpu:

```
scripts/nebius.sh <verb>                                                                    # nebius-gpu
scripts/nebius.sh --instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu <verb>  # nebius-h100
scripts/nebius.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1 <verb>   # nebius-cpu128
```

**nebius-gpu** is in project `project-e00tdypyen10mmyep61c8q`. Ubuntu 24.04 and glibc 2.39. Its
device runs go through `run-gpu.sh` and the 25.02 run image, as the H100's do ("The L40S list").
The device tier runs there while shad-gpu is down. Only device runs go there: the install is
built locally, in the build image, and shipped.
Every CPU build and run stays local.

- **It is preemptible.** It can stop, change IP or vanish mid-step. Preemption is a stop: the
  boot disk keeps its trees, builds and data.
- **An IP can change on every start**, on any of the three. Never write one down. `nebius.sh`
  asks the API for it on every call.

**nebius-h100** holds no tree. `run-gpu.sh` ships each run's install and testdata to it.
Ubuntu's glibc 2.39, driver 580.173.02. Its image already has Docker, the NVIDIA Container Toolkit
and nsys, and its counters are open to non-root, so its first `prepare` needed no restart.
**nebius-cpu128** is a CPU VM: `provision-vm.sh` readies it (*Build and run*). It ran clean
there on 2026-11-04, with no fix.

### The scripts

`scripts/nebius.sh [--instance-id <id>] [--profile <name>] <verb>` is the one door to every VM.
The options come before the verb. `--instance-id` takes a `computeinstance-…` id; without it the
VM is nebius-gpu. `--profile` goes to every `nebius` CLI call; without it the CLI uses the active
profile. A malformed or repeated option is exit 64.

- **The config.** Every CLI call names one with `--config`: `GPU_HOST_NEBIUS_CONFIG`, else
  `~/.config/peacock/nebius.yaml`, on every machine. `nebius.sh` never falls back to the CLI's
  default: its CLI calls use `~/.nebius/config.yaml` only when `GPU_HOST_NEBIUS_CONFIG` names it,
  as CI's does. Otherwise only the cut below reads that file, through the CLI on a copy. A missing
  `~/.config/peacock/nebius.yaml` is cut first where `~/.nebius/config.yaml` exists, as on dev:
  `scripts/env/nebius-profiles.sh` runs as a process of its own, its one line on stderr, and the
  call goes on with the file it made. Its refusal is exit 1, its message as it is. A file that
  exists is never cut again. Otherwise a missing file is exit 1 before any call, naming
  `nebius-profiles.sh`: on a VM, and for any file `GPU_HOST_NEBIUS_CONFIG` names.
- **The CLI** is `NEBIUS` when set, else `nebius` on PATH, else `~/.nebius/bin/nebius`. On a VM
  that is the pinned `/usr/local/bin/nebius` `bootstrap-vm.sh` installs. None is exit 1 before any
  call, naming the installer and `bootstrap-vm.sh`.
- **The ssh key** is `GPU_HOST_KEY` when set. Unset, and with `~/.config/peacock/gpu_ed25519`
  there, `nebius.sh` offers that key with `-i`, on dev as on a VM. ssh then offers none of its
  default key files (`~/.ssh/id_*`); keys in an agent and `IdentityFile` lines in `~/.ssh/config`
  are still offered. So the VMs' login user must accept `gpu_ed25519.pub`. With neither, ssh
  offers its own keys.

- `status`: the state, and the IP when RUNNING. `ip`: the IP alone.
- `start`: starts the VM and waits for RUNNING, then for ssh. On a running VM it only waits for
  ssh. It waits out a STOPPING VM first. The wait for ssh has a wall-clock deadline,
  `GPU_HOST_START_TIMEOUT` seconds (900). The deadline is checked between tries, and a try has
  its own four attempts, so the last try can end up to about 105 s past it. If the VM is RUNNING
  but ssh never answers, it exits 1, and it stops the VM again if this call started it.
- `stop`: a soft stop. It refuses, exit 2, while a process is on the card, or while the card lock
  (below, "The H100's device run") is held. On a VM without `nvidia-smi` it refuses while `duckdb`
  runs. A failing `nvidia-smi` (a driver mismatch after an update) names no process: it is logged
  and refuses nothing, and a held card lock still refuses. The trade-off: then a process on the
  card without the card lock does not hold the stop. An unreachable VM is stopped on the API's
  word, after the probe's four attempts (about 95 s). `stop --force` stops it regardless.
- `ssh <cmd…>`: runs a command on the VM, through `scripts/lib/ssh-retry.sh`. An ssh that fails
  before authenticating is tried again, four attempts in all, 5, 10 and 20 s apart. One that
  authenticated is never run again. A host-key refusal is not retried but repaired (below).
  `rsh` is the same for `rsync -e`, but one attempt: the rsync around it is retried whole instead,
  on exit 255 or 30, so retries never nest. `install-watch`'s rsyncs, whose transport is this
  `rsh` too, and `run-gpu.sh`'s `prepare` and `pull` syncs are retried so.
- `install-watch [--key-file <pem>]`: installs the idle watcher and its API credentials on the
  VM ("The two idle guards").

| exit | meaning | what to do |
|---|---|---|
| 0 | done | |
| 2 | soft stop refused: a process is on the card, the card lock is held, or DuckDB on a CPU VM | leave it; someone's run is on it |
| 75 | no capacity or quota | retry later |
| 69 | the instance no longer exists | stall; rebuilding it is the human's |
| 1 | anything else; from `start`, most often the VM up but unreachable over ssh | read `~/.config/peacock/nebius/nebius.log`. From `start`: stall with that reason, do not retry |

**Host keys.** Every ssh uses a per-instance alias in one known-hosts file under
`~/.config/peacock/nebius/`, so a new IP never warns. The alias is `nebius-gpu` for nebius-gpu
and `nebius-<instance id>` for any other VM, so one VM's new key never touches another's. When
the key itself changes, ssh refuses before authenticating, and the script asks the API whether
the IP is this instance's. Only then does it replace the stored key, that VM's line alone, and it
logs both fingerprints. The same refusal text after authenticating is the remote command's, and
repairs nothing. Never edit `~/.ssh/config` for a VM, and never accept a key by hand.

**install-watch gives the VM one profile**: `--profile`'s, or the active one. It becomes root's
only profile. It is cut from a temp copy of the config above, `~/.config/peacock/nebius.yaml` by
default, on dev, so no other profile ever reaches the VM. Only the CLI reads the copy, which
lives in a directory of its own under `~/.config/peacock`, never `/tmp`, removed on any exit. The
cut is `peacock_nebius_cut` in `scripts/lib/peacock-config.sh`, the one `nebius-profiles.sh` makes
too ("Credential files"). A profile keeps its key in one of two ways:

- **Embedded** (both profiles in `nebius.yaml`). Run install-watch without `--key-file`. Given
  one, it refuses, exit 1, before any VM work: another PEM would replace a working key.
- **A key path**, in a config `GPU_HOST_NEBIUS_CONFIG` names (eu-west1 in dev's
  `~/.nebius/config.yaml`, `~/.nebius/eu-west1-sa.pem`). The CLI embeds the file the path names
  into the copy and drops the path, so the VM needs no PEM, and the PEM never leaves dev. A path
  that names no file is refused, exit 1, before any VM work. `--key-file` names another PEM to
  embed in its place.

A refusal of the cut names the CLI and its reason, in `nebius.log` too.

install-watch writes the install file, `/etc/peacock-gpu-idle.json`, before it starts the timer.
It ends by running root's profile the way the watcher does, and fails loudly if that profile
cannot reach the API. For the three VMs:

```
scripts/nebius.sh install-watch
scripts/nebius.sh --instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu install-watch
scripts/nebius.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1 install-watch
```

`scripts/nebius-sync.sh [--instance-id <id>] [--profile <name>] [--dest <dir>] [--no-data]`
copies the working tree, uncommitted, to `~/<dir>` on the VM, and prints `<dir>`. It is what
`run-gpu.sh` lacks: `run-gpu.sh` ships a staged install and the committed testdata, never the
tree. The CPU-VM build uses it. The two options go to every `nebius.sh` call. An unknown option
is exit 64. The default dir is `peacockdb-<the worktree's directory name>`. Ignored build dirs,
target dirs and generated data survive on both sides. It retries a failed rsync. It generates no
data: sf1 on a VM is `run-gpu.sh prepare`'s or `bootstrap-vm.sh`'s. `--no-data` is still
accepted and does nothing. Do not commit to build.

A GPU step, end to end, on nebius-gpu. The install is built first, locally in the build image,
with the VM stopped:

```
scripts/build-test.sh --gpu --build
scripts/nebius.sh start
G="scripts/env/run-gpu.sh --instance-id computeinstance-e00tnrse7ayntnzcyt"
$G prepare --no-sf40      # a fresh VM, or when run refuses its image (exit 2)
$G ship
$G run --detach list
$G status                 # until it exits 0 (green) or 1 (red); 5 is still running
                          # or: $G follow, the log from its start, exiting as the run does
scripts/nebius.sh stop
```

`prepare` and `run` take the images of this tree's inputs, by their inputs tag (*Build and run*,
"Images"), never master's `:cudf-25.02`. The VM pulls that tag from ghcr.io, so a tree whose
image inputs are new needs them published first; until then `prepare` fails at the pull.

If the VM is lost mid-step: `status`, `start` again, rerun the step.

### The L40S list

The run image's `run-tests.sh list` holds the one list, for the developer and for CI:

- every `cpp/install/bin/peacock_*_tests`, except the sf40 pair, `peacock_tpch_tests` and
  `peacock_tpchv_tests`;
- every staged binary in `cpp/install/rust-tests/`, with `--test-threads=1`;
  `peacockdb_core_gpu_lib` takes `gpu_tests::`, and `peacock_gpu_benchmarks` takes
  `--skip bench_`. `run filter`, with `PCK_TEST_FILTER`, narrows every rust binary but the lib.

A binary that runs 0 tests fails, and so does a segfault or a death by a signal. An empty glob is
refused, exit 2, before anything runs. Every binary runs even after one fails.

The sf40 benchmark cases (`run-gpu.sh … run bench`) and Nsight captures run on the H100, never on
the L40S ("The H100's device run"). The sf40 C++ pair, `peacock_tpch_tests` and
`peacock_tpchv_tests`, has no H100 path yet: `run-tests.sh` skips it in every mode. Only shad-gpu
runs it, and shad-gpu is down. H200 timing is out.

### The H100's device run

`scripts/env/run-gpu.sh --instance-id <id> [--profile <name>] [--dir <i>] [--cudf <v>] <verb>`
runs the device tiers and the benchmark in the run image ("Images"). The two options go, as
given, to every `nebius.sh` call. `--instance-id` is required, nebius-gpu's too: without it
`nebius.sh` picks nebius-gpu silently, so `run-gpu.sh` refuses, exit 2, before any call.
`run-gpu.sh` reaches the VM only through `nebius.sh … ssh` and `rsh`, and never starts or stops
it: the caller does. Its dev side is `scripts/lib/gpu-vm-client.sh`, for any script that runs on
the VM: the VM calls and syncs, the dir's claim, the stamps, the image read and the card check. What
runs on the VM is `scripts/env/run-gpu-vm.sh`'s functions, which the library sources and sends as
text. `<i>` names the VM's directory, `~/peacock/<i>/`: this
tree's directory name by default. `<v>` is the cuDF version, 25.02 by default. `prepare` and
`run` use the images of this tree's inputs, by their inputs tag, or the refs in
`PEACOCK_RUN_IMAGE` and `PEACOCK_BUILD_IMAGE` when set, such as `image-ref.sh` prints (CI's
digests). A given ref gets the same checks.

- **One tree per dir.** Two clones of one name share `~/peacock/<i>/` by default, so the dir keeps
  the id of the tree that made it, in `~/peacock/<i>/.tree`. `prepare`, `ship`, `run`, `pull` and
  `cancel` claim the dir first, before anything else touches it. Another tree's call is refused,
  exit 2, naming `--dir`. A dir with no `.tree`, made before trees had ids, goes to the first tree
  that claims it, and the claim is said. `status` and `follow` claim nothing.
  The tree's id is random, made at its first claim. It lives in the tree's git-ignored
  `.run-gpu-tree`, beside the tree's path. A tree copied or moved is refused its record, exit 2,
  before any call: remove `.run-gpu-tree`, then name a dir of its own with `--dir`.
  `PEACOCK_TREE_ID`, when set, is the id instead (letters, digits, `.`, `_`, `-`), and no file is
  read or written: for a checkout made anew on every run, as CI's is.
- `prepare` readies the VM. It installs Docker, the NVIDIA Container Toolkit and nsys if missing,
  and opens the GPU's counters to non-root. It pulls the build and run images, each refused unless
  its `peacockdb.inputs` label is this tree's. It holds every card to the run image's driver labels,
  exit 3 ("Images", "The driver"), as `run` does. It generates sf1 in the build image, and fetches
  sf40 with `fetch-sf40.sh`, dev's `~/.config/peacock/peacock.env` on stdin. It copies the run
  image's `/opt/cudf`, by the ID read with its labels, to `~/peacock/cudf-<v>/`, for Nsight on the
  VM itself.
  `prepare --no-sf40` is for the L40S list alone. It reads no env file and fetches no sf40. It
  skips Nsight's setup: no nsys, no counters, no `/opt/cudf` copy, so never exit 4.
  Sirius has a script of its own, `run-sirius.sh`, whose runs go through this runner (*Sirius on
  the H100*). `run-gpu.sh sirius` and `prepare --sirius` are refused, exit 2, naming it.
- `ship [--install <dir>]` sends the staged install (this tree's `cpp/install` by default) and the
  tree's committed testdata to `~/peacock/<i>/`, with the datasets linked in. sf40 is linked only
  when the VM has it. The install must hold `lib/` and `rust-tests/`. It goes as four rsync
  streams at once: `lib/`, `rust-tests/`, the rest of the install, and testdata. Each stream
  compresses with zstd, resumes from `--partial-dir`, compares by checksum, and is tried 5 times,
  15 s × the attempt apart. One that gives up is exit 1. The path from CI's runner is slow and
  lossy: one stream measured 0.24 MB/s.
  Once every stream is done, `ship` stamps what it sent: `~/peacock/<i>/.shipped` gets a line
  `<sha256>  <path>` for each shipped file that `pull` brings home, the sha256 of the VM's copy. The
  file is written whole, through a temp file; lines of other files are kept. A failed ship leaves
  the stamp as it was. The stamp is content, not a time: rsync gives a shipped file dev's mtime,
  and a checkout resets that.
- `run [--detach] <list|filter|bench>` first reads the VM's run image, with no pull: its ID and its
  three labels, in one call. It refuses, exit 2, an image built from other inputs than this tree:
  `prepare` again. It refuses, exit 2, an image without a driver label: publish it again with
  `scripts/env/image.sh`. It holds every card to the driver labels, exit 3, and refuses, exit 2, a
  driver query (`nvidia-smi`) that fails, naming its exit and answer, or lists no GPU. Then it runs
  `run-tests.sh <mode>` in the image of that ID, so a tag moved since the read is not run, as
  container `peacock-<i>`, and follows its log.
  `PCK_TEST_FILTER`, `PEACOCK_BENCH_RESUME`, `PEACOCK_BENCH_CASE_TIMEOUT_S`, `PCK_WRITE_GPU_RESULT`,
  `PEACOCK_PINNED_HOST_CACHE_BYTES` and `PEACOCK_SCAN_READER` pass on when set, and
  `create_nsys_profile.sh` exports the last two on the host. `--detach` returns once the run is
  started. A run in the dir that still goes is refused, exit 2, naming `follow`; so is `ship`.
- **The runner.** Every run, a staged binary's too, is held by a runner on the VM, started with
  `setsid`, so it outlives the session. It waits for the card lock, then runs the container with
  `--init` (`run-tests.sh` as PID 1 would ignore `docker stop`), attached, holding the lock while
  the container lives. Then it removes the container, keeps the run's record and writes the run's
  status. The run's files are in `~/peacock/<i>/`: `run/state` (the runner's pid, the boot id, the
  mode or binary's name, the stamp and the runner's start time), `run/status` (the stamp and the
  code), the log, `logs/<mode or name>-<stamp>.log`, and the record. A run's
  `testdata/calibration/records.tsv` becomes `records-<stamp>.tsv` when the run ends, cancelled or
  killed too, so the next bench's `run-tests.sh` finds no record with rows. A `records.tsv` no run
  holds is kept the same way by the next `run` or `pull`: under the dir's last run's stamp (its runner
  died, or the VM restarted under it), or, with no `run/state`, under the file's own time. A run
  goes while its runner lives: the boot id and the start time tell it from another process that
  took the pid, after a VM restart or within one boot. A call that waits for `run/lock`, held by
  another call on the dir, says so.
  A container `peacock-<i>` that ended with no runner, as a restart leaves it, is removed by the
  next run. One still running with no runner (its runner killed) refuses the run, exit 2, naming
  `cancel`. The container is labelled with the dir's path. Docker's names are the VM's, so another
  user's dir of the same name runs a container of this name; it is never taken for this one, nor
  removed. While that run goes, the card lock orders the two. One its run left behind, ended, or
  running with its runner killed, refuses the run, exit 2, naming its dir: its owner's `cancel`
  removes it, or `--dir` names another dir. `ship`, which runs no container, is not refused by it. If a runner and its client are both killed, the
  container runs on without the card lock, and another dir's run may join it on the card.
- **The card lock**, `/run/lock/peacock-card.lock` (`PEACOCK_CARD_LOCK`), is one for every user of
  the VM, mode 666 so any user can take it. Two runs on one card fail each other's pools. A run
  that waits for it says `waiting for the card` in its log, and `status` says `waiting`.
  `create_nsys_profile.sh` takes it on the host around each pass. `nebius.sh stop` refuses while it
  is held. Every open of it is read-only once it exists: in sticky `/run/lock`,
  `fs.protected_regular` refuses an open that may create a file another user owns.
- Ctrl-C or a TERM on an attached `run` or `follow`, to its process group or to the script alone,
  ends the following alone, exit 130 or 143; a dropped ssh, exit 1. The following runs in a process
  group of its own, which is killed whole. The run goes on, and the message
  names the `follow` command.
- `follow` prints the dir's run's log from its start, live while the run goes, then exits as `run`
  does for that status: 0 and 2 as they are, else 1. No run is exit 2; a run that ended with no
  status (its runner killed, or the VM restarted) is exit 1.
- `cancel` sends the runner a TERM until it ends. The runner gives up its wait for the card, or
  runs `docker stop -t 30` until the client ends, then `docker rm -f`. It writes
  `run-gpu.sh: cancelled` in the log and keeps the status, 143 from the stop. A container with no
  runner is removed. Nothing going is said, exit 0. Exit 1 when the run ended with no status or
  the container stays.
- `status` prints `none`, `waiting`, `running`, `exited <code>` or `ended without a status`, then
  the last 40 lines of the run's log. Exit 2 for none, 5 while it waits or runs, 0 or 1 as it
  exited, 1 with no status.
- `run <name> [--exact <test>]` runs a binary staged in the install's `rust-benchmarks/`, today
  `prototype_fused_benchmarks`. The run image is unchanged, read and given by its ID as `run`
  does: the binary is its `--entrypoint`, with `run`'s mounts, user and hostname and
  run-tests.sh's library path and testdata. Its arguments
  are `--nocapture --test-threads=1`, then `--exact <test>` or `PCK_TEST_FILTER`; giving both is
  refused, exit 2. `PEACOCK_BENCH_RESUME` passes on when set. A name with no executable there is
  refused on the VM, exit 2. It is judged as run-tests.sh judges: a failed exit, a segfault or
  `running 0 tests` in the log is exit 1; the runner judges it, and its line is in the log.
- `pull [--clear]` brings `testdata/benchmark-results/`, `testdata/calibration/` but a going run's
  `records.tsv`, and the device's answers, `testdata/goldens/*/gpu-result*.txt`, into this tree.
  The runs' logs go to `~/.cache/peacock/run-gpu/<i>/`. A file whose sha256 on the VM is its
  `.shipped` line's is skipped without a word, whatever its time here. Each other one comes to a
  temp dir, then:
  - no copy here: it is taken;
  - the copy here is the VM's: nothing changes;
  - the copy here is the stamped one (unchanged here): it is replaced;
  - else it changed here and on the VM. The copy here stays, the pull names it on stderr, and the
    exit is 1 once the rest is home. A run's record, `records-<stamp>.tsv`, that differs here is
    never replaced, stamped or not; `records-metrics.tsv` follows the rules above.

  Each file now the same on both sides gets its `.shipped` line, under `run/lock`, so the next run's
  change to it is taken: a bench's next section in the same file. A dir with no `.shipped`, shipped
  before the stamp, stamps nothing, so each file there that differs here is named.
  `--clear` is refused, exit 2 naming `follow`, while the dir's run goes, before any transfer. It
  checks under `run/lock`, so a run being started counts as going. After the pull it removes from
  the VM, under `run/lock`, each run's record and each log whose copy here has the same sha256, with
  its `.shipped` line. Each other one stays and is named. It never touches `records.tsv` or
  `records-metrics.tsv`. `status` and `follow` of a run whose log it removed say so, and where pull
  keeps it, and exit as the run's status.

| exit | meaning |
|---|---|
| 0 | done |
| 1 | the run failed, a `ship` stream gave up, a run ended with no status, a dropped ssh while following, a container `cancel` could not remove, or a `pull` that kept a file changed here and on the VM |
| 2 | bad input (`nebius.sh`'s 64 too), no `--instance-id`, a stale image, a run in progress (`pull --clear` too) or a container no runner holds, no `prepare` or `ship` yet, a driver query (`nvidia-smi`) that fails or lists no GPU, another tree's dir, a copied tree's `.run-gpu-tree`; `follow` with no run |
| 3 | a card below compute capability 8.0, or one whose driver is older than the run image needs |
| 4 | the counters open only after a restart: `nebius.sh … stop --force`, `start`, then `prepare` again |
| 5 | `status`: the run waits for the card or runs |
| 130, 143 | an attached `run` or `follow` interrupted; the run goes on |
| 75, 69 | `nebius.sh`'s |

`scripts/env/stage-install.sh [--cudf <v>] [--no-release-bench]` makes the install `ship` sends.
It runs at the tree root inside the build image of `<v>`, and refuses another image (exit 2). It
builds and installs the C++ into `cpp/install`. Then it stages, from empty, the gpu test binaries
into `cpp/install/rust-tests/` and the release `peacock_gpu_benchmarks` and
`prototype_fused_benchmarks` into `cpp/install/rust-benchmarks/`, each stripped of debug info.
`--no-release-bench` stages no `rust-benchmarks/`, for an install that runs the list alone, as
CI's does. cargo builds into `target-img-<v>` unless `CARGO_TARGET_DIR` is set. Exit 1 is a failed
build. It runs on nebius-cpu128 ("The CPU-VM build").

A run, end to end, once the CPU-VM build has staged the install on dev:

```
N="scripts/nebius.sh --instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu"
G="scripts/env/run-gpu.sh --instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu"
$N start
$G prepare          # exit 4 the first time: $N stop --force; $N start; $G prepare again
$G ship --install <the staged cpp/install>
$G run list         # or: PCK_TEST_FILTER=<f> $G run bench
$G pull
$N stop
```

**The benchmark, one process per query.** `scripts/env/bench-each.sh --instance-id <id>
[--profile <name>] [--dir <i>] --cases <list> --mode <mode> [--within <cases.csv>] --timeout <s>
--records <dir>` runs each case of the main list at `<mode>` as its own `run bench`, so no process
nears the watcher's 4-hour cap and a crash leaves the next case a fresh CUDA context.
`--instance-id` and `--profile` go to every `run-gpu.sh` and `nebius.sh` call, `--dir` to
`run-gpu.sh` alone. `--instance-id` is required, as for `run-gpu.sh`: without it `nebius.sh` means
nebius-gpu, which runs no sf40, so `bench-each.sh` refuses, exit 2, before any call. `--within`
keeps the queries with an `ok` or `wrong` row in a device list. Per case:

- a section already in the device tree on dev, timed or failed, is kept, so a rerun resumes and a
  timed-out case is not run again;
- else `run bench` with `PCK_TEST_FILTER` naming the case, `PEACOCK_BENCH_RESUME=1`,
  `PEACOCK_BENCH_CASE_TIMEOUT_S=<s>` and `PCK_WRITE_GPU_RESULT=1`. Its exit 1 may be a dropped ssh
  with the run going on: while `status` says so (5), `follow` takes it up to its end;
- then `pull --clear`. Each `calibration/records-<stamp>.tsv` it brought moves to
  `<dir>/<ds>-<q>-<mode>.<attempt>.tsv` by its last row's case, one attempt past the highest there.
  One with no row is removed. The clear has removed the VM's copy. The same pull comes first, before
  any case, so a record a killed run left is set aside first.

**It keeps what this VM measured before.** `ship` sends the committed device tree.
`PEACOCK_BENCH_RESUME=1` keeps a section there whose trailer this device, driver, CUDA, cuDF and
host wrote, and its case is not run. On dev, a section in the device tree counts as measured once
the slug is known. To measure a case again, its section must go on both sides first:

- **The whole mode:** after `ship`, remove `<device>/<ds>.sf<sf>/<mode>.benchmark.txt` under
  `testdata/benchmark-results/`, on the VM (`~/peacock/<i>/`) and on dev, for each dataset of the
  list. The run then measures every case of the mode, and the file holds this run's sections alone.
  A partial run (`--within`, a shorter list) must not do this: the file it commits would lose every
  other case's section.
- **Some cases:** remove just their sections, each from its `== <q>` line to the next `== `, in the
  same file on both sides (on the VM through `$N ssh "cd ~/peacock/<i> && …"`):

  ```
  f=testdata/benchmark-results/<device>/<ds>.sf<sf>/<mode>.benchmark.txt
  awk -v q='== <q>' '/^== / { skip = $0 == q } !skip' "$f" > "$f.new" && mv "$f.new" "$f"
  ```

The device tree is the one the first measured case's pull changed. When the run kept the case's
section instead, so no file changed, it is the tree whose section names the VM's `hostname`. Its slug
is kept in `<dir>/device` for a rerun. Exit 0 when every case has its section, 1 when one has none
(rerun) or a pull kept a file changed here and on the VM (it names it; the records it brought are
set aside first), 2 on bad input, else the `run-gpu.sh` exit that stopped it. The segments then go
home as one record:

```
scripts/calibration/fetch_record.sh <device>/tpch.sf40; scripts/calibration/fetch_record.sh <device>/tpcds.sf40
python3 scripts/calibration/join_records.py --record testdata/calibration/<device>/*.sf40/records.tsv <dir>/*.tsv --out <joined>
python3 scripts/calibration/split_record.py --record <joined> --cases <the device's cases.csv> --out-dir <split>
scripts/calibration/publish_record.sh --from <split> <device>/tpch.sf40 <device>/tpcds.sf40
```

The published records go first: the split refuses a record that lacks any (query, mode) the list
declares, so a run of one mode of a two-mode list needs the other mode's rows. Both modes must then
share one heading (driver, CUDA, cuDF, host); re-measuring one after any of those changes means
re-measuring both. `join_records.py` takes a case's rows from its highest attempt, a name without
one counting as 0, and refuses segments whose headings differ but for the pool's free memory, which it writes as
`<min>-<max>`. `split_record.py --cases` reads a device list's `ok` and `wrong` rows as the cases.
`publish_record.sh` uploads each file under its sha256, reads it back, rewrites its line in
`records.sha256` and moves it to where `fetch_record.sh` puts it.

Nsight runs on the VM itself, over the same door:
`create_nsys_profile.sh --ssh "$N rsh" --host nebius-h100 --remote-dir /home/dmitry/peacock/<i>
--remote-cudf-root /home/dmitry/peacock/cudf-25.02`. Its HBM defaults are an H200's. The
metric set `gh100` fits the H100 too, but the peak does not: set `PCK_BENCH_HBM_PEAK_BW=3.35e12`,
and `PCK_BENCH_HBM_FREQ=10000` ("sf40 baseline").
That is the H100's 2619 MHz memory clock × 2 × 5120 bits, NVIDIA's 3.35 TB/s. `--cases
<cases.csv>` profiles a device list's `ok` and `wrong` rows instead of the main list, the trace
pass by their names; `--device <slug>` reads the pinned records from
`calibration/<slug>/<dataset>.sf<sf>/`.

On 2026-11-04 the first `prepare` took about 21 min: 8 for the two images, 12 for sf40. A second
took about 1 min. The sf1 list ran green in 14 min, each binary at the count this page gives. One
benchmark case, `bench_tpch_sf40_q6_tp1_single`, took 97 ms a run. On 2026-11-08 a `prepare` that
pulled a newer run image, with sf40 all kept, took 15.5 min; that case took 76 ms a run.

### The CPU-VM build

Binaries for H100 runs are built on nebius-cpu128, from the workspace as it stands, uncommitted,
never from a `git pull`: a clone on the VM holds only what was last pushed. Local builds
stay for development. The synced tree has no `.git`, so `build-test.sh` cannot find its image
there: the build is a plain `docker run` of the image `check-build-image.sh` checked and
printed.

```bash
C="scripts/nebius.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1"
$C start
D=$(scripts/nebius-sync.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1)
I=$(scripts/env/check-build-image.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1)
$C ssh "cd ~/$D && docker run --rm --user \$(id -u):\$(id -g) -e HOME=/tmp -v \$PWD:\$PWD -w \$PWD $I scripts/env/stage-install.sh"
rsync -a -e "$C rsh" "nebius-cpu128:$D/cpp/install/" <local install dir>/
$C stop
```

`check-build-image.sh` pulls the build image on the VM, the one of this tree's inputs by its
inputs tag, or `$PEACOCK_BUILD_IMAGE` when set. It refuses it, exit 2, unless its
`peacockdb.inputs` label is this tree's, and prints the ref alone on stdout. The
comparison runs on dev: the synced tree has no `.git`, and the build image's inputs include the
`third_party/cudf` commit the git index pins. Exit 2 is a refused image, a pull that filled the
VM's disk, or bad input; 255 an ssh to the VM dropped, the VM perhaps stopped; any other failure is
`nebius.sh`'s exit.

Another build runs there as `build-test.sh` runs inside its image. Sync to a directory of its own
(`--dest`), so the two `cpp/build`s never meet. Check the image with `--cudf <v>`, and run the ref
it prints. Then, in the same `docker run`, add `-e PEACOCK_IN_IMAGE=1 -e PEACOCK_CUDF=<v>` and give
`scripts/build-test.sh --cudf <v> …`. With `PEACOCK_CUDF` named, a `--cudf` of another version is
refused there, as in a shell `build-test.sh` opens. The multi-GPU build ("Wall-time C++ suites") is
`scripts/build-test.sh --cudf 26.02 --build`, then the same image with
`scripts/build-test.sh --cudf 26.02 -- cmake --build cpp/build --target peacock_multi_gpu_tpch_tests`.

Any other tree file a CPU-VM step reads reaches the VM the same way, with `nebius-sync.sh`. No
cargo registry is mounted and ccache is in `/tmp`, so every build fetches the crates and compiles
the C++ cold. `target-img-25.02/` is gitignored, so it survives the next sync.

### The two idle guards

**The watcher** is `scripts/nebius/idle_watch.py`, run every minute on the VM by the
systemd timer `peacock-gpu-idle.timer`. The timer survives reboots. It reads the VM's instance
id and kind from the install file, `/etc/peacock-gpu-idle.json`:
`{"instance_id": …, "kind": "gpu"|"cpu"}`. install-watch writes it: kind `gpu` if the VM has
`nvidia-smi`, else `cpu`. Without the file the watcher is nebius-gpu's, kind `gpu`. A file it
cannot read or trust gives no id: the watcher stops nothing, logs why, and the hourly checker is
the stop.

On a `gpu` VM, test activity is a process on the card or a running test binary. Build activity
is `rsync`, `cargo`, `cmake`, `ninja`, `nvcc` or `cc1plus`. A `cpu` VM has no card and no
`nvidia-smi` probe. There, test activity is `duckdb` or `aws` (a data fetch), and input on an
ssh terminal (`/dev/pts/<n>`) counts too. Build activity adds `apt-get`, `dpkg`, `git`, `curl`
and the `docker` client; `dockerd` is not a build. The watcher stops the VM through the API:

- after 1 hour with no test activity;
- after 2 hours, measured from the last test, if a build was seen since that test;
- when one test process has run for 4 hours. That is a process on the card, or a test process
  found by name, DuckDB included. A hung CPU-side test is never on the card, and without the
  second it would keep the VM up forever. A terminal has no cap.

The clocks never start before boot, so a fresh start is never stopped on old state. Each tick
appends one JSON line to `/var/log/peacock-gpu-idle.log`, with the card's processes (`card`),
the test processes found by name (`test_procs`), each with its start time, the terminals' last
input (`sessions`), and the `instance` and `kind`. State lives in `/var/lib/peacock-gpu-idle/`.

**The hourly checker** is `.github/workflows/nebius-watch.yml`, scheduled hourly and
dispatchable. It keeps no state. It checks the three VMs, one matrix leg each. Each leg runs
`scripts/nebius/watch.sh <vm> [--instance-id <id>] --profile <name>`:

| leg | options | secrets |
|---|---|---|
| nebius-gpu | `--profile ci` | `NEBIUS_*` |
| nebius-h100 | `--instance-id computeinstance-e00e6yena4nzjgaym0 --profile ci` | `NEBIUS_*` |
| nebius-cpu128 | `--instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1` | `NEBIUS_EU_WEST1_*` |

One leg's failure does not stop another's. A leg is skipped with a notice, not failed, when:

- its secrets are absent: `<vm>: <names> absent; skipped`;
- its profile cannot be created: `<vm>: the <profile> profile could not be created; skipped`;
- its instance no longer exists (`nebius.sh` exit 69): `<vm>: instance no longer exists; skipped`.

So the human may delete a VM, and the watch stays green. If the VM is RUNNING, the leg reads the
watcher's last log line over ssh and passes it to `scripts/nebius/check.py`. It hard-stops the VM
when:

- the line is missing, or more than an hour old (the watcher is dead);
- the line, or the watcher's rule applied to it now, says stop;
- ssh does not answer for 15 minutes.

Any non-zero exit of `check.py` counts as a stop, a crash included. A failed hard stop is an
error, and the leg exits 1. A VM up for less than 10 minutes is skipped until the next hour. The
dispatch input `clock_offset` adds that many seconds to the checker's clock. A test dispatch with
`clock_offset=7200` against an idle VM that has been up for more than 10 minutes should hard-stop
it.

- **Run `install-watch` on each VM before the hourly checker is live**, and again after the VM is
  rebuilt. Without it, the checker finds no watcher log and hard-stops a running VM.
- **Run `install-watch` again after any change under `scripts/nebius/`** once it reaches
  master. The VM's watcher and master's checker must apply the same rule. A checker newer than
  the watcher can read its lines as malformed, and then it hard-stops the VM.
- The tests live in `scripts/nebius/tests/`. Each runs as `python3 <file>`.
- GitHub runs the schedule from master's copy of the file only.
- GitHub delays top-of-hour scheduled runs, and sometimes drops them.
- GitHub disables a public repo's schedules after 60 days with no activity. That silently
  removes the hourly guard. Re-enable the workflow in the Actions tab.

### CI and its secrets

`gpu-tests` ("GPU Tests (nebius-gpu)", in *CI structure*) and `nebius-watch.yml` are the only
jobs in the GitHub Environment `nebius-gpu`. `gpu-tests` runs on nebius-gpu only. The Environment
holds nine secrets:

- `NEBIUS_SA_ID`, `NEBIUS_PUBLIC_KEY_ID`, `NEBIUS_PROJECT_ID`, `NEBIUS_PRIVATE_KEY`: eu-north1,
  for nebius-gpu and nebius-h100;
- `NEBIUS_EU_WEST1_SA_ID`, `NEBIUS_EU_WEST1_PUBLIC_KEY_ID`, `NEBIUS_EU_WEST1_PROJECT_ID`,
  `NEBIUS_EU_WEST1_PRIVATE_KEY`: eu-west1, for nebius-cpu128 (the watch only);
- `NEBIUS_GPU_SSH_KEY`, the login on all three VMs.

`.github/actions/nebius-setup` turns one region's four into a CLI profile, named by its `profile`
input (default `ci`), with the key embedded, in the CLI's own `~/.nebius/config.yaml`. It installs
the ssh key too. For the job's later steps it sets `GPU_HOST_NEBIUS_CONFIG` to that config and
`GPU_HOST_KEY` to the key. `gpu-tests` uses the default profile.

The repo variable `GPU_ALLOWED_ACTORS` is a comma-separated list of logins.
`scripts/nebius/check-actor.sh` fails `gpu-tests` unless both the actor and the triggering
actor are on it. An empty list admits nobody. The coordinator's gh account must be on it.

The Environment has no required-reviewers rule. The writers (alephonea, romak00) are trusted,
and the allowlist with the actor check is the gate. A reviewer rule would block the
coordinator's unattended dispatch.

### Disk

nebius-gpu's boot disk is 96 GB in all, and two chains and CI share it.

- Run `df -h /` on the VM before every build.
- Below 20 GB free, clean what can be rebuilt: stale build and target dirs of your own tree,
  and `~/peacockdb-ci/`, the old CI runner's cache and run dirs, once master's `gpu-tests` no longer ships there.
  `du -xh -d2 ~ | sort -rh | head` shows what is using it. `~/peacock/ci/`, CI's shipped
  install and testdata, may go too, but the next CI run then sends it all again, which takes
  most of its 50 minutes.
- `~/peacock/ci/logs/` gains a `list-<stamp>.log` on every CI run, since `gpu-tests` never pulls.
  They are safe to remove: GitHub's job log holds the same text.
- Below 10 GB free, do not run `prepare`. Record it in the task's detail file as an obstacle.
- Never delete the run or build image a CI run uses, the datasets under `/var/lib/peacock`, any
  chain's `testdata/`, or another chain's tree. Removing the VM's old hand-built envs is the
  human's call.
- Record what you removed in the task's detail file.

On nebius-h100 and nebius-cpu128, run `df -h / /var/lib/peacock` before `prepare` or a fetch. sf40
is about 56 GB, the build and run images about 15 GB, and the Sirius image 2 GB.

- nebius-h100's root is 174 GB. After `prepare` and Sirius's 60 GB is free (2026-11-10). That
  includes an older Sirius tag, 2 GB, which can go when space is short.
- nebius-cpu128's root is 213 GB. After sf40, the tpch database and the build image 89 GB is free.
- A grown disk's root grew at the next boot on both. If `df -h /` still shows the old size, run
  `sudo growpart /dev/vda 1 && sudo resize2fs /dev/vda1`.

### Who stops it

- **Developers and CI stop softly**: `nebius.sh stop`. Exit 2 means another party's run is
  on the card, or DuckDB on the CPU VM; leave it, and the guards take the VM down later.
- **The coordinator stops hard, all three VMs**: `nebius.sh … stop --force` for each, whichever
  chain started it. It does so on entering `completeness approved`, on entering `done`, and before
  every exit. This can cut another chain's run short. The human accepts that (2026-11-03); the cut
  run resumes with `PEACOCK_BENCH_RESUME=1`.
- **The guards stop hard**: the watcher through the API, the checker with `stop --force`.

Contention is accepted. Chains and CI share the VMs. The card lock holds off a second run and a
soft stop, not a hard one: one party's `stop --force` can kill another's run. The loser reruns its
step and does not diagnose it.

### Credential files

Never open a Nebius credential file: `~/.nebius/config.yaml`, `~/.nebius/credentials.yaml`, any
`*.pem` under `~/.nebius/`, and `~/.config/peacock/nebius.yaml`, on the laptop and on a VM, on any
host. That includes the VM's copy in `/root/.nebius/`.
No `cat`, `grep`, `sed`, Read, or redaction attempt: a redaction leaked a private key into a
transcript on 2026-10-14. Reach the cloud through `nebius.sh`. Learn the CLI from
`nebius … --help`.

Only the CLI reads these files, and only its answers to `profile list`, `profile active`,
`config get` and `version` are used. `nebius.sh` and `provision-vm.sh` name
`~/.config/peacock/nebius.yaml`. `nebius.sh`'s CLI calls use `~/.nebius/config.yaml` only when
`GPU_HOST_NEBIUS_CONFIG` names it, as CI's does. Otherwise only `nebius-profiles.sh`'s cut reads it,
through the CLI on a copy. `scripts/env/nebius-profiles.sh` cuts `~/.config/peacock/nebius.yaml`
from `~/.nebius/config.yaml`, on a temp copy: editor-eu and eu-west1 alone, each key embedded,
editor-eu active, mode 600. Both must be service-account profiles: a browser (federation) login acts
as the person, with all their rights, whatever it is called. The kind is read with `config get` on
the copy: `auth-type` must be `service account`, and `service-account-id` and `public-key-id` both
set; a token or an unknown kind is refused too. A profile with a key path gets the file it names
embedded. It refuses, exit 2, naming the profile, when either is missing, is not a service account's
(naming "The human's one-time setup" below), or has a key path naming no file. It prints only the
two names and how many profiles it left out. The cut is checked in its private directory and only
then moved into place. A rerun replaces the file. `nebius.sh` and `provision-vm.sh` run it when
`~/.config/peacock/nebius.yaml` is missing and `~/.nebius/config.yaml` exists, so their first call
on a laptop makes the file. Run by hand, it is a refresh: a profile or key that changed, or the file
removed. The copy holds every profile until the end. It sits in a private directory under
`~/.config/peacock`, which is removed whole on any exit. For a HUP, INT or TERM, a trap of its own
removes the directory, then dies of that signal: without one, a HUP that lands while bash waits for
a command substitution skipped the removal. Dying of the signal, not exiting 130, is what stops a
bash caller, such as a loop around `nebius.sh`. A signal to bash alone waits for the CLI call that
is running, so no CLI outlives the directory. The copy is mode 600 from the start.

### The human's one-time setup

nebius-cpu128 is in eu-west1, on its own service account. Its credentials were set up once, by
hand. A new region repeats these steps.

1. Make a key pair for the service account. Upload its public key in the Nebius web console; the
   console gives the public key id. Keep the private key on dev as `~/.nebius/eu-west1-sa.pem`.
2. On dev, the profile:
   `nebius profile create eu-west1 --endpoint api.nebius.cloud --service-account-id <sa> --public-key-id <key> --private-key-file-path <pem> --parent-id <project>`.
   It keeps a path to the PEM. `nebius-profiles.sh` and install-watch embed the file it names.
   editor-eu and eu-west1 are made this way, as service accounts. A browser login
   (`nebius profile create` with a federation) under either name is refused by `nebius-profiles.sh`
   and `provision-vm.sh`.
3. The four CI secrets, each value on stdin:

   ```
   gh secret set NEBIUS_EU_WEST1_SA_ID --env nebius-gpu
   gh secret set NEBIUS_EU_WEST1_PUBLIC_KEY_ID --env nebius-gpu
   gh secret set NEBIUS_EU_WEST1_PROJECT_ID --env nebius-gpu
   gh secret set NEBIUS_EU_WEST1_PRIVATE_KEY --env nebius-gpu < ~/.nebius/eu-west1-sa.pem
   ```

4. install-watch on the VM (above).

## Remote hosts

| Host | Use | Managed by |
|---|---|---|
| **nebius-gpu** | GPU test suite while shad-gpu is down (L40S, cuDF 25.02, glibc 2.39) | `scripts/nebius.sh`, `scripts/env/run-gpu.sh`; see *Nebius host* |
| **shad-gpu** | Down until further notice; see *Nebius host*. When up: GPU test suite (cudf 25.02, H200-class; old glibc → patch step). The one host without Docker ("shad-gpu", below) | `scripts/build-test-shadgpu.sh` (`--build --push-binaries --patch --run[-detached]` / `--all`, `--run-status`). Resilient rsync + retries — the link is flaky |
| **verda** (when available) | none yet on the image path: `build-test.sh` needs Docker and a git checkout, and an rsync'd tree has no `.git`; never run there since containers-only | — |
| **verda-gpu** | same root volume as verda, with an H200 attached | builds as verda does. `run-gpu.sh` reaches Nebius VMs only; the benchmark and Nsight run on nebius-h100 (*Nebius host*) |
| **nebius-h100** | sf40, the corpus benchmark and its Nsight passes (H100 80GB) | `scripts/env/run-gpu.sh`; see *Nebius host* |
| **nebius-cpu128** | DuckDB, and the CPU-VM build of the H100's install (128 cores, no card) | `scripts/nebius.sh`, `provision-vm.sh`; see *Nebius host* |

- **Testing the regen *mechanism* is not a full regen.** Scope it with `PCK_TEST_FILTER`
  (forwarded to every staged binary; the gpu lib binary takes it inside its `gpu_tests::`
  rung, as the exact names `--list` reports under both) — two or three queries prove the path as well as
  918 do, and a full `UPDATE_CANONICAL=1` run rewrites every golden, where an unrelated
  diff can ride home in an unrelated commit. Note that a binary whose tests all filter out runs zero
  tests and passes, so say which binaries actually executed; and a filter naming a query
  matches no test whose name is a property rather than a query, so exercising those takes a
  filter that matches them or a separate run.
- **A GPU binary needs a fixed amount of free VRAM.** Each measuring binary reserves a
  byte budget: `peacock_tpch_tests` 69 GiB, `peacock_tpchv_tests` 30, `peacock_cudf_node_tests`
  10, `peacock_gpu_tests`, `peacock_plan_tests` and `peacock_join_session_tests` 1 each,
  `test_node_timing` 2, and
  `peacock_gpu_benchmarks` 69 — the tpch figure taken for the same sf40 data, not yet measured
  for the engine's own run. Below its budget a binary does not
  shrink: the pool is not built, and the sf40 pair goes red on rmm's default resource. Read
  `[rmm] pool of N GiB could not be built` at the top of the log first; the
  `cudaErrorMemoryAllocation` failures under it are its consequence. The GPU host is shared,
  so check `nvidia-smi` before debugging a red GPU tier ([#178](tickets/testinfra.md#t178)). Budgets are
  H200 numbers; `PEACOCK_RMM_POOL_BYTES=<bytes>` replaces one for a sweep or another host.
  Two more variables win over the engine the same way: `PEACOCK_PINNED_HOST_CACHE_BYTES=<bytes>`
  sizes the pinned host file cache (`0` is off), and `PEACOCK_SCAN_READER=read_parquet` swaps the
  scan's one-chunk reader for `read_parquet`. A device tier with the cache off is still green, but
  `peacock_plan_tests`' three cache-on cases skip. A benchmark prefills its cases' files first
  ("The prefill" under Benchmarks).
- **`verda` and `verda-gpu` are names for a host, not addresses of one.** They are ephemeral
  Verda Cloud instances, reprovisioned with a new IP, so ssh takes `<user@ip>`, and
  `scripts/list_verda_instances.sh` is what finds it (`VERDA_CLIENT_ID`, `VERDA_CLIENT_SECRET`).
  `ssh verda` resolves nowhere, so a probe of the bare name reports "down" whether the instance
  is up or not. Only shad-gpu has a stanza in `~/.ssh/config`.
- **Comparing files across hosts: use checksums, and `LC_ALL=C sort` for any listing.**
  Two hosts collate `ls`/`sort` differently, so a manifest diff reports differences that
  are pure collation — this produced two false alarms in one session before checksums
  settled it. Compare `sha256sum`/`md5sum` output, not directory listings.
- Rented hosts change SSH host keys on reprovision: `ssh-keygen -R <host>` + re-keyscan
  rather than fighting the mismatch. nebius-gpu is the exception: `nebius.sh` handles its key.
- **Golden regen**: `UPDATE_CANONICAL=1 scripts/build-test.sh --rust-only --run`, locally.
  `recipe-payloads.txt` is not rewritten: its test refuses without
  `PEACOCK_REWRITE_RECIPE_BYTES=1`.
- **A golden that pins a producer against itself proves consistency, not correctness.** Where
  an artifact's only consumer is on the far side of an ABI, the first read by that consumer is
  the first check — until then the text and the digest can agree with each other and with the
  code, and all three be wrong.
  The tpch **embeddings cache is NOT syncable** — a per-host intermediate
  (`fetch_embeddings.sh`, ~1.8 GB, gitignored); regenerate it where you need it.
- **Large runs (test or regen): arm a monitor that reports progress every 5 minutes** —
  progress may stall (flaky links, OOM kills), and a silent stall looks identical to a
  long run.
- **Large CPU + GPU batches run in parallel** — kick off the GPU host run and the
  local CPU run concurrently; neither waits for the other.
- **The device's own answers are a knob, not a flag**: `PCK_WRITE_GPU_RESULT=1` on a gate
  run has the device corpus tier write `gpu-result.txt` beside the cpu's goldens, before it
  asserts against them — so an answer the cpu rejects is still recorded for DuckDB to judge.
  `run-gpu.sh … pull` brings the file home afterwards; on shad-gpu, `--pull-results` (below).
  Any other non-empty value (`PCK_WRITE_GPU_RESULT=26.02`) writes
  `gpu-result-<value>.txt` beside it, which `testdata/.gitignore` lists: one cuDF version per
  committed file. An empty value records nothing, and that is the ordinary case: the gate script
  exports the variable on every cycle, so empty is how a cycle that is not recording says so. The read side is a second knob: `PCK_GPU_RESULT_VERSION=<v>` points the
  `duckdb_gpu_*` cases at `gpu-result-<v>.txt`, which is how a non-25.02 run gets compared at all.
  The coverage guard reads the committed file whatever that is set to, so a versioned file can
  exercise the comparison and can never satisfy the guard. Every one of these files opens with a
  `cudf=` line naming the cuDF that recorded it, and a file whose line disagrees with its name is
  refused by every reader — which is what holds "one version per file" without trusting the value
  somebody typed.

### shad-gpu

shad-gpu is the one host off the image path. It has no Docker, so neither image runs there.
`scripts/build-test-shadgpu.sh` builds on dev against the conda cuDF env `lib/shadgpu-env.sh`
pins, ships the binaries, patches them to a glibc prefix there (`setup-glibc.sh`) and runs them.
It is down until further notice.

- **The patch step uses the build host's glibc.** shad-gpu runs glibc 2.31, so shipped binaries
  are patched to `~/glibc-<version>` there: 2.35 for a 22.04 build host, 2.39 for a 24.04 host
  such as dev. The version is read from `getconf` where the binaries are built. A binary patched
  to a glibc older than its own dies at load with `version GLIBC_2.38 not found`.
- **`--pull-results`** brings `gpu-result.txt` home: only one the gate run itself wrote, by
  mtime against the run-id file. It refuses while a detached gate run is still going.
- **A run that outlives your ssh session** is `--run-detached`, read back with `--run-status`.
  That exits 0 only when the latest run finished with 0. Run state lives in
  `$REMOTE_REPO/.run-state/gate.{sh,log,rc,id}`, outside `cpp/install/`, which the next push
  mirrors with `--delete`.
- **A run beside the gate's checkout** sets `PEACOCK_REMOTE_REPO=<dir>`: every phase then works
  under that directory instead of `/home/info/peacockdb`. Create `<dir>/cpp` and
  `<dir>/testdata` first: rsync makes no parent directories.

## Build and run

One path everywhere but shad-gpu. Every build runs in a build image, through
`scripts/build-test.sh` ("Local build workflows and caches"). Every device run runs in a run
image, through `run-gpu.sh` (*Nebius host*). A host needs only Docker. shad-gpu has none, so it
keeps its own scripts (*Remote hosts*, "shad-gpu").

### Images

A build image and a run image per cuDF version, built from `docker/` and published on
`ghcr.io/asymptote-tech/`. `<v>` is a version with a committed spec in `docker/conda/`: 25.02,
25.10 or 26.02. 25.10 is for CI only: a build image and no run image. A version is build-only
when `docker/pins.env` has no `DRIVER_MINIMUM_<v>`. The Sirius image is a third kind, at 26.08
alone, its extension's cuDF, which has no spec (*Sirius on the H100*). Sizes are docker's, in GB of
10^9 bytes.

| image | holds | size (25.02, 25.10, 26.02) |
|---|---|---|
| `peacockdb-build:cudf-<v>` | every build mode: rust-only, the FFI build, `--features gpu`, the staged binaries | 10.0 GB, 10.8 GB, 9.74 GB |
| `peacockdb-run:cudf-<v>` | the runtime of the same cuDF and `run-tests.sh`; nothing to build with | 5.09 GB, none, 6.17 GB |
| `peacockdb-sirius:cudf-26.08` | Sirius's prebuilt extension, Python DuckDB 1.5.6 and the runner `docker/sirius-bench.py` | 1.97 GB, at 26.08 |

Each image carries three tags. `:cudf-<v>` is the latest published from master.
`:cudf-<v>-in-<h>`, the inputs tag, names what it was built from: `<h>` is the first 12 hex digits
of the sha256 of its `peacockdb.inputs` lines (`image_inputs_tag` in `scripts/lib/image-inputs.sh`).
A tree finds the image of its own inputs by it: `image-ref.sh`, `build-test.sh`, `run-gpu.sh`,
`check-build-image.sh` and `bootstrap-vm.sh` all do, so none needs `:cudf-<v>` to have moved. `:cudf-<v>-<commit>` names the commit it was built
from, 12 hex digits; the label `org.opencontainers.image.revision` holds the same commit.
Pulling needs no login: `docker pull ghcr.io/asymptote-tech/peacockdb-run:cudf-25.02`.
No image holds a secret, a host or Claude Code. Each runs as any uid: pass
`--user "$(id -u):$(id -g)"`. The default user is `peacock`, uid 1000, never root.

#### The build image

- `/opt/cudf` is the cuDF prefix (`CUDF_ROOT`), package for package the version's spec. For 25.02
  and 26.02 that is the nebius-gpu environment the committed device answers came from. Its `bin/`
  is not on PATH, and its `lib/` is not on the loader path: an FFI test binary run in the image
  needs `-e LD_LIBRARY_PATH=/opt/cudf/lib`, or it exits 127 on `libcudf.so`.
- nvcc 12.9.86 in `/opt/nvcc`, gcc 12 (25.02) or 14 (25.10, 26.02) as `CC`/`CXX`, cmake, ninja,
  rust, ccache, patchelf. `scripts/build.sh` needs `--cudf_ROOT /opt/cudf --gcc-version "$GCC_VERSION"`.
- DuckDB 1.5.4 with its tpch and tpcds extensions in `/opt/duckdb-ext`. The image sets
  `PEACOCK_DUCKDB_EXTENSION_DIR`, so `generate_testdata.sh` installs them offline.
- Python 3.13 in `/opt/venv`, exactly `docker/venv.lock`: the versions the committed costs ran on.
- git, gh, ssh, rsync, jq, aws and nebius, with no configuration.
- What a configure fetches is prefetched: rapids-cmake, flatbuffers and gtest. With the tree's
  `third_party/cudf` checked out and a cargo registry mounted at `/opt/rust/cargo/registry` (filled
  once by `cargo fetch` with the network on), the build and data generation run under
  `--network none`.
- HOME is not writable for a uid the image does not know. Set `-e HOME=<a mounted directory>`
  when a tool needs one.

#### The run image

The binaries and data are mounted, never in the image:

    docker run --rm --gpus all --user "$(id -u):$(id -g)" --hostname "$(hostname)" \
      -v <staged cpp/install>:/peacock/install:ro -v <testdata>:/peacock/testdata \
      ghcr.io/asymptote-tech/peacockdb-run:cudf-25.02 list

- `--hostname` gives the container the machine's name, which a benchmark writes as `host=`.
  Without it the container's own name, its id, is written instead. A run split into several
  `docker run`s needs the same name in each: a resumed segment keeps only the sections whose
  `host=` is its own. Resuming needs `-e PEACOCK_BENCH_RESUME=1` on the `docker run`, which
  passes none of the caller's environment through.
- `/peacock/install` is a staged `cpp/install`, built in the build image of the same version:
  `lib/libpeacock_gpu.so`, `bin/peacock_*_tests`, `rust-tests/` and, for `bench` and
  `run prototype_fused_benchmarks`, `rust-benchmarks/`. Read-only.
- `/peacock/testdata` is the repository's `testdata/` with its datasets. Read-write: a run writes
  `benchmark-results/` and the calibration record.
- The entrypoint is `/opt/run/run-tests.sh <list|filter|bench>`. `list` is the L40S list
  (*Nebius host*). `filter` runs the list with every rust binary but
  `peacockdb_core_gpu_lib` narrowed by `-e PCK_TEST_FILTER=<f>`; the C++ suites and the lib's
  device rung run whole. Beyond the usual failures, it fails when the filter matches no test in the
  narrowed binaries. `bench` runs the benchmark binary and refuses a
  `calibration/records.tsv` that still has rows. Under `run-gpu.sh` it never meets one: the runner
  keeps each run's as `records-<stamp>.tsv`.
- Exit 0 is green, 1 a binary failed, ran no test or crashed, 2 a bad argument or input.
- **The driver.** The label `peacockdb.driver-minimum` is the oldest driver the image's CUDA
  runtime runs on: 535.104.05 for 25.02, 575.57.08 for 26.02. Read it with
  `docker image inspect --format '{{index .Config.Labels "peacockdb.driver-minimum"}}' <image>`
  and compare it with `nvidia-smi --query-gpu=driver_version,compute_cap --format=csv,noheader`,
  one line a card. The binaries carry cubins for compute capability 8.x and 9.x. A card of 10 or
  later JIT-compiles their PTX and needs the driver of the label `peacockdb.driver-minimum-ptx`,
  575.51.03, with either image. A card below 8.0 runs none of their device code. `run-gpu.sh`
  holds every card to these, exit 3.
- **A binary run by hand** needs the library path: the shipped binaries carry no RUNPATH. Add
  `--entrypoint /peacock/install/bin/<binary>`,
  `-e LD_LIBRARY_PATH=/peacock/install/lib:/opt/cudf/lib` and
  `-e PEACOCK_TESTDATA_DIR=/peacock/testdata`.

#### Rebuilding and publishing

- `scripts/env/image.sh build <build|run|sirius> <v>` builds from the working tree. `--dry-run` prints
  the `docker build` line instead.
- **A plain build**, from the repository's root: `docker build -f docker/<build|run>.Dockerfile .`,
  with `--build-arg CUDF=<v>`, or none for 25.02. It builds what `image.sh build <kind> <v>` builds,
  layer for layer, less `image.sh`'s labels. Each pin's `ARG` defaults to its `docker/pins.env`
  value, and `CUDF_SUBMODULE` to the index's `third_party/cudf`; `test_pins.py` holds them equal.
  The image has no `peacockdb.inputs` label, so `build-test.sh`, `run-gpu.sh` and `bootstrap-vm.sh`
  refuse it, naming `image.sh`. The pins are defaults rather than one file the build reads because
  `FROM`, `ENV` and `LABEL` cannot read a file, and a `COPY` of `pins.env` would make any pin
  change rebuild the 7.5 GB cuDF layer.
- **The commit tag comes only from a clean tree**: `git status --porcelain` empty, untracked files
  included. A dirty build gets `:cudf-<v>` and the inputs tag, and the revision `<commit>-dirty`.
- `scripts/env/image.sh push <build|run|sirius> <v>` pushes the inputs tag and the commit tag.
  `--moving` pushes `:cudf-<v>` too. It refuses unless HEAD's commit tag, the inputs tag and
  `:cudf-<v>` all exist locally and are one image. So: commit, build, push.
- `image.sh build run <v>` and `push run <v>` refuse a build-only version, exit 2.
- **From a host**, docker must be logged in to ghcr.io with a token holding `write:packages`:
  `gh auth refresh -s write:packages`, then
  `gh auth token | docker login ghcr.io -u <github user> --password-stdin`. A package pushed for
  the first time can be private: check its visibility in its settings and set it public.
- **From GitHub**, `.github/workflows/images.yml`:
  `gh workflow run images.yml -f kind=<build|run|sirius|all> -f cudf=<v|all>`. GitHub can dispatch it
  only once master holds it. A dispatch runs the workflow and the commit of the ref it names
  (`--ref`, master by default). Only a dispatch on master moves `:cudf-<v>`; one on another
  branch pushes the inputs and commit tags alone, so the chain's earlier trees keep their image.
  One job per image, pushing with the job's own token. A build-only version gets no run job. The
  Sirius job alone gets the storage keys, and runs the image's self-test before its push. If
  the job's push is denied, give this repository the Write role under the package's "Manage
  Actions access".
- **A tree whose images were never published.** `run-gpu.sh prepare`, `check-build-image.sh` and
  `bootstrap-vm.sh` pull the image of the tree's inputs tag. When the registry has no such tag
  (docker's "not found" or "manifest unknown"), they stop with exit 2. The message names the tag and
  the dispatch that publishes it: `gh workflow run images.yml --ref <branch> -f kind=<kind> -f
  cudf=<v>`. A pull that fills the disk (space or inodes) stops with exit 2 too, naming what to
  look at: on a VM, `scripts/nebius.sh <options> ssh 'docker system df; df -h; df -i'`. A dropped
  ssh (255), or a VM nebius.sh finds not RUNNING (1), names the VM perhaps stopped:
  `nebius.sh status`, `start`, then the step again. Any other failed pull, such as a network
  error, keeps docker's exit and names the same dispatch in case.
- **The runner's disk.** A standard runner has 14 GB. The largest build holds 12.2 GB at once:
  the 26.02 run image holds its 6.09 GB prefix twice, in its stage and in the final copy. A build
  image peaks at about 10.6 GB, its 7.5 GB conda layer beside micromamba's downloads. So a job
  first removes the runner's preinstalled SDKs, and stops if less than 16 GB is left.
- The tests are `scripts/env/tests/`, each run as `python3 <file>`, locally or in the build image.
  The cost-report job runs them in the build image, but for eight. Five run on the runner, whose
  uid the image does not know: `test_fetch_sf40.py` and `test_image.py` need a locale that sorts
  unlike C, en_US.UTF-8, which the image lacks (#309); each fails without one rather than skip.
  `test_bootstrap.py` and `test_provision.py` need a user name, as the VM's and the laptop's own
  user has, and `test_ssh_retry.py` too: it runs the real ssh, which refuses a uid with no name.
  `test_image_any_user.py`, `test_run_image.py` and `test_run_tests.py` need the images built, and
  run by hand; `test_run_image.py` also a staged install per version, named by
  `PEACOCK_STAGED_INSTALLS=<dir holding cudf-<v>/>`. `images.yml`'s run job runs
  `test_run_tests.py` on the image it built, which `IMAGE` names; it needs no GPU.

### CPU VMs

A developer works on a CPU VM: builds run in the build image there, and so do the DuckDB runs that
want its 128 cores. The developer readies it from their own machine, the laptop, with
`scripts/env/provision-vm.sh`, which runs `scripts/env/bootstrap-vm.sh` on the VM. Each has
`--help`. nebius-cpu128 is such a VM (*Nebius host*).

#### Trust

The VM holds only what every run there may use: the S3 read key, a fine-grained PAT scoped to the
repository, the developer's key to the GPU hosts, and the keys of the two Nebius service accounts
the developer's own CLI uses, editor-eu and eu-west1, in `nebius.yaml`. Whoever is on the VM has
those accounts' rights: they start, stop and reach the Nebius VMs. Never the S3 writer key, never
another secret. The developer's user is in the docker group, which is root.

The PAT's Contents and Actions write let work on the VM push its branch and dispatch
`pipeline.yml` on it. That code then runs in CI with CI's secrets: the nebius service-account key,
the GPU hosts' ssh key and `S3_*`. The `nebius-gpu` environment has no protection rule, so the
ensemble runs device steps without a person. So CI's S3 secret stays a read-only key too.

- **Developers on one VM** are separate Linux users. But every one of them is in the docker group,
  which is root, and has sudo. So each can read the others' PAT and keys. Share a VM only among
  people who trust each other.
- **`peacock.env` holds only the storage keys** and may be passed between developers. The PAT, the
  GPU key and `nebius.yaml` are personal: never forward them. `provision-vm.sh` refuses a
  `peacock.env` with any other key, naming the key and never its value. Use the read key: nothing
  tells it from the writer key.

#### A fresh VM

Once per developer:

1. Get `peacock.env` from whoever administers the storage: the four storage keys (below).
2. Have someone create the VM: Ubuntu, with a login user that has sudo and your ssh key. Its disk:
   80 GB for one developer, 100 GB for a VM two developers share. One developer's rust-only build
   in the build image needs about 30 GB free; two developers' builds on one VM took 100 GB.
3. Your Nebius profiles, editor-eu and eu-west1, are service accounts' (*Trust*). Have whoever
   administers the Nebius project register a public key of yours with each of the two service
   accounts, then make each profile as "The human's one-time setup", steps 1 and 2, does, with that
   account's id, your key's id and the project's id.
4. Your GPU key's `.pub` must be accepted by the GPU VMs' login user (*Nebius host*). Someone whose
   key it accepts already appends yours, on nebius-gpu and on nebius-h100, each running:
   `scripts/nebius.sh --instance-id <id> ssh 'cat >> ~/.ssh/authorized_keys' < gpu_ed25519.pub`.
5. On the laptop, in a clone of the repository,
   `scripts/env/provision-vm.sh <login>@<address> --env <the file you got> --gpu-key <your key>`.
   When `~/.config/peacock/nebius.yaml` is missing, it cuts that file from your nebius CLI's
   profiles first ("Credential files"). Your editor-eu and eu-west1 must be service-account
   profiles ("The human's one-time setup"); a browser login is refused.
   `scripts/env/nebius-profiles.sh` by hand only refreshes the file.
   The laptop needs bash 4.4 or later; on macOS, `brew install bash`.
   It prints a GitHub token recipe: make the token on GitHub and paste it. It ends in Claude
   Code's login: open the URL it prints and finish there.
6. Every provisioned VM's clone is `~/peacockdb`, and `run-gpu.sh`'s default `--dir` is the local
   tree's directory name, so it is `peacockdb` for every developer; on a GPU VM every developer is
   the same login user, so the second tree to reach `~/peacock/peacockdb` there is refused as
   another tree's dir. Pass `--dir <a name of your own>`, your user name say, to every `run-gpu.sh`
   call.

**What `provision-vm.sh` does.** Every argument is checked before anything is written, but for a
missing `nebius.yaml`, which is cut among the checks and stays when a later one refuses. A rerun
skips what is done.
- On the laptop, in `~/.config/peacock/` (mode 700, each file 600): `peacock.env`, copied from
  `--env`, which is needed only while it is missing, with every CR dropped and a final newline;
  `github-pat`, the token, asked for when missing or with `--new-pat`. The token must be
  `github_pat_…` and able to read the repository; gh checks it with the token in its environment,
  never its argv.
- The GPU key is taken, never made. `--gpu-key` names a private key the GPU hosts already accept,
  with its `.pub` beside it; `~/.config/peacock/gpu_ed25519` by default. A missing key or `.pub`
  is refused, naming `--gpu-key`. The GPU VMs' login user must accept its `.pub`: `nebius.sh`
  offers this key in place of ssh's default key files on the VM, and on the laptop when it is the
  default `~/.config/peacock/gpu_ed25519` (*Nebius host*, "The scripts").
- `~/.config/peacock/nebius.yaml` is checked with the laptop's `nebius` (PATH, or
  `~/.nebius/bin/`), through `--config`. `provision-vm.sh`'s own calls never use the CLI's
  `~/.nebius/config.yaml`; only the cut below reads it, through the CLI on a copy. `nebius.yaml`
  must hold editor-eu and eu-west1 and nothing else, each a service account's with its key
  embedded: a key path names a file the VM lacks, and a browser login would act as you on the VM.
  A missing file is cut first by `nebius-profiles.sh` where `~/.nebius/config.yaml`
  exists; its refusal is exit 2, its message as it is, before any ssh. The cut file stays when a
  later check refuses. Without `~/.nebius/config.yaml` a missing file is refused, and so are a
  profile more or less and a key path, each naming `nebius-profiles.sh`. A profile that is not a
  service account's is refused naming "The human's one-time setup". No CLI is refused naming its
  installer, and a `profile list` the parser does not know naming the CLI's version.
- As `<login>`, with sudo: groups `docker` and `peacock`; your Linux user (`--user`, your laptop
  user name by default) in both, with `<login>`'s `authorized_keys` and passwordless sudo.
- Then, when the laptop has `~/.config/peacock/authorized_keys`, a user per key in it, named as
  the key's comment, `<user>@<host>`: made if missing, its shell set to bash, passwordless sudo,
  and the key added to its `authorized_keys`, whose other keys stay. Not `docker` or `peacock`:
  sudo is enough to join them. Blank and `#` lines are skipped; a line that is not
  `<type> <key> <user>@<host>` (options before the key included), or names root, is refused by
  line number before any ssh. A key gone from the file stays on the VM, as does its user.
- As your user, over ssh, on every run: `bootstrap-vm.sh`, `--ref <branch>` passed on, master by
  default. It skips what is done, and refuses a `--ref` the VM's clone is not on.
  Then the secrets, on ssh's stdin alone: `peacock.env`, the GPU key pair as
  `~/.config/peacock/gpu_ed25519` and `.pub`, and `nebius.yaml`, each a file there, mode 600,
  copied and never read, staged in a directory of their own under `~/.config/peacock`, never
  `/tmp`, removed on any exit; the PAT into `gh auth login --with-token --insecure-storage`, kept
  by gh and not a file of ours, then `gh auth setup-git`. The PAT is never in the VM's
  `peacock.env`. Then git's identity, your laptop's `user.name` and `user.email`.
- Every ssh goes through `scripts/lib/ssh-retry.sh`, over one connection per user on the VM,
  opened at that user's first ssh and closed at the end: a link that drops packets fails a new
  connection now and then, and a run makes two rather than one per step. Opening one that fails
  before authenticating is tried again, six attempts in all, 5, 10, 20, 40 and 60 s apart; a
  session that may have run is never run twice. Should a connection drop mid-run, each later ssh
  connects alone, retried the same way.
- The VM goes into the laptop's `~/.config/peacock/vm` as `<name> <user>@<address>`; `--name` is
  the address by default.
- Last, `claude auth login` over `ssh -t`, unless Claude is logged in there already. It needs a
  person at a terminal. With stdin not a terminal (`</dev/null`, a script) the login is skipped and
  the run still exits 0. It prints the command to run instead, on stderr:
  `Claude Code is not logged in on <user>@<address>: run ssh -t <user>@<address> 'DISABLE_AUTOUPDATER=1 ~/.local/bin/claude auth login'`.
  The path is spelled out because a plain `ssh <host> <command>` has no `~/.local/bin` on its PATH.
- `provision-vm.sh --new-pat` replaces the PAT on the laptop and on every VM in `vm` it reaches.
  It names each VM it cannot reach.

**`bootstrap-vm.sh [--ref <branch>] [--cudf <v>]`** prepares the machine, as a user with sudo, never
root. `provision-vm.sh` runs it; it is also one file you can fetch from the repository's raw view
and run by hand. After one `apt-get update` it installs what is missing: git, curl and python3;
Docker (`docker.io`); gh at `GH_VERSION` in `/usr/local/bin`, from the tarball the image takes;
nebius at `NEBIUS_VERSION` as `/usr/local/bin/nebius`, from the URL the image takes, checked against
`NEBIUS_SHA256`, so `nebius.sh` finds it on PATH; Claude Code at `CLAUDE_CODE_VERSION` with
`superpowers@claude-plugins-official`. It makes the machine's data directory (below). It clones the
repository into `~/peacockdb`, at `--ref` or master; a `--ref` other than the branch an existing
clone is on is refused, naming both. It pulls the build image of cuDF `--cudf`, 25.02 by default,
and refuses one whose `peacockdb.inputs` label differs from the clone's inputs, naming each
(`scripts/lib/image-inputs.sh`). In that image it fills cargo's registry and generates sf1. Last,
it checks out the clone's `third_party/cudf`. A step already done is skipped.
- The plugin cannot be installed at a commit: the marketplace pins it. Only the record's
  user-scope install counts, the one `claude plugin install` and `update` write; a project's install
  is not the developer's. When that is not at the pin, the marketplace's local copy is refreshed
  first, `claude plugin marketplace add` when it is unknown, else `marketplace update`, since an
  install reads that copy. Then a missing plugin is installed, and an installed one at another
  version is updated (`claude plugin install` leaves an installed plugin as it is). The record must
  then hold `SUPERPOWERS_VERSION` at `SUPERPOWERS_SHA`. When the marketplace gives another
  version, the refusal names it, and the two pins must be bumped to it; an update that changed
  nothing, an install that recorded nothing, a failed `claude` step and a record of another shape
  are each refused by name, exit 2.
- `~/.bashrc` gets `DISABLE_AUTOUPDATER=1`, so Claude Code stays at its pin.

**By hand, without `provision-vm.sh`:** run `bootstrap-vm.sh`, log out and in again (for the
docker group), then: `claude`, then `/login`; gh with a fine-grained PAT, below;
`git config --global user.name` and `user.email`; the storage keys in
`~/.config/peacock/peacock.env`.

**gh's token** is a fine-grained PAT, never the OAuth token plain `gh auth login` makes, which
reaches every repository the user can. On GitHub: resource owner `asymptote-tech`, only the
`peacockdb` repository, an expiry; permissions Contents read-write, Pull requests read-write,
Workflows read-write, Actions read-write, Commit statuses read, Metadata read. Then
`gh auth login --with-token --insecure-storage`, paste the token, Enter, Ctrl-D: it is read from
stdin, so it is in no argv and no shell history. `--insecure-storage` writes it to
`~/.config/gh/hosts.yml` rather than a desktop keyring. Then `gh auth setup-git`.

#### The env file

The storage keys, in a docker env file, `NAME=value` a line:

    AWS_ACCESS_KEY_ID=…
    AWS_SECRET_ACCESS_KEY=…
    AWS_ENDPOINT_URL=https://storage.eu-north1.nebius.cloud:443
    AWS_REGION=eu-north1

That is the whole of the laptop's `peacock.env`; blank and `#` lines are skipped, as docker
skips them, and any other key is refused by name. On a VM, `~/.config/peacock/peacock.env` is the
laptop's, byte for byte. Nothing on the VM names the GPU key: `nebius.sh` takes
`~/.config/peacock/gpu_ed25519` itself.

#### What a VM holds

- **The data directory** is the machine's, shared by its developers: `/var/lib/peacock`, or
  `$PEACOCK_DATA_DIR`. `bootstrap-vm.sh` makes it with sudo: group `peacock`, setgid, mode 2775,
  owned by the user who ran it. `provision-vm.sh` puts every developer in `peacock`. What
  `bootstrap-vm.sh` writes there is written under umask 002, the generator in the build image
  too. So one developer reuses another's sf1, takes their locks, and clears a
  crashed `.partial` they left. cargo's registry stays per user.
- **third_party/cudf.** The C++ configure, the FFI build's too, reads cuDF's cmake files from the
  clone's own `third_party/cudf`. `bootstrap-vm.sh` checks it out last, as
  `git submodule update --init --depth 1 third_party/cudf`, so a failed fetch stops no other step;
  it exits 2 naming the commit. The checkout and the sf1 links before it are made under one lock
  in the clone's git dir, `peacock-clone.lock`, so two runs at once never both make a link. Nothing uses a
  `<data dir>/cudf/` directory; one left on a machine can be removed.
- **The registry** is `~/.cache/peacock/cargo-registry`. `bootstrap-vm.sh` runs
  `cargo fetch --locked` for the clone in the build image, the clone mounted read-only at
  `/peacock/tree`, under a lock, so two runs never write it at once. The clone is not mounted at
  its own path: a path in a home can cross the image's `/home/peacock`, mode 750, which only
  uid 1000 enters.
- **The data.** `<data dir>/<hash>/` holds `tpch.sf1` and `tpcds.sf1`. The hash is over the
  clone's `generate_testdata.sh`, the `DUCKDB_VERSION` pin and the generator's arguments
  (`scripts/lib/data-inputs.sh`). With none for the hash, `bootstrap-vm.sh` generates one in the
  build image, with `--network none`, under a lock, the set's `.partial` mounted at
  `/peacock/stage`; `run-gpu.sh prepare` does the same. Two runs at once generate it once. A set
  appears only complete. An old set is removed by hand. The clone's `testdata/tpch.sf1` and
  `testdata/tpcds.sf1` are links to the set. `bootstrap-vm.sh` links an entry that is missing,
  dangles or links into the data directory, so a moved hash repoints it; anything else there, a
  directory, a file or a link elsewhere, is the developer's own set, kept and named.
  `build-test.sh` mounts a link's target read-only where it points, so the tests read it in the
  container, and refuses a dangling one.
- **sf40**, on the H100 and the CPU VM: `scripts/env/fetch-sf40.sh tpch.sf40 tpcds.sf40` fetches
  each from its bucket into `<data dir>/<dataset>/`. The keys come from `peacock.env`, or stdin
  with `--env -`, and reach aws alone. Each file is checked against the bucket's `manifest.json`
  size, and a second run fetches nothing it holds. Then the set's aggregate sha256 is checked
  against `scripts/env/sf40.sha256`, one line a dataset; an unpinned one is printed. Without an
  aws CLI it installs the pinned one into `~/.local/aws-cli`.
- **DuckDB**, on the CPU VM: `scripts/env/install-duckdb.sh` installs `/usr/local/bin/duckdb` at
  `DUCKDB_VERSION`, from the zip the build image takes, checked against `DUCKDB_SHA256`.
- **The DuckDB database**, on the CPU VM:
  `benchmarks/duckdb_minimal.sh --dir /var/lib/peacock --sf 40 --skip-download` imports the
  fetched `tpch.sf40` parquet into `/var/lib/peacock/tpch.sf40.duckdb`. `--skip-download` is
  needed: without it the script lists the bucket with a bare `aws` and aws's own credentials, and
  the VM keeps its keys in `peacock.env` alone. On 2026-11-04 the database was 32.7 GiB. The
  import took 392 s, and the whole run, with its golden checks and timings, 9 min 16 s.
  `--dataset tpcds --build-only` builds `/var/lib/peacock/tpcds.sf40.duckdb` the same way, every
  parquet file a table, and times nothing. The corpus run, `--cases`, `--answers` and
  `--results`, is under "Corpus benchmarks".
- **Fetch times**, on 2026-11-04: on the CPU VM 6 min 41 s, on the H100 about 12 min. A second
  run fetches nothing: 28 s on the CPU VM, with the parquet in the page cache.

## Benchmarks

### Corpus benchmarks — `peacock_gpu_benchmarks` (scripted)

Its own case list, `peacockdb-core/tests/common/corpus_benchmark_cases.inc`, and deliberately not
the correctness gate's: the two disagree about sf on purpose. Correctness runs at sf1, where a wrong
answer is legible in six million rows; at sf1 a query is mostly the host prologue, so the rows worth
timing are at sf40 and the rows worth checking are not. The list is written from the registry:
every tpch and tpcds row's enabled device cells (`gpu_*`), timed at sf40. Today that is 650 cases
over 130 queries, the two rowgroup modes among them. Nobody edits it by hand. A rust-only test
holds it to the registry, mode by mode, and rewrites it from the registry under `UPDATE_CANONICAL`:

```
UPDATE_CANONICAL=1 scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core \
    --test test_corpus_goldens -- the_benchmark_cases_follow_the_registry
```

A second test there holds each timed (query, mode) to `corpus_cases.inc`'s device column.

The committed `h200/` tree holds the 26 cases the list named when it was measured, before the list
followed the registry: tpch q1, q6 and `shuffle_additive_avg` at all five modes; q17, q19,
`aggregate_groupby`, `filter_project`, `shuffle_additive`, `shuffle_stddev` and `nested_loop_join`
at `tp1_single`; tpcds q37, q82, q84 and q85 at `tp1_single`. Those are its cases as the
hand-written list stood at a5c852e4 on master, fixed since: `h200/cases.csv`,
and `h200/` is held to it. It goes with `PREDATES_PROVENANCE` once the H200 is run again (#226).

Every per-device case list is `testdata/benchmark-results/<device>/cases.csv`. A device tree that
holds one is held to it; a tree without is held to the whole main list. A list's `ok` and
`wrong` rows are main-list cases, at modes the main list carries for them (`h200/` exempt).
`duckdb-cpu128/` holds DuckDB's results, not a device's: the tree checks pass it by (DuckDB's
side, below). A list's
first line is `dataset,sf,query,modes,status,note`, and a row splits at its first five commas:
- `dataset`, `sf`: as the main list writes them, `tpch` and `40`;
- `query`: the main list's ident, `_` kept (`aggregate_groupby`);
- `modes`: mode idents `|`-joined, no spaces (`tp1_single|tp4_sized`); empty when skipped;
- `status`: `ok`, `skipped` or `wrong`;
- `note`: the rest of the line, commas allowed. A skipped row's reason, a wrong row's `#NN`
  ticket, empty for `ok`.

A case appears once. `parse_device_cases` and `render_device_cases` in `test_support` are the one
reader and writer; `every_device_list_parses` reads each committed list. Scripts read a list
through `scripts/calibration/device_cases.py`, which prints its `ok` and `wrong` rows
(`<csv> [--dataset <ds>] [--mode <mode>]`, tab-separated, file order). Both readers are tested
against `testdata/fixtures/device-cases.csv`. `device_lines` writes a device's rows from its tree:
an `ok` row at the modes with a timed section, a `skipped` row with the first failure's reason
when there is none, and a `wrong` row where the list as it stands marked one, since the tree knows
no tickets. The main list,
`corpus_benchmark_cases.inc`, is in macro form.
`nested_loop_join` reads region and nation, which do not grow with sf, so its rows describe the
host prologue. At the two rowgroup modes a scan is one
call per row group, a thousand-odd per pass, so those six cases are most of the H200's record — 254
thousand rows, 26 MB for tpch, too large for git; tpcds's is 1,060 rows. The records live in the
`calibration` bucket under their sha256, and `testdata/calibration/records.sha256` names the ones
that go with the committed tree. The 26 on an empty H200 took an hour (3,602 s), most of it q1 and
`shuffle_additive_avg` at the rowgroup modes, ~90 s and ~44 s a pass, eleven passes each.

**A failed case, and a rerun.** A case that panics on the device writes its section as the record
of the failure, and its test fails; the next case runs. The record is one status line, the panic
message on one line, then the run's five provenance lines:

```
== q11
status=failed reason=<the panic message>
device=NVIDIA H100 80GB HBM3
driver=580.95.05
cuda=12.9
cudf=25.02.02
host=gpu-host
```

A measured case's rows are appended before its section is written, since the section is what a
resumed run keeps: a crash between the two leaves no section, and the case is measured again. A
case that fails appends no rows. If the record refuses a measured case's rows, the case is
recorded as failed with the record's reason, and the record holds none of its rows: a write
that stops partway is cut back to the length before it. A case that kills the process, a
segfault or an abort, writes nothing.

A run measures every case it is given, whatever its file holds. `PEACOCK_BENCH_RESUME=1` makes it
resume instead: a section is kept, its case not run, and a `kept` line printed, when its trailer
is the seventeen keys below in order with this run's five last, and its every node carries its
batches. A failed case, a case never reached, one measured on another device, driver, CUDA, cuDF
or host, and an older binary's section without the batches or the load are run again. Use it only
to finish a run that was cut short — preempted, or stopped by the idle watcher — with the same
binary: the five do not name the build, so a resumed run after a rebuild of the same format keeps
the old binary's numbers. `0` or unset
measures everything; any other value is refused. A captured run writes no section and keeps
none. A resumed run's record holds only the cases it ran, and `split_record.py` refuses a record
short of the list, so a resumed run's record is not published today.

`PEACOCK_BENCH_CASE_TIMEOUT_S=<s>` bounds each case of a plain run, prefill included. A case still
running after `<s>` seconds gets the section `status=failed reason=timeout: the case ran past <s> s`
with the five, and then the process aborts: a hung case cannot be unwound, and an abort runs no
C++ or CUDA static destructor, which could block on the hung device work. `run-tests.sh` reads the
SIGABRT as a failed binary, exit 1. The cases after it in that
process do not run. A resumed run measures a failed case again, a timed-out one included. Unset
means no bound; anything but whole seconds above 0 is refused.

`PCK_WRITE_GPU_RESULT=1` makes a measured case record the chosen run's answer in
`goldens/<dataset>.sf<sf>/gpu-result.txt`, section `== <query> mode=<mode>`, before its section is
written: a resumed run keeps the section, so a recording that failed or was killed leaves the case
to be measured again, and a refused recording is the case's failure. The rules are the device tier's ("Golden files"): the row order is the line's, read from
the sf1 registry row the case comes from, and a cuDF other than the file's is refused. A failed or
kept case records nothing. `run-gpu.sh pull` brings the file home.

The run's own refusals fail before anything is recorded: a capture or resume variable naming no
setting, no device to name, no rmm pool, a debug build, a dataset that is not there, and a record
at `PEACOCK_RECORD_PATH` that another run wrote.

**The prefill.** No measured round reads a file from disk. Before its first case's warm-up, the
process plans every case it will run (libtest's filters, `--exact` and `--skip`, read from its
own arguments), collects the files their loads read, and prefills them into the pinned host
cache once, under the first case's session option. Every warm-up and measured round of every case
then reads those pinned buffers. A case whose dataset is missing, or whose query does not plan, is
left out and fails on its own. The run prints one line on stderr:

```
[pinned-cache] prefill: cases=<k> files=<n> bytes=<n> us=<n> needed=<n> limit=<n>
[pinned-cache] prefill refused: needs <needed> > limit <limit>
[pinned-cache] prefill skipped: the pinned host cache is off
```

Unlike the refusals above, a refused prefill is recorded: every case's section is a failed one,
`status=failed reason=prefill: needs <needed> > limit <limit>` (or `prefill: <path>: <error>`), so
a section without numbers says why. With the cache off (`pinned_host_cache_bytes = 0`, or no
discrete device) the cases measure from the path. A case also fails if one of its files is outside
the prefill (`prefill: <path> was not prefilled`), or if the cache filled, fell back, reloaded or
evicted during its rounds (`pinned cache: <f> fills, <b> fallbacks, <r> reloads, <e> evictions
during the rounds`). After its runs a case prints one stderr line,
`[load-bytes] <case>: compressed=<n> decoded=<n>`; the cache's counters are in its trailer
(`pinned_cache`, under **The tree**). `compressed` is the footer's compressed size of the row groups its loads read, over the
projected columns: the executed mapping where a prune made one, else `partition_groups`; `decoded` is the bytes of the batches its loads emitted in
the reported run.

It asserts nothing about an answer, so it can never gate a merge. Its nine harness assertions
run on every `gpu-tests` job under `--skip bench_`; the timed cases run only here. The prefill's
case selection and refusals are tested in the cpu rung (`test_support::benchmark_prefill::tests`).

The run is measured under event timing — a CUDA event pair around every call, no sync inside
a region — and what that costs was measured once at sf40 by `test_node_timing`'s procedure
with `SF = "40"`: tpch q19 at `tp1-single` on shad-gpu's H200 (cuDF 25.02, a 69 GiB pool, a
62 GB neighbour on the card throughout), the second-smallest of ten walls each — off
1308313 µs, events 1293402 µs, within about 1 % of each other, which is the run-to-run spread
on that host. Nothing in the tree is corrected for it.

Six steps, three scripts:

```
# 1. a release build of the harness into cpp/install/rust-benchmarks/ — the run refuses a debug build
./scripts/build-test-shadgpu.sh --build-benchmarks
# 2. ship and glibc-patch  3. time the corpus  4. bring the tree and the record home,
#    publish the record and pin it in records.sha256 — commit that beside the tree
./scripts/build-test-shadgpu.sh --push-binaries --patch --run-benchmarks --pull-benchmarks
# or, for a run that outlives your ssh session (the suite takes hours):
./scripts/build-test-shadgpu.sh --push-binaries --patch --run-benchmarks-detached
./scripts/build-test-shadgpu.sh --benchmark-status     # going? finished? log tail
./scripts/build-test-shadgpu.sh --pull-benchmarks      # once it reports finished
# 5. the derived records: both Nsight passes, calls.tsv, loads.tsv and hbm.tsv, the counters a
#    case at a time and joined onto the pinned records (fetch_record.sh <dataset>.sf<sf> for each
#    first). No flag runs both passes; --trace or --metrics picks one. Over the H200's
#    records, from a5c852e4 on master, whose case lines are
#    h200/cases.csv's rows.
./scripts/create_nsys_profile.sh
# 6. every panel and index.html, from one call: a --record per dataset
scripts/build-test.sh -- python3 scripts/calibration/plot.py \
    --record testdata/calibration/tpch.sf40/records.tsv \
    --record testdata/calibration/tpcds.sf40/records.tsv \
    --hbm testdata/calibration/hbm.tsv --out-dir testdata/calibration/plots
```

Step 4 publishes only a whole, plain run that exited 0 and is still the host's record, a file
per dataset; it names what it refused, leaves the pin alone and exits 1. It uploads through
shad-gpu's aws CLI, reads each object back and pins its sha256 only when that matches, so the
pin never names an object the bucket lacks; *Benchmark data flow* has why.

Steps 5 and 6 are separate scripts because they are separate measurements: a capture
serializes what it traces and the counters pass costs several percent, so neither may write
the tree step 3 produced. What each writes is the diagram under *Benchmark data flow*.
`--benchmark-status` exits 0 only when the latest run finished with 0, as `--run-status` does.
Check `nvidia-smi` for a neighbour before step 3: a process holding the card inflates every
number here without failing anything.

**Off shad-gpu**, the same steps run on nebius-h100 (*Nebius host*, "The H100's device run"):
the CPU-VM build stages the release harness, `run-gpu.sh … run bench` or `bench-each.sh` times
it, `pull` brings the tree and the record home, and `publish_record.sh` publishes the record.
`create_nsys_profile.sh --host nebius-h100` takes the profiles ("sf40 baseline"). No glibc patch:
the binaries run in the run image. `prepare` opens the counters to non-root for the `--metrics`
pass; nsys says `ERR_NVGPUCTRPERM` when a host's are closed. The profile script's HBM defaults
(`gh100`, 4.8e12 B/s) are an H200's; another card overrides `PCK_BENCH_HBM_SET` and
`PCK_BENCH_HBM_PEAK_BW`. Two card models write two trees, and each file names its device,
driver, CUDA, cuDF and host. Two cuDF versions on one card model write the same files, and only
the trailers' `cudf=` tells them apart.

**The tree**: one file per (device, dataset, mode) at
`testdata/benchmark-results/<device>/<dataset>.sf<sf>/<mode>.benchmark.txt`, a `== <query>`
section each. The committed H200 run is under `h200/`. A section is the plan tree with one
line under every node:

    time_us=[[22,37,40],[55,1,30]] total_us=185 batch_rows=[[6001215],[5998785]] batch_bytes=[[96019440],[95980560]]

`time_us` is by driving lane and call; `batch_rows` and `batch_bytes` are by output lane and
emitted batch, as in `.cpu.txt` and from the same reported run. The two axes differ: an
accumulator makes many calls and emits one batch. The `h200/` sections predate the two batch
keys and carry only `time_us` and `total_us`. A load whose executed mapping differs from its
`partition_groups` adds `executed_groups=[[[…]]]` at the end of its line, lanes, batches and row
groups, as `.cpu.txt` does. Only a run with a `RunObserver` that prunes makes one. In `time_us`, lanes are outermost, with one entry
per call the lane made, each entry the call's device microseconds summed over its output
partitions; `1` where the clock rounded a region to zero, since every call opens
one; `0` where the call crossed no ABI — the backend answered from what it held, as an accumulator
taking a batch or a join's `set_build` does. A lane the node was never driven on is `[]`.

Then a `--- run ---` trailer, one `key=value` a line, seventeen keys in this order:

- `run_us`: the chosen execution end to end, after planning.
- `device_us`: Σ of the tree's `total_us`. The gap to `run_us` is the host.
- `load_us`: Σ of the `GpuLoadParquet` nodes' `total_us`, 0 in a plan with none. It is the
  device-side load. The pinned cache's host IO is never in it.
- `execute_us`: `device_us` − `load_us`.
- `peak_bytes`: the most bytes the run's memory accountant held at once: driver-held batches
  plus every live executor's `resident_bytes()`. It is exact for that figure. As device memory it
  is a lower bound: it leaves out a call's scratch (no device executor measures it), cuDF and rmm
  temporaries inside a call, pool fragmentation and the parquet reader's staging. It is at least
  every `batch_bytes` entry of its section, since every emitted batch is held first.
- `runs=[…]`: every measured execution, in order.
- `build=release`.
- `allocator=`: what `install_rmm_pool` reported. With rmm's default every cuDF intermediate is a
  `cudaMalloc`/`cudaFree` round trip billed to the node that allocated it, which moves the
  profile and not just the scale.
- `pinned_cache=`: the pinned host cache as it prints at the end of the case, nothing appended:
  `on cap=… resident=… files=… fills=… fill_us=… fallbacks=… evictions=… reloads=… source=…`,
  `off source=<default|session|env>`, `off integrated` or `off no-device`. Its counters are the
  process's, cumulative.
- `prefill_files`, `prefill_bytes`, `prefill_us`: the process's one prefill (**The prefill**,
  above), what it read from disk and its wall time. Every section one process writes carries the
  same three; under one process per query they are that query's. All three are `0` with the cache
  off. There is no per-round key: a round that filled, reloaded, evicted or fell back fails its
  case, so a timed section whose `pinned_cache` starts `on` read pinned buffers only.
- the five provenance keys, `device=` to `host=`, always last: a resumed run keeps a section only
  when its trailer is these seventeen with this run's five, and its nodes carry their batches.

The `h200/` sections predate `load_us`, `execute_us`, `peak_bytes`, `pinned_cache` and the three
`prefill_*` keys. Only `h200/` may lack them (`PREDATES_ROWS` in `test_corpus_goldens`); a section
in any other tree without them is refused. One Rust reader, `parse_benchmark_section` in
`test_support`, reads a section in either shape (the query-batching generator reads the H100 tree
in Python, held to it only by its `--check`): a field a section lacks reads as `None`, never as
a derived value, and `tree_load_us()` gives an old section's load. A failed case's section is its
record instead (above).

**The page**, `testdata/benchmark-report.html`, is committed. Per (dataset, sf), a main table at
tp1_single: one row per query in the main list's order, five columns per device by name, every
device but `MODES_ONLY` (h200, whose tree predates the pinned cache and the peak), then Sirius, then
DuckDB; a query no such device has a cell for is left out. Below it, a collapsed `<details>` "Modes, <ds>
sf<sf>": one table per device with a section in the group, each measure (load, execute, device,
peak) a column group with one sub-column per mode the device has, in `MODES` order, then DuckDB.
A Modes table leaves out a query whose every cell is `—`, the peak group where no cell has a
peak, and, where every load in it is unpinned, the per-cell `unpinned` marks, saying so once above
the table instead; a failure or marker stands in the device time, the other measures `—`. Each table
scrolls sideways rather than widening the page. The test takes the row order from the registry,
which writes the list; it never reads the list's text. A timed section shows `load (ms)`, `execute (ms)`,
`device (ms)` and `run (ms)` (the device time `device_us` and the run `run_us` linked to the
section) and `peak ≥ (GiB)`, `peak_bytes`, labelled the accountant's peak, a lower bound on device
memory. A section without `run_us`
has `—` for its run. The run is the main table's only: the Modes tables do not show it. An `h200/`
section's load is `tree_load_us()` and its peak `—`. A load is marked `unpinned` when its section's
`pinned_cache` is not `on`, or is absent: its rounds did not read pinned memory. Every `h200/` load
is, since that tree predates the cache. A failure shows `failed: <reason>`, a marker `skipped:
<reason>`; where the device's `cases.csv` has a `skipped` row for the query, its note is shown
instead, and a `wrong` row adds `wrong answer #NN`. Any other cell is `—`. After the devices, one
column per DuckDB tree (below), `warm (ms)`: on every row of a query its file holds, `ms_2nd_min`
with one decimal, linked to its line, or `failed`; else `—`. A time whose `warm` verdict is not
`yes` adds `not warm: <verdict>`. The intro says PeacockDB's times are one run's, the
second-smallest by wall time of its timed runs after one warm-up: load, execute and device time
device-side, device time load plus execute, and the run that run's wall time end to end. It says what
one DuckDB time is, a CLI process's wall time, and names each DuckDB file's `duckdb`, `threads`,
`host` and floor (`floor_ms`). Before that, where some `sirius.tsv` exists, a paragraph says what
one Sirius run and wall are (*Sirius on the H100*, the protocol's step 3, from the pin of step 2),
that a row whose plan was rebuilt inside its window says so beside its run, its config's three
departures (the cache mode and eviction threshold pinning needs, Quent telemetry off), that on
some rows Sirius's log counts reads outside the pin, likely bloom filters, inside the timed runs,
and that served from tmpfs they move no run beyond its spread, and each file's `sirius`,
`duckdb`, `libcudf`, `driver` and `device`. Before DuckDB, a device tree with a
`<ds>.sf<sf>/sirius.tsv` adds the group `sirius · <device>` (*Sirius on the H100*): `run (ms)`,
`run_ms_2nd_min`, and `wall (ms)`, `ms_2nd_min`, each with one decimal, linked to its line. A
`wrong` row adds `wrong answer` and its note to the run, as
a device's row does, an `unverified` row `unverified`; another timed row's note, a rebuilt plan,
follows on the run too. The wall has no mark. A `failed` or `skipped` row shows its reason as a
device's does, in one cell across both; a query with no row is `—` under each. A dataset with a
`sirius.tsv` has two lines between its heading and its table:
`Σ run Sirius / Σ run peacockdb = <r> over <n> of <m> queries`, where `<n>` counts the rows Sirius
ran `ok` with a run and the device timed, not `wrong`, with `run_us`; then
`Σ wall Sirius / Σ warm DuckDB = <r> over <n> of <m> queries`, where `<n>` counts the rows `ok` on
both sides. `<m>` is the table's rows. The Modes and fused tables have no Sirius column. Every
time and peak heading, in the main and the Modes tables, has a `title` saying in a sentence or two
what it measures, shown on hover, and a dotted underline marks it. A Modes table whose every load
is unpinned gives its load heading the unpinned title, not the pinned one. The texts are the
`*_MEANS` constants beside the generator; Sirius's two are in its `sirius.rs`. Last, one
fused-batches table per `<device>/fused/<ds>.sf<sf>/tp1_single.fused.txt` (*Fused batches*,
below), read through the fused format's own reader: per batch its queries (ten to a line),
outcome, nonfused total load, fused load, nonfused total execute and fused execute (ms),
`duckdb-cpu128 Σ warm (ms)`, the
accountant's peak (GiB, a lower bound), cap and reads per table, one to a line as `table:n/m`, the
batch linked to its section. The nonfused figures are the batch's queries run alone, off the same
device's `<ds>.sf<sf>/tp1_single.benchmark.txt`: `load_us` and `execute_us` summed, and `m` the
table's `GpuLoadParquet` nodes across them. The DuckDB sum is the batch's queries' `ms_2nd_min`
in `duckdb-cpu128/<ds>.sf<sf>/duckdb.tsv`, one decimal; `—` where that file is missing or a query
has no `ok` row in it. A cell's `\n` renders as `<br>`. An out-of-memory batch shows `out of memory (cap k)`, a marker `same set as
all`. No fused file, no table. `render_benchmark_report` in `test_support` writes it through `parse_benchmark_section`
and `parse_duckdb_results`, with no time and no absolute path, in `testdata/report.html`'s look.
**`testdata/benchmarks.csv`** holds every result the page holds but the fused batches, one row
each, under the header
`dataset,sf,query,engine,device,mode,load_ms,exec_ms,device_ms,run_ms,wall_ms,peak_gib,status`.
`engine` is `peacockdb`, `sirius` or `duckdb`, and `device` the tree's directory. Every device and
mode peacockdb has a section for is there, h200 included. Sirius's `mode` is `tp1_single`;
DuckDB's is empty. `device_ms` is PeacockDB's `device_us`. `run_ms` is PeacockDB's `run_us` and
Sirius's `run_ms_2nd_min`, empty where there is none. `wall_ms` is Sirius's `ms_2nd_min` and
DuckDB's, its warm time. A column an engine does not measure is empty: Sirius and DuckDB have no `load_ms`,
`exec_ms`, `device_ms` or `peak_gib`, DuckDB no `run_ms`, and PeacockDB no `wall_ms`.
`status` is the page's, so a list's `skipped` stands over a failed section. A `failed` or `skipped`
row has no times. Rows go by dataset, sf, the page's query order, engine, device, then mode.
**A commit that changes a results tree, a fused file or the registry's device cells regenerates
the page and the CSV**, since the registry gives their row order:

```
UPDATE_CANONICAL=1 scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core \
    --test test_corpus_goldens -- the_benchmark_report_matches_the_trees
```

The same test without the variable enforces it: a page or CSV that differs from the render fails. The reported execution is the
second-smallest by `run_us` of ten, after one discarded warm-up: the fastest run is the one most
likely to have caught a scheduling accident, and a whole run is reported rather than a per-node
minimum, which would be a tree belonging to no execution. Both counts are constants in
`src/test_support/` (`MEASURED_RUNS` in `mod.rs`, the warm-up in `corpus_benchmark.rs`), so every
file in the tree was taken at the same counts. `--pull-benchmarks` is additive and no push
`--delete`s the directory.

**DuckDB's side.** `benchmarks/duckdb_minimal.sh` times DuckDB 1.5.4 over its own storage, the page
cache warmed and its residency checked, all cores, the second-smallest of six. `--dataset tpch|tpcds`
picks the dataset; `--cases <cases.csv>` runs the corpus text, `testdata/<ds>-queries/<q>.sql`, of
the list's `ok` and `wrong` rows of that dataset, in file order, instead of the TPC-H minimal set,
which alone is verified against goldens. A corpus query runs under the oracle's two settings,
`default_null_order` and `integer_division`, each in a `-c` before the query's: the CLI parses a
`-c` whole, so a parser setting in the query's own `-c` is read too late. `--answers <db>` stores
each query's threads=1 answer as table `"<q>"` (`<q>` the file's stem), which `duckdb_result.py
--sf 40 --answers <db>` renders. `--results <tsv>` writes `duckdb.tsv`: a `# ` line of one-word
`key=value`s (`duckdb threads host cpu cores memory_gib db resident_pct floor_ms`; `floor_ms` is
`SELECT 1` timed as a query is, its second-smallest), the column line `query
ms_2nd_min runs_ms workset_bytes disk_read_bytes warm status`, then a row per query, `runs_ms`
comma-joined, a failed row `-` for its times, its disk read and its warm verdict. Its readers are
`parse_duckdb_results` in `test_support` and the query-batching generator's, both tested over
`testdata/fixtures/duckdb-results.tsv`, which
`benchmarks/tests/test_duckdb_minimal.py` holds the script's output to. The results live in
`testdata/benchmark-results/duckdb-cpu128/<ds>.sf40/duckdb.tsv`.

**The record**, `testdata/calibration/records.tsv` where a run writes it, `records-<stamp>.tsv`
once the run ended, where `run-gpu.sh pull` puts it, and
`testdata/calibration/<device>/<dataset>.sf<sf>/records.tsv` where `fetch_record.sh` puts the
published one (the H200's one level up; *Datasets* says how); none is in git. One row per
cuDF call — one (plan node, recipe step, call index), not one node and not one output
partition — for every measured
execution, so the same call recurs once per `run_index` and the spread is data. Seventeen
columns: `dataset sf query mode node_seq node_type lane recipe_seq recipe_kind call_index
run_index in_rows in_bytes out_rows out_bytes host_us device_us`. `node_seq` is post-order,
`lane` the driving lane, `call_index` what C++ counted to for that seq, `recipe_kind` the fb
kind or the ABI symbol for a slice and an export. No cell is empty: `out_*` come from the
call's own `NodeStats` priced by the schema the executor holds, and a middle call's `in_*` is
the call before it. The `#` heading carries what is constant across a run —
`timing_mode=events`, `build=release`, `allocator=`, `capture=`, then `device=` to `host=` —
and an append under a different heading is refused. The harness checks each execution's rows
against the plan before it writes them; the rest of the format is in the heading itself and in `src/test_support/record.rs`.

Two variables. `PEACOCK_RECORD_PATH` names the record; unset, none is written, so the tree
and the record never depend on each other. `PEACOCK_BENCHMARK_CAPTURE=trace|metrics` turns
NVTX on, writes `capture=` into the heading and leaves the tree alone — a captured run is
never the published one; unset means `capture=none`, any other value fails naming the two.
`PEACOCK_GPU_DEBUG` is not forwarded: its per-operator sync is the thing being measured.

### sf40 baseline

The H100's tp1_single tree at sf40, and DuckDB on 128 cores for the same queries: the two baselines
query batching is measured against. sf40-baseline measured them on 2026-11-05.

**The one ordered list** is `testdata/benchmark-results/h100-80gb-hbm3/cases.csv`. query-fuser,
tp4-sized and batching-report read it, and no second list is kept. Nobody writes it by hand.
`the_h100_list_is_the_lists_measured`, in `test_corpus_goldens`, writes it from the tree:

```
UPDATE_CANONICAL=1 scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core \
    --test test_corpus_goldens -- the_h100_list_is_the_lists_measured
```

- Its candidates are the main list's lines carrying `tp1_single`, in the list's order: tpch 48
  (q1-q22 and 26 micro queries) and tpcds 82. `H100_MODES` names the modes it writes:
  tp1_single and tp4_sized. A row carries each mode its query is timed at, so a query whose
  tp4_sized section failed keeps `tp1_single` alone. A mode with no file in the tree is not read.
- A query with a timed section is an `ok` row. A query whose every section failed is a `skipped`
  row, its note the failure's reason.
- A `wrong` row is kept from the file as it stands, since the tree knows no tickets. Mark one by
  hand, `wrong` and `#NN`, and the writer carries it.
- Without the variable the test holds the file to the tree. It fails naming the first line that
  differs, or a tree with no file.
- Scripts read the list through `scripts/calibration/device_cases.py`.

The list holds 126 `ok` and 4 `skipped` rows:

- skipped: tpch `anti_join`, whose export's `o_comment` comes back LargeUtf8, not Utf8
  ([#307](tickets/system-hardening.md#t307)); tpcds
  q17, q25 and q29, which tp1_single's planner refuses because their accumulators need more than
  the 2 GiB budget.

**The protocol.** peacockdb's warm numbers read files resident in pinned host memory. Each
query's process prefills them once, before any round. DuckDB's read its own storage through its
buffer manager, over a warm page cache. Neither counts the first read from disk. One DuckDB time
is one CLI process's wall time: the process starts, opens the database and runs the query.
`duckdb_minimal.sh` times `SELECT 1` the same way and writes it as `floor_ms`, what each time holds
besides its query. It is not taken off: a reader subtracts it. On 2026-11-05 the floor was 30 ms
over tpch.sf40 and 36 ms over tpcds.sf40 (nebius-cpu128, second-smallest of six), so tpch's
125-row `cross_join` at 32 ms is nearly all floor. The prefill's
bytes and time are in each section's trailer (`prefill_bytes`, `prefill_us`), apart from the load.
A timed section with `pinned_cache` other than `on`, or with `prefill_files=0`, is no baseline.

**The H100 side, again.** Every VM starts right before its first command and stops after its last:

1. The install, built on the CPU VM ("The CPU-VM build"), into
   `/home/dmitry/build/peacock/sf40-baseline/install`.
2. Nothing to set aside by hand: `bench-each.sh` sets aside each record its own pulls bring,
   also from a pull that stops it on a file changed here and on the VM, and its first pull, before
   any case, brings a record another run left on the VM.
3. `$H start`; `$G prepare`; `$G ship --install /home/dmitry/build/peacock/sf40-baseline/install`.
   Then remove the two modes' `h100-80gb-hbm3/<ds>.sf40/<mode>.benchmark.txt` on the VM and on dev:
   `ship` sends the committed tree back, and `bench-each.sh` would keep its sections ("The H100's
   device run").
4. `scripts/env/bench-each.sh $VM --cases peacockdb-core/tests/common/corpus_benchmark_cases.inc --mode tp1_single --timeout 1800 --records <scratch>/records`,
   then, for the list's second mode, the same with `--mode tp4_sized --within
   testdata/benchmark-results/h100-80gb-hbm3/cases.csv` (without `--within` it also times
   anti_join, q17, q25 and q29, and the list's writer then changes their rows); then `$H stop`.
   On 2026-11-05 the tp1_single run took 65 min for 130 cases, without a break.
5. The list and the page, as above and under "The page".
6. The record: `fetch_record.sh h100-80gb-hbm3/<ds>.sf40` for both datasets, then
   `join_records.py --record testdata/calibration/h100-80gb-hbm3/*.sf40/records.tsv <scratch>/records/*.tsv --out <joined>`;
   `split_record.py --record <joined> --cases testdata/benchmark-results/h100-80gb-hbm3/cases.csv --out-dir <split>`;
   `publish_record.sh --from <split> h100-80gb-hbm3/tpch.sf40 h100-80gb-hbm3/tpcds.sf40`, with dev's
   `peacock.env` exported.
7. The profiles, a pass per dataset and mode. A cases file is the header and that dataset's
   rows. The list is written at two modes, so a row makes a case per mode, and `--mode <mode>`
   keeps one. The metrics merge is then held to that mode's calls of the record, which holds
   both modes. With
   `P="PCK_BENCH_HBM_SET=gh100 PCK_BENCH_HBM_PEAK_BW=3.35e12 PCK_BENCH_HBM_FREQ=10000"` and
   `C="scripts/create_nsys_profile.sh --device h100-80gb-hbm3 --host nebius-h100 --ssh "$H rsh" --remote-dir /home/dmitry/peacock/<i> --remote-cudf-root /home/dmitry/peacock/cudf-25.02"`:
   - **tp1_single.** tpch: `$P $C --cases <ds>.csv --mode tp1_single` (both passes). tpcds takes
     three runs, because `nsys_calls.py` refuses the 14 cases whose sf40 join order differs from
     the sf1 goldens, and `set -e` then skips the metrics pass. `$C --trace --cases <ds>.csv
     --mode tp1_single` keeps `loads.tsv`. `$C --trace --cases <ds>-65.csv --mode tp1_single`
     (those 14 left out) writes `calls.tsv` and overwrites `loads.tsv`, so set the first aside.
     `$P $C --metrics --cases <ds>.csv --mode tp1_single` writes `hbm.tsv`.
   - **tp4_sized.** A capture is too large to come home (below), so both passes run on the VM a
     case at a time, outside `create_nsys_profile.sh`. Each case runs as the script runs it: the
     same environment, nsys flags, binary and `<test> --exact`. Trace: capture, `nsys export
     --type=sqlite`, then `nsys_loads.py` and `nsys_calls.py --plans-dir testdata/goldens` on the
     VM, then delete the capture. Metrics: capture with `$P`'s counters, export, then
     `nsys_hbm.py --capture … --case "<ds>.sf40 <q> tp4-sized" --peak-bw 3.35e12 --out <part>`.
     Its `--record` is the case's own rows of the record (the notes, the header and the rows with
     that query), not the whole 541 MB file. Delete the capture. Only the per-case files and the
     parts come home. On dev, join each file's per-case files under one header, in the list's
     order. Then merge the parts: `nsys_hbm.py --parts … --record <records.tsv> --mode tp4-sized`.
     A case left out of the pass must be cut from that record too, or the merge refuses its
     calls. tpch's trace was two captures, each read on the VM: all 45 cases for `loads.tsv`,
     and the 42 the recipe check accepts for `calls.tsv`. Its metrics pass fits the script:
     `$P $C --metrics --cases <ds>.csv --mode tp4_sized`.
   - q14, q61, q80 and q88 were left out of tpcds's tp4_sized passes on an estimate, not after a
     failed attempt. Their raw nsys data was estimated past 40 GB, half the H100's 80 GB free.

   Move `testdata/calibration/{calls,loads,hbm}.tsv` to `testdata/calibration/h100-80gb-hbm3/<ds>.sf40/`,
   adding a mode's rows to the others', and restore the H200's `calls.tsv` and `hbm.tsv` from git.
   Then `$H stop`.

`$VM`, `$H` and `$G` are the H100's `--instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu`,
`scripts/nebius.sh $VM` and `scripts/env/run-gpu.sh $VM`.

**The profiles' files.** A device's derived files lie at
`testdata/calibration/<device>/<ds>.sf<sf>/{calls,loads,hbm}.tsv`, committed. The fetched
`records.tsv` beside them is not. The H100 needs `PCK_BENCH_HBM_FREQ=10000`: at the default 20 kHz
a sample read 101 % of peak. `nsys_hbm.py` counts only sampling gaps over the case's ranges. Each
H100 process ends with a gap of about 1.5 s, which is likely the pinned cache being freed.

**What `calls.tsv` does not cover.** `nsys_calls.py` checks each case's capture against
`goldens/<ds>.sf1`'s recipes, since plan goldens exist at sf1 only. At tp1-single, sf40's planner
orders the joins of 14 tpcds queries differently, so their captures cannot be checked: q18, q30, q31, q32,
q33, q56, q60, q61, q71, q81, q83, q85, q91 and q92. The H100's tpcds `calls.tsv` covers the other
65, from a trace pass over those alone. Its tp1-single `loads.tsv` and `hbm.tsv` rows cover all 79,
since neither reads a plan. tpch's three files cover all 47 at tp1-single. No sf40 plan goldens are kept.

`--trees-dir` names the same device's committed benchmark results,
`testdata/benchmark-results/<device>/`. With it, a declared call whose node emitted no batch on
any lane, by the tree's `batch_rows`, is not refused as "declared but never driven". A load that
a prune emptied, and each per-batch node above it, is such a node. The tree is matched to the
recipes by post-order position, and a tree of another shape is refused.

At `tp4-sized` the files hold tpch's 45 timed queries, but `calls.tsv` holds 42: the recipe check
refuses `global_stddev`, q15 and q22 at sf40. tpcds's `loads.tsv` and `hbm.tsv` hold 72 of its 76
timed queries, and `calls.tsv` holds 58. The recipe check refuses 14: q9, q30, q31, q32, q33, q54,
q56, q60, q71, q81, q83, q85, q91 and q92. q14, q61, q80 and q88 have no profile, since their
captures are estimated not to fit on the H100's disk. A tp4_sized capture is far larger than a tp1_single
one, since sized batches make a call per batch. tpch's 45 cases made 32 GB of raw nsys data and a
5.9 GB export. tpcds q13 alone made 51 GB of raw data, about 160 KB per record row. So tp4-sized
captures are read on the VM, one case at a time for tpcds, and only the derived files come home.
tpcds's metrics pass joined each case against that case's record rows alone, on the VM, and
merged the parts on dev.

**DuckDB's side, again**, on nebius-cpu128 (`$C`, "Nebius host"):

1. `$C start`; `D=$(scripts/nebius-sync.sh --instance-id computeinstance-e01t2mm4265y8x88ey --profile eu-west1)`.
   `sha256sum` of the H100's `cases.csv` must agree on dev and on the VM.
2. Once per database: `benchmarks/duckdb_minimal.sh --dataset tpcds --dir /var/lib/peacock --sf 40 --skip-download --duckdb /usr/local/bin/duckdb --build-only`
   (tpch's database is built the same way, without `--dataset`).
3. Per dataset, in `~/$D`: `benchmarks/duckdb_minimal.sh --dataset <ds> --dir /var/lib/peacock --sf 40 --skip-download --duckdb /usr/local/bin/duckdb --cases testdata/benchmark-results/h100-80gb-hbm3/cases.csv --answers /var/lib/peacock/answers-<ds>.duckdb --results /tmp/duckdb-<ds>.tsv`.
   Run it detached: tpch took 11 min, tpcds 9. Copy both files home with `rsync -e "$C rsh"`, then `$C stop`.
4. On dev: `scripts/build-test.sh -- python3 testdata/duckdb_result.py --dataset <ds> --sf 40 --answers <answers-<ds>.duckdb>`
   writes `goldens/<ds>.sf40/duckdb-result.txt`. The image sees the tree alone, so the database is
   copied into it, under `target-img-25.02/` say. The TSV goes to
   `testdata/benchmark-results/duckdb-cpu128/<ds>.sf40/duckdb.tsv`, and the page is regenerated.
   An answer over the cap by its row count alone is fingerprinted in batches and never rendered.
   tpch's `filter-project` is 96 M rows: 9 min, 13.5 GB.

**The sf40 answer check**, `every_sf40_device_answer_meets_duckdb` in `test_cpu_corpus`. It holds
each `ok` and `wrong` row's tp1_single `goldens/<ds>.sf40/gpu-result.txt` section to DuckDB's
(a row's tp4_sized answer is held by nothing), under the
oracle of the query's sf1 registry line. An `ok` row must meet DuckDB and a `wrong` row must still
differ; a `skipped` row is not judged. No registry line is written for sf40, so the two sections
are compared by fingerprint whenever either holds one: at sf40 an answer passes the cap by scale,
whatever the sf1 line declares. Near the cap DuckDB's longer floats can pass it alone.

### Sirius on the H100

SiriusDB (`github.com/sirius-db/sirius`) is a DuckDB extension that runs a query on the GPU with
libcudf. It is timed on the H100 over the H100's list at sf40, beside peacockdb and DuckDB. Spec:
sirius-bench in `llm-wiki/archive/archived-tasks.md`.

**The image**, `peacockdb-sirius:cudf-26.08` (*Images*), is built from `docker/sirius.Dockerfile`
by `image.sh build sirius 26.08` and published by `images.yml`, under the same tag rules as the
others. It holds Sirius `stable`'s prebuilt extension (commit `8d17afe`: DuckDB 1.5.6, CUDA 13, and
libcudf 26.08.01 linked statically), Python `duckdb==1.5.6` and pyarrow
(`docker/sirius-venv.lock`), the config and the runner. It has no libcudf runtime and no conda. The
driver must be 580.65.06 or later (`peacockdb.driver-minimum`).

- The extension is Apache-2.0, and the image redistributes it. So Sirius's `LICENSE` at the pinned
  commit is committed as `docker/sirius-LICENSE` and installed as `/opt/sirius/LICENSE`.
  `SIRIUS_LICENSE_SHA256` in `docker/pins.env` pins it; the build checks it, and so do the
  self-test and `test_image.py`.

- Sirius replaces `stable`'s release asset whenever it promotes a commit. So the `.gz` is mirrored
  in the calibration bucket, under its sha256. The bucket is private. `docker/pins.env` pins the
  object, its size, its sha256 and the unpacked file's sha256.
- The build fetches it with the storage keys as BuildKit secrets. `image.sh` takes
  `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` from the environment, else from
  `~/.config/peacock/peacock.env`. In `images.yml` they are the repository's `S3_*` secrets, given
  to the Sirius job alone. Only the fetch stage mounts them (`docker/sirius-fetch.sh`), and the
  image takes one file from that stage, so no layer, label or input holds them. A wrong size or
  sha256 installs nothing.
- Without a GPU the extension cannot load. So the self-test, `sirius-bench.py --self-test`, checks
  the sha256, the `LICENSE`, the extension's footer (`v1.5.6 linux_amd64`), its library list and the config.
  `images.yml` runs it before the push.

**The config**, `docker/sirius-config.yaml`, read through `SIRIUS_CONFIG_FILE`, departs from
Sirius's defaults in three settings. `scan_manager.cache.mode: sirius` and
`eviction_threshold_fraction: 1.0` are what pinning needs. Quent telemetry is off. Sirius's memory
is its own: its GPU pool and its pinned host cache, not peacockdb's. No other departure is kept
(`llm-wiki/tasks/sirius-timing-detail.md`, "Configuration"):

- No setting shortens the run beyond its spread. One pipeline thread, 512 MiB scan tasks or 16
  scan_manager threads are slower; 8 pipeline threads, 8 GiB tasks or 3 scan_manager threads stay
  within it (`executor.pipeline.num_threads`, `operator_params.scan_task_batch_size`,
  `executor.scan_manager.num_threads`). So does the log at warn.
- `parquet_metadata_cache` shortens only the wall's planning, which DuckDB's timed runs do not
  get.

**The container** needs three things the run image's does not, each confirmed on the H100:

- `docker/sirius-seccomp.json`: Docker's default profile (moby's `profiles` at `seccomp/v0.2.4`,
  named in its `comment` key) plus one rule that allows `io_uring_setup`, `io_uring_enter`,
  `io_uring_register`, `mbind`, `set_mempolicy` and `get_mempolicy`. Docker's default refuses the
  io_uring calls, and then every scan fails. It allows the NUMA calls only with `SYS_NICE`.
- `--ulimit memlock=-1:-1`. At the default 8 MiB Sirius drops to a slower path.
- `--hostname`, the VM's. The runner writes it as `host=`, and `--resume` matches it.

`run-sirius.sh prepare` sends the profile, and every Sirius run passes all three.

**The run** goes from the laptop, with the H100 started and stopped as for any H100 step:

```
H="--instance-id computeinstance-e00e6yena4nzjgaym0 --profile editor-eu"
scripts/env/run-gpu.sh $H prepare        # a fresh VM: Docker, the toolkit and sf40
scripts/env/run-sirius.sh $H prepare     # then, or when run refuses its image
scripts/env/bench-sirius.sh $H --dataset all
```

- Sirius lives in `scripts/env/run-sirius.sh`, with two verbs, `prepare` and `run`. It takes
  `run-gpu.sh`'s `--instance-id`, `--profile` and `--dir`. The two scripts share the dir's claim and
  the VM calls (`scripts/lib/gpu-vm-client.sh`), and one runner on the VM. Its VM side is
  `scripts/env/run-sirius-vm.sh`. `run-gpu.sh` holds no Sirius: `run-gpu.sh sirius` and
  `run-gpu.sh prepare --sirius` are refused, exit 2, naming `run-sirius.sh`.
- `run-sirius.sh … prepare` comes after `run-gpu.sh … prepare` with sf40. A VM without Docker, or
  without `tpch.sf40` and `tpcds.sf40`, is refused, exit 2, naming `run-gpu.sh … prepare`. Then it
  pulls the Sirius image of the tree's inputs (`PEACOCK_SIRIUS_IMAGE` when set) and checks its
  label. A VM without the image needs 14 GB free under Docker's root before the pull. Then it sends
  the profile, and holds every card to the image's `peacockdb.driver-minimum` and to compute
  capability 8.0: exit 3. The Sirius image has no PTX label, so the PTX rule does not apply.
- `run-sirius.sh … run [--detach] -- <runner args>` runs `docker/sirius-bench.py` in the Sirius
  image, by the ID read with its labels, and needs no install. A runner on the VM holds it, as it holds
  `run-gpu.sh`'s runs:
  - It waits for the card's lock, and another run waits for it.
  - Its log is `~/peacock/<i>/logs/sirius-<stamp>.log`.
  - Its exit is the runner's 0 or 2, else 1. It is never judged as a staged binary is.
- `run` sends `testdata/{tpch,tpcds}-queries/`, the H100's results tree and the dataset's Sirius
  log directory, `calibration/sirius/<ds>.sf<sf>/log/`, keeping a newer file on the VM
  (`--update`). Sirius names its log by day and appends to it, so the VM's day log starts from
  this tree's.
- For `--list` or `--resume` it also sends the dataset's `answers.duckdb` there, alike. `pull`
  brings the VM's home over the laptop's, so the VM must hold the answers the run keeps. A whole
  run starts its answers afresh: `run` removes the VM's database and its `.wal`, and sends none.
- Each file sent is stamped in `.shipped` where the VM's copy is this tree's, as `ship` stamps. A
  file kept newer on the VM keeps its old stamp. On a whole run, this tree's `answers.duckdb` is
  stamped unsent, as the run's starting point. A run that writes no database leaves this tree's
  as it is.
- `run` gives the runner `--data` (the VM's sf40) and `--out` (the shipped testdata). A dir never
  shipped can run Sirius.
- `run-gpu.sh … status`, `follow` and `cancel` serve a Sirius run as any run of the dir. So does
  `pull`: it brings home what the run changed, and names a conflict only for a file changed here
  and on the VM. `pull --clear` clears a Sirius run's log, as any run's.
- Pull a run's files before the next run from another tree: `--update` keeps a VM file only while
  it is newer than this tree's copy.
- `bench-sirius.sh`, per dataset, tpch first: `run-sirius.sh … run`, then `run-gpu.sh … pull`, then
  the answers rendered at home into `goldens/<ds>.sf40/sirius-result.txt` by `duckdb_result.py
  --out`, in the build image. Its flags: `--instance-id` and `--profile` (to every `run-sirius.sh`
  and `run-gpu.sh` call), `--dataset tpch|tpcds|all`, `--sf` (40), `--cases` (the H100's
  `cases.csv`), `--query <q>` (repeatable, an ident or a stem; see below), `--runs` (10,
  `MEASURED_RUNS`), `--timeout` (900 s a query, the pin excluded), `--resume`, `--dry-run` and
  `--help`. Bad input is exit 2 before any call. A failed `run-sirius.sh` or `run-gpu.sh` call
  stops the run with its exit, with no pull and no render.
- A run `--query` narrows replaces only its own rows and answers. `bench-sirius.sh` gives the
  runner the dataset's whole list as `--list`. The runner keeps the file's other rows as they are,
  in the list's order, and the answers database's other tables. It drops a query's old table
  before the query runs. A file of another `sirius` or `host` is refused, exit 2: run the whole
  list, or remove the file. Each timed row a narrowed or resumed run keeps needs its table in the
  database, or the run is refused the same way. That happens with no database, or another
  worktree's: get the database home with `pull` from the run that wrote it, or run the whole
  dataset. A narrowed run that keeps no row removes the database, as a whole run does. So the
  render writes every timed row's answer, as after a whole run.
- Then, at home: `UPDATE_CANONICAL=1 … every_sf40_sirius_status_meets_its_answer` (in
  `test_cpu_corpus`) sets each timed row's status from its answer, and
  `the_benchmark_report_matches_the_trees` regenerates the page and the CSV (*The page*).
- A rerun writes `-` as every timed row's note. So once the statuses are set, the hand notes on
  the `wrong` rows are put back before the page is regenerated: #316 (tpch scan-limit), and the
  two that explain an answer (tpcds q31, tpch nested-loop-left-join).

**The protocol** is peacockdb's. The queries are every row of the H100's `cases.csv` at sf40,
`skipped` rows too, each named by its stem. One worker process per dataset:

1. It loads the extension under the image's config, or the one `--config` names (refused beside
   `--resume` or `--list`: rows timed under another config are not the run's to keep), sets
   `enable_duckdb_fallback = false` and the answers pass's two
   settings (`duckdb_minimal.sh`'s), and makes a view per table over `read_parquet`. Under
   `integer_division = true` DuckDB spells a plain `/` as `//`. tpcds q2 and q78 fail on
   `round(x // y, 2)` in a projection, while a bare `//` runs (q59); whether the setting costs them
   is unmeasured.
2. It pins every table once, `CALL pin_table(…, tier = 'parquet')`: the raw parquet bytes go into
   Sirius's pinned host cache. The pin is untimed and outside any timeout. From the VM's disk it
   reads at about 90 MB/s: 461 s for tpch, 163 s for tpcds. It holds the column chunks alone.
   Sirius's log counts cache misses on every run of 34 of the 84 timed sf40 rows, most in tpch q19
   (2081 a run) and q10 (972): reads from disk (`O_DIRECT`) inside the timed run. The likely cause
   is the bloom filters after the column chunks, which the pin leaves out; the logs give counts,
   not bytes, and some queries with equality or `IN` filters (tpch q5, q12) read none. Served from
   tmpfs, q10 and q19 miss the same and move no run beyond its spread, so the misses read little
   and are kept (`llm-wiki/tasks/sirius-timing-detail.md`, finding 4).
3. Per query: one warm-up, then `--runs` timed runs. Each run has two times: the wall time around
   the statement and an Arrow fetch of its result, and its execution window in Sirius's log
   (*Execution windows*, below). The second-smallest of each is reported. No load, no execute and
   no peak.
4. The last result is stored as table `"<stem>"` in
   `testdata/calibration/sirius/<ds>.sf40/answers.duckdb`, through a plain DuckDB connection.

An error is a `failed` row with its first line. A query past `--timeout`, or a worker that dies,
is `failed`, and the next query gets a fresh worker, which pins again.

**Per-query GPU evidence.** Fallback off is not proof: a statement Sirius declines runs on
DuckDB's CPU with no error. So Sirius logs at info, its default, into
`testdata/calibration/sirius/<ds>.sf40/log/`, which git ignores and `pull` brings home. The runner
calls `sirius_set_query_label` before and after each warm-up, and reads the log between those two
`QueryBegin` lines. The query is timed only when that part shows
`Transparent GPU execution: executing query`, then `GPU_SCAN` in the plan, and no fallback line.
Otherwise its row is `failed: not run on the GPU (<what the log showed>)`.

**Execution windows.** After the timed runs the runner sets the label `<stem> done`. It reads the
log between the `<stem> timed` and `<stem> done` lines, so no other query's windows count. Each
run's window is its `[window] begin` → `[window] end` span, paired by `window=`. The stamps are in
milliseconds (spdlog's `%e`), so a span has 1 ms resolution. They carry the date, so a window
across midnight spans the two day files. The row is `ok` when there is one window per timed run,
each ended `outcome=ok`. A window that rebuilt its plan (`rebuilding Sirius plan at execute`)
keeps its time, and the note says `plan rebuilt in <k> of <runs> runs`. Otherwise the row is
`failed`: `<n> execution windows logged for <runs> timed runs`, `a window ended <outcome>`, an
unpaired window, or `no log of its timed runs in 10 s`.

**`sirius.tsv`**, `testdata/benchmark-results/h100-80gb-hbm3/<ds>.sf40/sirius.tsv`, is tab-separated:

- a `# ` line of seven `key=value`s, in this order: `sirius duckdb libcudf cuda driver device host`.
  A space in a value is written as `_`.
- the column line `query ms_2nd_min runs_ms run_ms_2nd_min run_runs_ms status note`.
- a row per query. `runs_ms` and `run_runs_ms` are comma-joined, times have one decimal, and a
  missing value is `-`. `ms_2nd_min` and `runs_ms` are the wall; `run_ms_2nd_min` and
  `run_runs_ms` are Sirius's execution window, as many runs as the wall's.
  `status` is `ok`, `wrong`, `unverified` (timed, with no DuckDB sf40 answer to check it against),
  `failed` or `skipped`. The first three have both times and the last two none; the reader refuses
  a row that breaks this, naming its line. `note` is the reason.

`parse_sirius_results` and `write_sirius_results` in `test_support` are its reader and its Rust
writer. Both are held to `testdata/fixtures/sirius-results.tsv`, and so is the runner. `--resume`
keeps the file's rows only when its `sirius` and `host` are this run's. `--list` keeps the rows of
the queries the run does not name, and refuses a file of another `sirius` or `host`. A file of
another column line is never kept, and `--list` refuses it. Without either, the file and the
answers database are the run's alone.

### Fused batches — `prototype_fused_benchmarks` (by hand)

query-fuser's prototype (`src/prototypes/fuser/`, spec: query-fuser in `llm-wiki/archive/archived-tasks.md`). Eight
cases, `bench_fused_<tpch|tpcds>_sf40_<first3|first10|first20|all>_tp1_single`. Each fuses that
prefix of the H100 `cases.csv` list, read when the case runs, into one plan with one shared load per
file, plus a load per re-read the hold rule chooses. It runs at sf40 only: the hold rule and the cap read sf40-baseline's
`tp1_single.benchmark.txt` and `calibration/h100-80gb-hbm3/<ds>.sf40/loads.tsv`. Any other scale
panics.

The protocol is the tree benchmark's: the 69 GiB pool, the pinned cache prefilled with the
batch's files, one warm-up, then `MEASURED_RUNS` runs (`FUSED_ALL_RUNS` = 3 for `all`), the
second-smallest reported. Every answer is checked against its query run alone on the device. A
batch that runs out of device memory writes its section and passes.

- Results: `testdata/benchmark-results/h100-80gb-hbm3/fused/<ds>.sf40/tp1_single.fused.txt`, one
  section per batch. The format is `llm-wiki/designs/query-fuser.md`, "The fused format".
  Each file is a table on the report page (*The page*, above), regenerated in the commit that
  adds or changes it.
- Record: `testdata/calibration/fused/<ds>.sf40/<batch>.records.tsv`, gitignored, one per batch
  and written whole by each run: one process runs one batch, and its heading (the pool's free
  memory among it) is that process's. Its `query` is the batch, as the NVTX case range
  `<ds>.sf40 <batch> tp1-single` names it. A captured run (`PEACOCK_BENCHMARK_CAPTURE`) writes
  no section and its rows only to `PEACOCK_RECORD_PATH`, never the batch's record.
- Profiles: `scripts/create_nsys_profile.sh --fused <ds>.sf40`, one capture per batch and pass
  (*Benchmark data flow*). Its derived files are committed under
  `testdata/calibration/h100-80gb-hbm3/fused/<ds>.sf40/`: `<batch>.calls.tsv`,
  `<batch>.loads.tsv`, `hbm.tsv` and `failed.tsv`.
- `PEACOCK_BENCH_RESUME=1` keeps a section this device, driver, CUDA, cuDF and host wrote.
- The comparison page, `llm-wiki/reports/query-batching.md`: fused against unfused and DuckDB per
  batch, with the hints, the load split and the provenance. Every number between its markers comes
  from `scripts/calibration/batching_report.py --testdata testdata --report llm-wiki/reports/query-batching.md`;
  the Reading below them is written by hand from those tables, and `--check` does not cover it.
  Rerun it in the commit that changes any of its inputs; `--check` exits 1 while the page is
  stale, and dataset-matrix runs it on the 25.02 leg, beside `generate_pbench.sh --check`. The
  page is not documentation to the pipeline's path filters (*CI structure*), so a push that
  changes only it still runs the check.
- Each batch on the page is its fused section's own `queries=`, each query held to a timed
  section of `tp1_single.benchmark.txt`. A section that is no longer today's `cases.csv`
  prefix (a query the list gained, lost or reordered, or a batch that became or stopped being
  `same set as all`) is not refused: a line under its table names it stale, to rerun on the
  H100. Regenerating the page then passes `--check`; the rerun is what clears the line.

No CI step builds or runs it. `stage-install.sh` stages it into `cpp/install/rust-benchmarks/`
(release, `gpu,test-support`). On the H100, one batch per process:

```bash
scripts/env/run-gpu.sh --instance-id <id> --profile editor-eu run prototype_fused_benchmarks \
  --exact bench_fused_tpch_sf40_first3_tp1_single
```

### Wall-time C++ suites (currently unscripted)

Wall-time runs are manual; the protocol: `PEACOCK_BENCHMARK=1`
(`PEACOCK_BENCHMARK_RUNS=5`), execute-only timing, all-device-synced, report the
**2nd-minimum** of the runs. Current numbers: `llm-wiki/reports/benchmark-minimal.md`.

- **TPC-H / TPC-H+V, single GPU**: build `peacock_tpch_tests` / `peacock_tpchv_tests`
  (25.02 leg) and run on shad-gpu with the sf40 env vars
  (`PEACOCK_TPCH_SF40_DIR`, `PEACOCK_TPCH_GOLDEN_DIR`, `PEACOCK_TPCH_VEC_PARAMS`).
- **Multi-GPU**: build `peacock_multi_gpu_tpch_tests` / `peacock_multi_gpu_tpchv_tests`
  explicitly (EXCLUDE_FROM_ALL), against 26.02: they include rmm's headers as rmm lays them
  out after 25.02. After a `--cudf 26.02 --build`:
  `scripts/build-test.sh --cudf 26.02 -- cmake --build cpp/build --target peacock_multi_gpu_tpch_tests`.
  Run them on a host with ≥2 GPUs; G=1 baseline via
  `CUDA_VISIBLE_DEVICES=0`. Benchmark **each query in its own process**
  (`--gtest_filter=...`) — multiple benchmark queries in one process are flaky at G≥2
  (process-global cudf stream state across WorkerPool teardowns). Correctness (single
  execute) is fine in one process. Mean-type aggregates must decompose to partial
  SUM+COUNT — never average partial means.

## Antipatterns

- **A wait loop that matches itself.** `timeout 900 bash -c 'until ! pgrep -f "cargo test …";
  do sleep 15; done'` can never exit: the wrapper's own command line contains the pattern, so
  `pgrep -f` finds the waiter and the loop waits for itself. It ends only when the timeout
  fires. Where a pattern is unavoidable, exclude the waiter's own pid.
- **A synced source older than the binary built from it.** `rsync -a` preserves mtimes, so
  pushing the tree over a host-side edit can restore a *younger* file as an *older* one. Cargo
  then sees nothing newer and skips the rebuild, and the run reports the previous build's
  behaviour as the current one — a green that belongs to code the host no longer holds. Never
  edit sources on a remote host; where one has been edited, `touch` the synced files before
  building. Confirm which binary you are about to trust with `strings` on it when the change is
  a literal the test reads.
