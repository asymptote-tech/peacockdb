# The engine estimates rows and cost as the reference does, and nothing reads it yet

Kind: production

The order needs a cardinality and a cost for every node of a GpuNode tree
(`optimizer-port-design.md`, sections 3.4, 3.5, 4.3, 4.4 and 12); today the engine's only row figure
is `memory_estimation.rs`' `Tree::rows` (a filter passes every row, a join emits its larger side:
#19). This task ports the prototype's estimator (`scripts/exec_model/optimizer/estimator.py`,
`cardinality.py`, `cost.py`'s C_out, `RuledStatistics` in `rule_r.py`, `samples.py`; about 1,000
lines) to `optimizer::estimate`, equal to the reference's per-node estimates of the written plan,
and gives `analyze` the sample of q20's condition 1, which `prototype-stages` chose. Nothing plans
by it: `clusters` and `join-order` are its first readers.

Needs `prototype-stages` (2b: the reference, the samples), `prototype-probe` (2c, on which 2b's line
ends) and `table-stats` (8: the catalog and the footer cache). Its base is a merge of 2c's and 8's
lines, or master once both have landed; the merge moves no reference section, since the reference
digests the counts, not the sidecar's format (`reference.py:115-128`).

## The API

- **`Estimator`** (`optimizer/estimate/`, re-exported by `optimizer/mod.rs`, since a sibling
  subcomponent may not name it, `walls.rs:24`): `Estimator::new(tree: &dyn GpuNode, inputs:
  Inputs<'_>) -> Result<Estimator, PlanError>`, where `Inputs` holds `PlanStatistics` (the catalog,
  the footer cache and, as an `Option`, the samples). It keeps what later calls need: the classes of
  the first pass, the lookups and the samples. Estimating with and without samples is two
  estimators, as `clusters`' `condition sampled fired|held` line compares (`rule_r.py:140-159`).
