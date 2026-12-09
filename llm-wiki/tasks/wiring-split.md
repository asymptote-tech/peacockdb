# How a join is wired moves where the optimizer can reach it, and nothing changes

Kind: production

A new join order is assembled over GpuNodes (`optimizer-port-design.md`, section 3.1): the
optimizer wires each new join as the translator wires a written one, by the same functions. Today
those functions are private to `planner/translator/`, one of them is half DataFusion, nothing
builds a join's output schema from GpuNodes, and the budgeted mode makes its loaders' mappings by
translating the whole plan a second time. This task moves the GpuNode half of the wiring into
`plan`, splits `keyed_join` at the line where DataFusion ends, gives `plan` the join schema, the
swap of a join's sides and the cross join's wiring, and replaces the second translation by a
remap of the loaders. No plan changes.

## The wiring in `plan`

- **What moves** from `planner/` into a module of `plan`, `plan/wiring.rs`:
  - `shuffled` (`nodes.rs:226-233`), `merged` (`:237-243`), `co_partitioned`
    (`translator/common.rs:85-97`), `drop_null_keys_below_shuffle` (`nodes.rs:420-458`), each
    unchanged in body;
  - the coalesce that gives a build one batch per lane, written twice today (`keyed_join`,
    `nodes.rs:351-353`; `build_side`, `:712-714`), as one function both call. `shuffled`'s
    coalesce (`:227-231`) is another rule, a side that arrived as one batch made one again after
    its merge, and stays as written;
  - the helpers they read, `lanes` and `batches` (`translator/common.rs:206-215`); the private
    `lanes_of` (`plan/rebuild.rs:161-166`) is the same read and calls `lanes`;
  - `can_be_null` (`planner/nullability.rs:147`) and the helpers it reads (`nullable_at`, `:24-26`;
    `:239-329`), which work on GpuNodes only and which `drop_null_keys_below_shuffle` reads; the
    logical half of `nullability.rs` (`:30-145`) stays in `planner`.
- **How it is reached.** `plan`'s modules are private (`plan/mod.rs:11-28`), and a sibling reaches
  only what `plan/mod.rs` declares (`coding-style.md:183-206`). What the translator still calls
  after the split, `shuffled`, `merged`, `lanes`, `batches`, the one-batch coalesce and the
  functions below, gets a `pub(crate)` delegate there whose body is one call; the bodies, including
  `remap_loaders`, live in `plan/wiring.rs`. `co_partitioned`, `drop_null_keys_below_shuffle` and
  `can_be_null` have no caller outside `plan` once the tail is `plan`'s, so they get no delegate
  here; `clusters` adds the ones it calls. `plan` gains no import from `planner` or from
  DataFusion's physical plan: what moves reads GpuNodes, `JoinType` and Arrow schemas, which `plan`
  already imports (`plan/mod.rs:37-38`).
- The translator's callers (`nodes.rs`; `translator/aggregate.rs:18`, `:507-508`, `:549-550`,
  `:562`, `:567`, `:572`) name the new home.
  `planner/tests/null_analysis.rs` tests `can_be_null` alone, on hand-built nodes, and moves to
  `plan/tests/null_analysis.rs`.

## `keyed_join`, split

`keyed_join` (`nodes.rs:312-369`) reads DataFusion only to translate its two children
(`:324-330`) and, once more, for the output schema (`join.schema()`, `:367`); from `:331` it works
on GpuNodes.
- **`JoinWiring`,** in `plan`: the join type, the key pairs, the residual expression and its
  columns, `null_equals_null`, the projection. It replaces `KeyedOn` (`:303-308`), which lacks the
  type. `hash_join` (`:269-300`) and `null_equal_keys` (`:376-415`) build it.
