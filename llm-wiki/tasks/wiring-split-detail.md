# wiring-split — detail

## Routing

- Branch `ENS-wiring-split` from `ENS-opt-identity` (`254d7652`).
- CPU only: builds and tests through `scripts/build-test.sh`, its build cache carried over from
  opt-identity; the sf1 datasets linked in.

## Run log

### Work

Setup.

- The first `--lib` build panicked "failed to run flatc": the carried-over flatc-fork output
  held the old worktree's `OUT_DIR`. `scripts/build-test.sh -- cargo clean -p flatc-fork`, then
  the rebuild exited 0.

Red, then green.

- The new tests went in first, over `unimplemented!()` stubs of `JoinWiring::swapped`,
  `joined_schema`, `wired_join`, `wired_cross` and `remap_loaders`:
  `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --lib -- plan::tests::wiring plan::tests::remap plan::tests::null_analysis plan::partition`
  gave 19 failed, 20 passed (the 20 are the moved null-analysis and partition tests). After the
  implementation, 39 of 39.
- `a_tree_the_optimizer_returns_is_sized_for_itself` failed at its debug comparison before
  `pipeline.rs` sized the optimizer's tree, and passed after.
- Mutation: `JoinType::Left => JoinType::Left` in `swapped` fails
  `a_join_wired_both_ways_answers_the_same` with the filtered relations `["b"]` against `["p"]`;
  restored.
- `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --lib -- plan:: planner::tests::optimized planner::tests::remap`:
  108 passed, no warnings.

The remap against a second translation.

- `planner::tests::remap::the_remap_is_the_second_translation_at_every_tp4_sized_query`
  emulates the old pipeline (translate at the seed, estimate, translate again at the targets)
  and compares it with `planner::plan` as `{:#?}`, as the plan's text and as the memory model;
  refusals must be equal errors. 212 sections planned and 19 refused, of 231: tpch 48/0,
  tpcds 82/17, pbench 82/2. The spec's 206 of 225 predates df-guards (`0c43b5b1`), which added
  six pbench queries: `sort-below-join`, `topk-below-anti-join`, `topk-below-join`,
  `topk-below-nl-join`, `topk-below-semi-join`, `topk-over-joined-union`. The 19 refusals are
  the same as before it.

The optimizer's tree, sized for itself.

- Every swapped tpch tree at `tp4-sized` validates. Swapping the first hash join and remapping
  moves no loader at most queries; tpch q21 moves two, q8 and q9 one each. q21 is the test's
  query: the planned tree equals the remapped swapped tree, log `rules=none`.
- No `tp4-sized` swap at 2 GiB reaches a refusal of the optimizer's tree. The tpch
  `hash-join` holds 39,000,000 bytes for certain as written and 195,031,590 swapped, so at a
  128 MiB budget the swapped tree's estimate finds no batch size and the plan falls back to the
  written tree, log `rules=none` then `fallback error=Invalid`. That test passes on the old
  pipeline as well: it guards the fallback, it had no red step.

Formatting.

- rustfmt (`--edition 2024`) over the touched leaf files only. The moved
  `plan/partition/tests.rs` is byte-identical to its old copy, drift included; the drift at
  `plan/mod.rs` around line 968 predates this branch and stays.

The whole tier.

- `RUST_TEST_THREADS=2 scripts/build-test.sh --rust-only --build --run`: green.
  `test_corpus_goldens` 68, `test_cost_model` 3, `test_cpu_corpus` 3574, `test_golden_format`
  41, `--lib` 1325 passed and 2 ignored (1327, 22 more than before: 17 wiring, 2 remap, the
  second-translation comparison, 2 optimizer). The CLI built.
- The source tree's rules and privacy, as CI runs them:
  `scripts/build-test.sh -- cargo test -p cost-report --test test_source_formatting` 61 passed;
  `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --test test_crate_privacy`
  1 passed; `scripts/build-test.sh -- cargo test -p cost-report --bin cost-report` 57 passed.
- No golden changed: `git status --short testdata` is empty.

### Corrections

- The four exec-model comments that named the old `scan_mapping/partition.rs`
  (`operators/source.py`, `optimizer/dynamic_filters.py`, `optimizer.md`, `design.md`) now name
  `plan/partition.rs`. `git grep -nE 'scan_mapping/partition|planner/tests/null_analysis|translator::partition|planner::partition'`
  finds them only in the frozen specs (this one and `build-gate`'s, which cite lines as they
  stood), the archive and the dated reports; every wiki link into `peacockdb-core/` or `scripts/`
  resolves.
- `plan/mod.rs` reaches `check_keys`, `check_projection`, `check_filter_columns` and
  `unpadded_sides` through one-call delegates, not a `use` of `join`.
- The head's schema comparison is `agreed` in `planner/translator/nodes.rs`, tested in
  `nodes/tests.rs` (4): an equal schema accepted; one field's nullability, its name or type, or
  a missing field refused. Mutations: `agrees || true` fails 3 of 4; dropping the nullability
  comparison fails the nullability case alone.
- `build-test.md`'s totals recomputed from its tables. At the base the N columns sum to Rust
  8618, not the 8503 the header said: engine blocks 4950 + 9 + 3493 = 8452, plus the Rust rows
  of the second table 41 + 34 + 27 + 1 + 49 + 8 + 6 = 166. C++ 67 + 219 = 286 and Python 2035
  agreed. This branch adds 26 `--lib` cases (17 wiring, 2 remap, 1 second-translation, 2
  optimizer, 4 schema check): cpu 4976 with `--lib` 1331, Rust 8644, grand total
  8644 + 286 + 2035 = 10965.
- `coding-style.md`'s figure for `scan_mapping/`: 360 production lines (659 with its tests),
  still three entry points.
- Checks: `scripts/build-test.sh -- cargo test --features rust-only -p peacockdb-core --lib`
  1329 passed and 2 ignored (1331); `test_source_formatting` 61 passed; `test_crate_privacy` 1
  passed; `scripts/build-test.sh -- python3 scripts/exec_model/tests/operators/test_operators.py`
  72 passed, `.../optimizer/test_dynamic_filters.py` 26 passed (the Python edits are comments).
  No warnings.
- Four passages the branch made untrue, outside the spec's list, now read as the code runs:
  `distinct.rs`'s one translation, `translator/tests.rs`'s planner, the optimizer's fallback (sizing
  included) and `design.md`'s cross-join wiring. `test_source_formatting` 61 passed.