- **Per node,** looked up by its position in a preorder walk of the tree, children left to right:
  `Estimate` (`cardinality.py:52-59`), its rows as an `f64`, never rounded inside; per output column
  its lineage, NDV, NULL share, the figures it carries up from its base (the footer's NULLs, least
  and greatest value over the row groups the scan reads, and the sidecar's mean length) and whether
  a statistic is lacking (`:39-49`); its default mark. A lineage names the loader's file, its table
  and the column's path, so whole-table figures are reachable from it.
- **Callable on two given estimates,** inside the estimator, as `join-order` prices DPhyp's sets
  (`join_order.py:37-170`): `equi_join`, `typed`, `shaped`, and `row_width` over a slice of fields
  and columns.
- **C_out:** `join_bytes` over the hash, nested-loop and cross joins, each term `whole(whole(rows) ×
  width)` as an integer (`cost.py:49-67`). `whole` is `f64::round`, half away from zero
  (`cost.py:29-36`), the one rounding function every later caller uses (design 3.4).
- **Errors** are returned, never panicked: a column type without a width is
  `PlanError::Unsupported`, an unreadable footer `PlanError::Invalid`. A table the catalog lists or
  lacks is no error: its columns are lacking, as `table-stats` decided (its section
  "`StatisticsCatalog`"), where the prototype raises `StatsError` (`stats.py:131-145`); no reference
  query reaches that case.
- **The asks:** an ask recorder, off unless its caller turns it on, records each set the lookup is
  asked for with the prototype's semantics (`rule_r.py:54-59`): the first resolution wins, in the
  order first asked, columns without repeats and in the file's schema order. It returns each set
  with its resolution, from which its caller writes an `asked` fact for every set not counted (a
  key, bounded or unknown, `rule_r.py:164`) under its cluster's lowest loader ordinal
  (`Fact::asked`, `optimizer/mod.rs:117`, whose comment then names `join-order`), and finds a set
  wall as the first unknown (`rule_r.py:190`). `join-order` turns it on around DPhyp, where the
  prototype records (`rule_r.py:143-148`).

## The estimate

- **The formulas are the prototype's,** node kind by node kind (`cardinality.py:177-207`), in two
  passes: the first collects the equi-join edges between base columns, the second estimates with
  their classes, so keys of one class count once (`:99-153`). The engine's kinds: the scan,
  `GpuEmpty`, filter, project, the pass kinds (coalesce, emit, merge, sort, accumulate-and-sort,
  merge-sorted), limit and unload, union and interleave, the hash join with `typed` for every join
  type, the nested-loop and cross joins, the two aggregates. `SharedSource` and `GpuHoldBuffer` are
  built only for fused plans, which take no optimizer, and the prototype maps neither: they are
  `PlanError::Unsupported`.
- **Selectivity** is `estimator.py`'s (`:63-180`): equality and IN as a set of distinct values after
  conversion; inequality; ranges merged per column over evenly spread values; IS [NOT] NULL; an OR
  of equalities on one column as one set; NOT; AND and OR of informed atoms, chains refolded
  left-deep as the prototype lowers them (`engine_ir.py:522-535`). A range with a string literal is
  one default 0.2; numeric bounds over a column without a least and greatest value 0.2 per bound;
  every other predicate the default 0.2, NOT LIKE 0.8 when unsampled. Cardenas thins the columns a
  filter does not pin (`cardinality.py:425-431`).
- **Values on the number line** (`dynamic_filters.py:215-221`): a date or timestamp as its proleptic
  day ordinal (the epoch day plus 719,163, a timestamp's day by floor division, so before 1970 too),
  a decimal as its exact decimal text parsed to the nearest `f64`, as Python's `float(Decimal)`, a
  boolean 0 or 1, a string none. `**` is `powf`; sums and products run left to right, as Python's.
- **The footer over a scan's row groups** (`stats.py:106-115`): NULLs summed only if every group
  records a count, else unknown and the NULL share 0; least and greatest unknown if any group has no
  statistics, or holds a non-NULL row (its rows less its NULLs, none counted where the count is
  absent) and no least and greatest; an all-NULL group skipped; a scan of no group has no NULLs and
  no bounds. A NaN bound, which the footer cache reads as none (`footer.rs:66-74`) and Python keeps,
  is no bound: no corpus column has one.
- **The lookup a filter or a residual reads** floors the NDV to a whole number at least 1
  (`cardinality.py:410`), as the prototype does.
- **Width** (`cost.py:39-46`): per column 1/8 for its validity plus the type's fixed bytes by #301's
  table (`:22-26`; a string's is its 4-byte offset), plus, where the column carries its base's mean
  length, that length times one less its NULL share. A computed string, or a union of two tables,
  counts the offset alone. An estimate's columns may outnumber its schema (an unload, whose schema
  is empty, carries its input's columns; a scan of no column carries one): the width pairs the two
  and stops at the shorter, so an unload's is 0.
- **Join keys of one table in several classes** take rule 3's NDV where it is counted or a key,
  capped by `max(rows, 1)` of their side, uncapped for the domain; otherwise the product of the
  classes' NDVs, capped the same way (`cardinality.py:330-351`). The domain and the table-key test
  read the whole table's figures (`:307-328`).

## The per-statistic lookup

Rule R (owned by `clusters`) reads, per statistic, a figure or what lacks:
- **A base column** (rules 1 and 6): its NDV from the catalog, capped by the scan's rows; NULLs,
  least and greatest from the footer of the row groups the scan reads; without an NDV the column is
  lacking, named `table.column`.
- **A key that is no base column** (rule 2): a group key keeps its base column's NDV, capped by the
  groups; any other is its relation's rows; its domain is 0.
- **A set of one table's columns** (rule 3, `rule_r.py:61-81`): counted in the sidecar; else a key,
  with NDV the table's rows less the most NULLs of the set's columns, if one column's NDV is at
  least 0.98 of its rows less its NULLs, or a counted proper subset's NDV at least 0.98 of the rows
  less the most NULLs among its columns; else bounded, if the product of the single NDVs is at most
  that; else unknown. Rows and NULLs are the whole table's, from its footer through `table-stats`'
  cache. The answer is the resolution.
- **Keys of several tables, or with one that is no base column** (rule 4): the product of the
  classes' NDVs, capped by `max(rows, 1)` of the side.

`stats` gains what this reads and the catalog and the footer cache lack: a table's flat columns in
schema order, from its footer, for the asks' names.

## The default mark

An estimate carries every predicate it holds at a default selectivity: a node's own, after its
children's in child order, without repeats (`Estimator.node`, `cardinality.py:167-175`).

**Its text is the engine's,** the predicate as the plan text prints it (`plan_text`), except that a
column is named as the prototype names it: by its name in the node's input, with `@<index>` only
where names collide there (`engine_ir.py:124-131`). Two marks repeat when their texts are equal, so
tpch q22's two filters over `c_phone`, one at index 0 and one at 1, are one mark on both sides. The
prototype prints its own lowered expression (`estimator.text`, `:190-213`: floats, pandas dates and
intervals, a CASE or a `coalesce` as a dataclass repr), which no engine form equals, and nothing
reads the text: q20's condition 1 only asks whether the marks with and without samples are equal
(`rule_r.py:157-159`), and conditions 2 and 3 are not taken. So parity compares a node's number of
marks, which holds how they gather and where they stop, and the text is not compared; the reference
stays as it is.

## q20's sample

- **`analyze`** writes `<dir name>.samples` beside the sidecar, in `gen_samples.py`'s format
  (`samples.py:1-10, 27-63`): per top-level string column (Utf8, LargeUtf8 or Utf8View; not binary,
  not a nested leaf) of every table, tables by file and columns in footer order, a heading `==
  <table>.<column> null_ppm=<n>`, `n` being `whole(nulls × 10^6 / rows)` and 0 for a table of no
  row; then value `i` of 1,024 taken at row `floor(i × rows / 1024)` in file order, `\`, newline,
  return and tab escaped, NULL as `\N`; a table under 1,024 rows gives every row, and one of no row
  only its headings. The committed `tpch.sf1.samples` and `tpcds.sf1.samples` are what it writes,
  byte for byte, and pbench gains one. `gen_samples.py` goes; its recount
  (`test_reference_stages.py:100`) moves to `analyze`'s in the pipeline.
- **`stats::Samples`** opens it beside the data or at a path; a missing or unreadable file fails the
  opening, as a sidecar's does; what a door does without one (sf40 has none yet) is design 3.2's
  rule for statistics, applied by the task that opens the door. `PlanStatistics` gains it beside the
  catalog and the footer cache; a CPU opt cell passes its dataset's, opened once per test binary.
- **The share** (`samples.py:67-78`): a `LIKE` with a literal pattern over a column with a base
  matches the sample's non-NULL values, `%` any run and `_` one character, every other character
  itself, case-sensitive; `s` is the matches over those values, at least 1/2048, and 1/2048 when
  there are none; LIKE keeps `s` and NOT LIKE takes `1 − s`, either times one less the sample's
  `null_ppm / 10^6` (the whole table's, not the node's). It is informed and carries no mark. A
  `LIKE` whose pattern is a column, an ILIKE, or one under a CASE keeps the default.

## Parity

- **The oracle** is stage F's `<mode>.ordered.txt` at all five modes, tpch and tpcds: its node lines
  are the estimates of the written plan, in preorder (`stages.py:216-237`, `rule_r.py:169-170`),
  4,147 tpch and 27,435 tpcds node lines with 729 and 4,799 `default` lines; per mode (`tp1-single`,
  `tp1-rowgroup`, `tp4-single`, `tp4-rowgroup`, `tp4-sized`) 587, 587, 1,045, 964 and 964 tpch,
  3,664, 3,664, 7,109, 6,499 and 6,499 tpcds. Stage O's sections whose plan is written print the
  same lines (34 of 34 tpch, 17 of 17 tpcds at `tp1-single`); its ordered plans wait for
  `join-order`.
- **The test** plans each section's query at its mode with the written knobs, estimates the tree
  with the committed sf1 exact catalog, a footer cache and the committed samples, renders `node <i>
  <Kind> rows=<n> width=<n> ndv=<n,…|-> null_ppm=<n,…|->`, each figure `whole` of the estimate and
  `null_ppm` `whole(share × 10^6)`, and compares them byte for byte, and each node's number of marks
  with the number of its `  default` lines. The sections the reference skips as refused are refused
  by the planner too, and the set of them is equal. It counts what it compared per bench and mode
  against the counts above, and a planted difference turns it red. It is an integration target of
  its own over a renderer in `test_support`, run in the CPU job that has the sf1 data, named in
  `pipeline.yml` and `ci_coverage.rs`.
- **C_out** is held to the `guard … written=<n>` line of every OF section at its five modes (240
  tpch, 410 tpcds): the written plan's `join_bytes`.
- **Named differences:** none are expected. A difference whose cause is on the engine's side is
  fixed; one on the prototype's side is fixed there and its sections remade in a commit of its own.
  Any left is listed in F's `differences.txt` (filled by `filters-on` and `order-on`,
  `prototype-stages.md:109-111`, and by this task where it finds one) in its format, a node by its
  post-order index (`reference.py:6-7`), with its cause, and a test holds that each listed one still
  differs.
- **Exact and estimated counts:** the same rendering over the sf1 `.hll.json` sidecars, at every
  mode, lists in the artifacts each node whose figures differ from the exact ones, for `order-on`'s
  HyperLogLog pass. Not judged.

## Left to the tasks that read them

Each recorded in the receiving outline and in design sections 3.4, 9 and 12, in this task's commit:
- **The sizing pass without the budget** (design 3.2) goes to `join-order`, which sizes the seed
  tree for ordering.
- **The conf weight** (`estimated_cost`, `cost.py:70-83`), read only by the pre-run bound, goes to
  `probe-first`, with how production reads `cost_model.conf` (parsed today only in `test_support`);
  its oracle is OPF's `pre-run … written=` lines.
- **The statistics reaching `optimize`:** `plan_optimized` still drops them; `clusters` passes them.
- **The `asked` lines and rule R's set walls** arrive with `join-order`, which runs DPhyp with the
  recorder on; `clusters`' outline then holds its cluster text without them, and tpch q5's set wall,
  its one reference wall, comes with `join-order`.
- **The decision log** gains no line here, since nothing estimates while planning; which of the
  per-node figures and marks enter it (design 3.4, `prototype-stages.md:104-107`) is `join-order`'s,
  the first task that estimates while planning, and design 3.4 says so.
- **The overlay for measured builds** (`probe_first.py:193-224`) goes to `probe-first`, its only
  writer: it keys measured figures to nodes across a rebuild, which needs the loader ordinals no
  engine code carries yet. `probe-first` adds to `optimizer::estimate` what reads it: an overlaid
  node's figures in place of its estimate before its parent reads them, no mark at a measured node,
  and a join's key NDV read from a measured key set (`cardinality.py:58-59, 167-175, 337-338`).
- **The mark-count parity** holds for the O, OF and OPF parity of `join-order`, `order-on` and
  `probe-first`, by the same naming of columns, since their reference prints the same mark text.
- **A build's estimated rows** (`estimated=`, `in_flight.py:98`) print with the order on (design
  3.4, `join-order.md:28`); `filters` and `filters-on` compare stage F's survivors without them.
- **The sf40 samples** are counted by the first task that commits sf40 plans with the order on.

## Tests

- **`--lib`, in `optimizer/estimate/tests/`:** the prototype's own cases for what this task builds,
  ported with their values, from `test_estimator.py`, `test_cardinality.py`, `test_cost.py`,
  `test_default_mark.py` and `test_rule_r.py`'s lookup cases; not those of `scaled`, a memory
  source, `estimated_cost`, the executor's fanout or an overlay; one mark reached through two
  children counted once; rule 3's four resolutions and the 0.98 edge; the width table, a sink and a
  type outside it; the floor of the lookup; a date range, a timestamp range within one day,
  decimal(38) bounds, an all-NULL group, a group without statistics, a scan of no group, a footer
  without a NULL count; the ask recorder's order and first-wins; the sampled share at the floor, NOT
  LIKE, and a node whose NULL share differs from the sample's; `whole` at a half.
- **Parity,** above.
- **A sweep:** every tpch, tpcds and pbench plan at five modes estimates with and without samples,
  without error: every figure finite, every NDV at most its rows, every NULL share in [0, 1].
- **`analyze`:** the samples' recount byte for byte for the three sf1 datasets; a file of every
  escape, a table under 1,024 rows and one of no row.
- **Invariance:** every plan golden, `.cpu.txt`, `.cost.txt`, decision golden and answer unchanged;
  the opt cells with the samples equal their written goldens.

## Scope

- `peacockdb-core/src/optimizer/estimate/` (new) and its tests; `optimizer/mod.rs` (the re-exports,
  the comment at `:117`). The API that changes: the optimizer's facade, `stats::Samples` and the
  columns in schema order, `planner::PlanStatistics`' samples.
- `peacockdb-core/src/stats/`: the samples in `analyze`, `Samples`, the schema order;
  `planner/mod.rs`; `test_support/`: the renderer, the opt cell's samples; the parity target.
- `testdata/stats/`: `pbench.sf1.samples`; `testdata/gen_samples.py` removed.
- `scripts/exec_model/`: `tests/test_reference_stages.py`'s recount; `README.md`, `optimizer.md` and
  `optimizer/samples.py` where they name `gen_samples.py`.
- `.github/workflows/pipeline.yml` and `ci_coverage.rs`: the samples' recount, the parity target.
- `llm-wiki/architecture.md`: a section "The cardinality estimate (`optimizer::estimate`)" beside
  *The optimizer*, its name kept apart from the memory model's estimate; *Table statistics*' diagram
  and its sentences on `PlanStatistics` and on what reads it. `llm-wiki/build-test.md`: the parity
  target and its minutes, the samples' recount, *Opt cells*' statistics, the lines naming
  `gen_samples.py`. `llm-wiki/tickets/optimizer.md`: #19 narrowed (the estimator exists; the memory
  model's use of it is later work) and its `estimator.rs::rows` made `memory_estimation.rs`'
  `Tree::rows`.
- `optimizer-port-design.md` sections 3.4, 9 and 12, the outlines `clusters.md`, `join-order.md`,
  `filters.md`, `filters-on.md`, `probe-first.md`, `order-on.md`, and the board's rows for 9, 11, 12
  and 16 (`tasks.md`): the hand-offs above, and 9's needs (2b, 2c, 8).

## Constraints

- Nothing plans by the estimate: every committed golden and answer stays byte for byte; the
  reference moves only by fixes on the prototype's side, each in a commit of its own.
- #294, #295, #297, #304 and #321 stay as the prototype left them (design section 13).
- CPU only.

## Verification bar

- Stage F's node lines and mark counts equal at five modes in both benchmarks, and the OF guard's
  `written=` at five modes, outside named differences, each with its cause.
- The sweep clean over the three benchmarks; the samples recount byte for byte; every test above
  green; the pipeline's CPU jobs, `dataset-matrix` and `cost-report` green.
- `llm-wiki/artifacts/estimator/`: the parity counts per bench and mode, the named differences, the
  exact-against-estimated list, and the time one estimate of each sf1 plan takes.

## Signoff

Solved under its constraints: nothing plans by the estimate, and no golden, answer or reference
section moved. Stage F's node lines and mark counts equal at five modes in both benchmarks, 4,147
tpch and 27,435 tpcds, and OF's guards, 240 and 410; no named difference. `analyze` writes the
samples byte for byte. Departures, none of them a shortcut or bandaid:
- The estimate's types are declared in `optimizer/mod.rs` and its methods delegate to
  `optimizer/estimate/`, since the layout allows no re-export.
- Files outside *Scope*: `plan_text/` for the marks' column naming; the CLI's help and its test for
  the samples; tickets #16, #20, #73, #141 and #146, which named #19 as the estimate's absence;
  board rows 13, 15 and 16 for the samples' hand-offs.
- The sweep and the exact-against-estimated list ride in the parity target rather than in targets
  of their own.
- `dataset-matrix` and `cost-report` green is the CI run of this commit; every local CPU target is
  green (`estimator-detail.md`).