- **The head** stays in the translator: the children translated and the `JoinWiring` gathered.
- **The tail** is `plan`'s, as `wired_join(build, probe, wiring) -> Result<Box<dyn GpuNode>,
  PlanError>`. It checks first, so a wiring the optimizer gets wrong is an error and not a panic
  (design section 3.2): each side declares a layout and a schema, as `lanes`, `batches` and
  `co_partitioned` expect (`translator/common.rs:90-97`, `:206-215`); `check_keys`,
  `check_filter_columns` and `check_projection` (`plan/join.rs:214-340`) hold over the sides'
  schemas, as `drop_null_keys_below_shuffle` indexes by key (`nodes.rs:433-441`). Then it merges
  both sides to one lane where they are not co-partitioned (#140), drops NULL keys below a
  droppable side's scatter (#137), and coalesces the build, in that order, as `:331-368` does.
- **The output schema** is derived, not taken: `joined_schema(build, probe, join_type,
  projection) -> Result<Schema, PlanError>`, in `plan`, as DataFusion builds a hash join's: the
  sides the type emits (`emitted_sides`, `plan/join.rs:440`), the fields of a side the type pads
  made nullable (`unpadded_sides`, `:139`), a mark column as DataFusion names it, then the
  projection over that table. `wired_join` reads it; the head compares it with `join.schema()`
  (names, types, nullability) and refuses a difference as a `PlanError` naming the join, so the
  corpus planning unchanged at five modes is the derivation equal at every hash join it plans.
- **`JoinWiring::swapped(build_width, probe_width) -> Result<JoinWiring, PlanError>`,** the same
  join with its sides exchanged: the type mirrored (`Left` and `Right`, the semi and anti pairs;
  `Inner` and `Full` their own; `LeftMark`, which has no mirror, a `PlanError`), each key pair
  reversed, each residual column's side exchanged, and the projection renumbered so the swapped
  join emits the same columns in the same order (for a type that emits both sides with no
  projection, the one that puts the old build's columns first). A swap that misses one of the four
  drops NULL keys on a preserved side (`null_key_droppable`, `plan/join.rs:399`) and loses rows.
- **`wired_cross(build, probe, projection, schema) -> Result<Box<dyn GpuNode>, PlanError>`,** the
  GpuNode half of the cross join, for the one-row cross joins the optimizer keeps (design section
  4.4, #320): the build merged and made one batch, the probe merged (`nodes.rs:127-135`,
  `build_side` `:707-716`). The translator's two cross arms, the cross join (`:127-135`) and the
  nested loop with no predicate (`:731-740`), and `build_side` call it or its pieces;
  `past_rowmarkers` (`translator/common.rs:35-80`) reads DataFusion and stays.
- `optimizer` calls the tail for every join it assembles (`join-order`); the lanes it plans by
  relation mask and the hash it restores above a join are `join-order`'s, ported from the
  prototype's `planned_lanes` and `_reads_hash` (`scripts/exec_model/optimizer/disassembly.py:269`,
  `multijoin.py:219`), not this task's.

## The remap of the loaders

`pipeline::plan` translates once at the seed batch size and, in the budgeted mode only, again at the
sizes the estimator solved for (`planner/pipeline.rs:31`, `:48`), refusing a second pass that
reaches another number of sources (`:52-60`). A target changes only what each loader carries for its
batching: lane counts do not read it (`lanes_for`, `nodes.rs:534-549`), and a loader keeps its
survivors, its lane count and its scan (`plan/mod.rs:920-938`, `scan_of`,
`plan/rebuild.rs:132-138`).
- **The partition function.** `partition` and its chunking (`scan_mapping/partition.rs:20-106`,
  `balanced_chunks`, `batches_of`) move unchanged to `plan/partition.rs` behind `plan::partition`,
  the planning partition; `build-gate`'s batch shape is another function in that module, which
  calls it. Whichever of the two tasks lands first moves it, with its tests
  (`scan_mapping/partition/tests.rs`). The relays `translator::partition`
  (`translator/mod.rs:121-128`) and `planner::partition` (`planner/mod.rs:134-142`) go, and their
  callers (`prototypes/fuser/fuse.rs:236-240`, `prototypes/fuser/tests.rs:17`, `:70`) name
  `plan`'s.
- **`remap_loaders(tree, targets) -> Result<Box<dyn GpuNode>, PlanError>`,** in `plan`: the targets
  in the estimator's source order, the loaders numbered as `PlanDag::in_post_order` numbers them
  (the estimator's own walk, `planner/memory_estimation.rs:108-142`; a `GpuEmpty` is no loader).
  The tree comes back rebuilt through `plan::rebuild`, each loader with every field it carries set
  for its target: its mapping made again from its survivors over its own lane count as the
  translator's `loader` makes it (`nodes.rs:572-582`), through `plan::partition` as it stands when
  this task lands, at `Sized` with that target; and, once `build-gate` gives the loader its
  `Batching`, that too, which in the budgeted arm is then the remap's to set and not
  `batching_for_source`'s. A
  loader with no survivors keeps `[[]]`, as the translator writes it (`nodes.rs:575-576`), and takes
  its target. A count of loaders other than of targets is a `PlanError`, the refusal the second
  pass made.
- **The pipeline** calls it in place of the second `translate` in the budgeted arm; the first
  translation and its estimate are as before. The optimizer is called at the entry of `checked`
  (`opt-identity`, `:68-77`); where it returns a tree in the budgeted arm, that tree is validated,
  estimated and its loaders remapped at the targets it solved for, then goes through the rest of
  `checked`, all inside the fallback: an error there runs the written tree and is logged as any
  optimizer error is. `checked` takes the sizing for that. The other arms have no target to set.
- **What loses its caller.** The first pass drops its `with_source_targets` call, whose list is
  empty (`pipeline.rs:24-30`). `with_source_targets` and `sources_reached`
  (`translator/mod.rs:40-76`) are then read only by the invariance test below; they stay, each
  with `#[allow(dead_code)]` naming that test (`coding-style.md:81-85`). The target arm of
  `batching_for_source` (`nodes.rs:520-529`) needs none, since `source_targets` stays read
  (`:523`). The remap calls `rebuild` and `scan_of` through their `plan/mod.rs` delegates, which
  lose their `#[allow(dead_code)]` (`plan/mod.rs:1031`, `:1037`).
- **What it makes untrue,** rewritten: `pipeline.rs:1-8`, `:35-36`; `planner/mod.rs:3-5`,
  `:7-8` (the 206-section test reaches `translator`), `:81-82`; `planner/tests/mod.rs:4-6`
  (`can_be_null` leaves); `translator/mod.rs:42-43`, `:71-72`; `nodes.rs:518-519`, `:572-573`;
  `memory_estimation.rs:136-137`; `memory_estimation/tests.rs:345-346`; `plan/rebuild.rs:1-2`;
  `plan/mod.rs:1-9` ("neither planner nor executor"); `lib.rs:3-5` (`plan` "the vocabulary");
  `architecture.md:35-44` ("It translates twice").

## Invariance

Design section 7 asks the remap and the split each for a test of its own, beside every golden
unchanged:
- **The remap against the second translation:** for every query of tpch, tpcds and pbench planned
  at `tp4-sized` (206 of its 225 sections, 48, 82 and 76; the 19 refusals as refusals), the tree
  the remap makes
  equals the tree a second translation at the same targets makes, the second translation called
  through the translator's own entry: as `{:#?}`, since the rendering prints neither survivors nor
  `can_be_null` nor the loader's `Batching` (`plan/tests/layout_injection.rs:25-28`), and as text.
- **The remap on its own,** over a tree the test builds, not the translator: a distinct target per
  loader, each making a different mapping over its loader's survivors so that a misnumbering shows,
  a `GpuEmpty` between two loaders, a loader with no survivors; each loader's expected mapping
  written out. A count of targets one more and one less than the loaders, refused.
- **The pipeline's call,** through `opt-identity`'s seam with a stand-in optimizer at `tp4-sized`:
  one that returns a join with its sides swapped by `JoinWiring::swapped`, whose loaders carry the
  targets its own estimate solved for. The test asserts first that at least one loader's mapping at
  the swapped tree's targets differs from its mapping at the written tree's, and its query is chosen
  to meet that, since targets are rounded to a power of two and capped at a source's bytes
  (`planner/memory_estimation.rs:52-69`, `:93-98`) and a swap can leave every one in place; one
  whose tree the estimate refuses, after which the written tree runs and the log names the error.
- **The tail,** over GpuNodes the test builds, each against its expected tree written out:
  co-partitioned sides keep their lanes; sides hashed apart merge to one; a droppable side behind a
  scatter gains its `IS NOT NULL` filter and a set-semantics one does not; a single-batch build is
  not coalesced again; a residual and a projection pass through. A key past a side's width, a
  residual column past its side, a projection past the joined width and a sink as a side are each a
  `PlanError`.
- **The schema:** `joined_schema` for every type the engine plans
  (`planner/tests/join_capability.rs:138`), with and without a projection, against its expected
  schema written out.
- **The swap:** for every type but `LeftMark`, with keys, a residual and a projection, the join
  wired both ways over the same two sides emits the same schema and, run on the CPU, the same rows.
  Both sides are scattered over at least two lanes, each holds a NULL key and a key the other
  lacks, and their columns are named apart, so a missed mirror or a misplaced filter shows;
  the `IS NOT NULL` filter lands on the same relation both ways; `LeftMark` refused.
- **The cross join:** `wired_cross` over a many-lane build and probe, against its expected tree.
- Every plan golden, `recipe-payloads.txt`, every `.cpu.txt` and `.cost.txt` byte for byte; the
  translator, join-capability, null-key, null-analysis and rebuild tests unchanged but for their
  imports (`translator/tests.rs`, `planner/tests/join_capability.rs`, `null_key_filters.rs`,
  `distinct_from_keys.rs`, `plan/tests/null_analysis.rs`, `plan/tests/layout_injection.rs`).

## Scope

- `plan/wiring.rs` and `plan/partition.rs` (new, the latter if this task moves it), `plan/mod.rs`
  (the delegates, `JoinWiring`, `joined_schema`, `wired_join`, `wired_cross`, `remap_loaders`),
  `plan/join.rs` (the checks reached from `wiring.rs`), `plan/rebuild.rs`;
  `planner/translator/nodes.rs`, `common.rs`, `aggregate.rs`, `mod.rs`, `scan_mapping/`;
  `planner/nullability.rs`; `planner/pipeline.rs`; `planner/mod.rs`; `planner/memory_estimation.rs`
  (its comment); `prototypes/fuser/fuse.rs`, `prototypes/fuser/tests.rs`; `lib.rs`.
- Tests: `plan/tests/` (the tail, the schema, the swap, the cross join, the remap, the refusals,
  `null_analysis.rs` moved), `planner/tests/` (the remap against the second translation over the
  corpus, the pipeline's call).
- `llm-wiki/architecture.md`: `:35-44` (the remap), `:113-127` and `:521-525`, `:605-632` (where
  the wiring lives).
- `llm-wiki/build-test.md`: `:240-254`, `:257` (null analysis, 12, its path), `:282`, `:512`,
  `:934` (rows and counts that move), and the new tests' rows.

## Constraints

- No plan changes: every committed golden byte for byte; the CLI untouched.
- CPU only.

## Verification bar

- The remap equal to the second translation at all 206 planned `tp4-sized` sections, as debug and
  as text.
- The tail's, schema's, swap's, cross join's, remap's, refusals' and pipeline call's tests green.
- Every golden unchanged; the pipeline's CPU jobs green.

## Signoff

Solved under its constraints: one translation, then sizing; the remap equals the second translation
at every planned `tp4-sized` section as debug and as text, and no golden moved. Departures, none of
them a shortcut or bandaid:
- 212 of 231 sections, not 206 of 225: the six pbench lines df-guards added; the 19 refused are the
  same.
- Sizing is its own step ahead of `checked`, on the optimizer's tree only, inside the fallback; the
  fallback's test reaches a refusal at a 128 MiB budget and passes on the old pipeline too.
- The head holds the derived schema to DataFusion's; LeftMark's swap is refused.
