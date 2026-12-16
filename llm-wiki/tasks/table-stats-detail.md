# table-stats — detail

## Routing

- Branch `ENS-table-stats` from `ENS-opt-identity` (`254d7652`). `prototype-widths`,
  `wiring-split`, `key-stats` and `prototype-stages` are not in the tree.
- CPU only, through `scripts/build-test.sh`; the sf1 datasets linked in. sf40 is counted where the
  buckets' data is, by the command `build-test.md` records (*Table statistics*).

## Run log

- **The carried-over build cache failed the first build**, as it did for `opt-identity`:
  `flatc-fork` had another worktree's `OUT_DIR` baked in. `scripts/build-test.sh -- cargo clean -p
  flatc-fork` rebuilt it. Other native outputs (`zstd-sys`, `blake3`, `peacockdb-ffi`) name the
  same foreign paths; the rust-only build never runs them, and a default-feature build may need
  the same clean.
- **Format 2 against format 3:** `analyze --exact` over tpch and tpcds sf1 gives every `ndv` and
  `avg_bytes` of the committed format 2 files, 505 of 505. pbench, which had no sidecar, counted by
  a copy of `gen_stats.py` widened to pbench: 44 of 44, and `stats.py`'s new fingerprint of each
  of its five tables equal to the engine's. `artifacts/table-stats/`.
- **The bound:** tpch's largest is 1.02093, at `lineitem(l_partkey, l_suppkey)`, 8 entries moved
  by the bounds; tpcds' 1.01976, at `catalog_sales.cs_ext_discount_amt`, 16 moved. Written in as
  `BOUND = 1.021`, 2.1 %. No key reads under 0.98 of its rows. Before the figure was written in,
  both estimated recounts failed naming those two entries.
- **The fingerprint fixture:** `write_fixture` writes the file with parquet's low-level writer,
  chunk statistics only, column orders recorded; the Rust test and `test_stats.py` both read
  `fingerprint.txt` back from it. The Rust test failed while the files were missing.
- **The external-embeddings check by hand:** `test_stats_embeddings.py` green once, with the
  embeddings cache copied into a scratch directory under the tree, `PEACOCK_EMBEDDINGS_CACHE` and
  `PEACOCK_CLI` set, in the build image (its DuckDB 1.5.4 for the generator).
- **Time and memory at sf1**, dev profile, one core: exact tpch 22.5 s / 460 MiB, tpcds
  35.6 s / 580 MiB; estimated 7.1 s / 69 MiB and 13.6 s / 88 MiB. sf40: "sf40" below.

- **The suites, on the final tree:** `--lib` under `rust-only` 1339 passed and 2 ignored of
  1341 (35 in `stats::`), `cli` 5, `test_cpu_corpus` 3574, cost-report's
  `test_source_formatting` 61, `test_crate_privacy` 1; every exec-model Python file the
  cost-report and dataset-matrix jobs run, `test_check_s3_datasets.py` 5. The ffi rung
  (default features) was not built in this round.

### Fixes after the first pass

- **The CLI's build line is held again.** `line_builds_the_cli` took any `cargo test` naming
  `-p peacockdb`, so the run line satisfied it and the build line could go unnoticed. It takes
  `cargo build` or `cargo test --no-run` now, and a case pins that the run line is not the build
  line. With the build line deleted, `each_rung_has_its_ci_line_and_the_cli_is_built` went red.
- **`--asked` writes the list last.** It wrote the list before counting, so a logged set the data
  lacks stayed in it and failed every later count. It counts with the inserted list in memory
  and writes the list only after the sidecar. `an_asked_set_the_data_lacks_leaves_the_list_as_it_was`
  red first (the list held `t(a, z)`).
- **A dictionary is its values' type.** The file's Arrow schema hint can say
  `Dictionary(_, Utf8)` or `Dictionary(_, Int64)`; `units` and `is_string` read the hint, so a
  dictionary string had no mean length and a dictionary integer no span bound or range check.
  Both unwrap a dictionary now; a format test and a catalog test, red with the unwrap removed.
- **NULL counts over the rows** made the catalog's `rows - nulls` overflow (a debug panic);
  it saturates, and a crafted footer of 100 NULLs in a 3-row group lists the column. Red first,
  "attempt to subtract with overflow".
- The fixture README says the Python half needs pyarrow 25.0.1: 19.0.1 drops INT96 chunk
  statistics.
- Prose rewrapped where earlier edits ran past the width.
- **The ffi rung at default features**: the first build failed in `peacockdb-ffi`'s CMake, not on a
  foreign path: `third_party/cudf` is not checked out in this worktree (`rapids_config.cmake`
  missing). Its files, without `.git`, were copied from the main checkout at the pinned commit
  `43505bb9` for the build, then removed. `cargo test --no-run -p peacockdb-core --lib` then
  built with no warning.
- **Rerun after the fixes:** `stats::` 39 of 39, the sf1 recounts byte for byte with no sidecar
  moved (`--lib` is 1345 now); `cli` 5; `test_source_formatting` 61; `test_stats.py` 12,
  `test_stats_sidecar.py` 3, `test_check_s3_datasets.py` 5.

### Closing the gaps

- `build-test.md`'s CI paragraph said the CLI was built and not run; its `cli` target builds and
  runs it. The prototype's README names `PEACOCK_CLI` for `test_stats_embeddings.py`, in its
  manual row and its command.
- The `i128` conversion moved to `executor` (Decisions); its own tests there,
  `executor::key_values::tests`, red against a stub that answered none.
- **The sf40 keys against the 0.98 slack** (`artifacts/table-stats/`, *The sf40 sidecars' keys*):
  of 74 entries unique at sf1, one estimated key reads under 0.98 at sf40, tpcds
  `store_returns(sr_item_sk, sr_ticket_number)` at 0.9797 (tpch `c_custkey` 0.9838), and
  `store_returns`' 3-column set reads under its subset `(sr_customer_sk, sr_item_sk)` over the same
  rows. For `clusters` and `order-on` to judge; no figure in the spec or design moves.
- `architecture.md`'s nullability paragraph points at the footer cache; a `--lib` test holds
  `open_beside`'s fallback to `<dir name>.hll.json`.
  Red with the fallback made to read the exact path.
- **Rerun, from a cold build cache:** `--lib` under `rust-only` 1346 passed and 2 ignored of
  1348, the sf1 recounts byte for byte; `cli` 5; `test_source_formatting` 61;
  `test_crate_privacy` 1; the CLI built with no warning; `test_stats.py` 12,
  `test_stats_sidecar.py` 3, `test_check_s3_datasets.py` 5.

## Decisions

- **`key-stats`' `i128` conversion is `executor::value_as_i128`**, where `key-stats.md` puts its
  free functions over Arrow arrays (`executor/key_values.rs`): integers, unsigned ones by their
  declared type, dates, timestamps at any unit and zone, and `Decimal128`. `stats/convert.rs`
  keeps only `scalar_as_i128`, a footer bound through it. No layout rule forbids `stats` calling
  `executor`'s `mod.rs`; `key-stats` adds its gate, reduction and merge beside it.
- **A file whose footer records no column orders is refused by `analyze`**: its bounds would be
  the deprecated pair, which the engine reads as absent and pyarrow does not. That refusal is the
  sf40 column-order check at the moment of counting.
- **An INT96 has no range**: no `i128` units, so no span bound and no range check.
- **`<dir>/../stats` is taken lexically**, from the path as written: the sf1 datasets are links,
  and the parent of their target is another tree's.
- **Format 3 is read by name**: `serde_json` keeps its maps sorted, so `parse` returns tables and
  columns in name order and every reader looks them up by name; `text` writes footer order.
- **`dead_code`**: the catalog's and the cache's items carry `cfg_attr(not(test),
  allow(dead_code))`, since the harness build (`test-support`, no `cfg(test)`) calls only `open`,
  `listed` and `new`; `PlanStatistics` a plain `allow(dead_code)`. `CountedColumn`'s and
  `CountedSet`'s `rows`, `raw` and `extent` are read only by the bound's tests, and say so.
- **The fixture is rewritten only under `PEACOCK_WRITE_FINGERPRINT_FIXTURE`**, not
  `UPDATE_CANONICAL`: a corpus regeneration must not rewrite the contract between the two
  languages, and `testdata/fixtures/` holds files nothing regenerates.
- **The CLI's build line is its target's**: `cargo test --no-run … -p peacockdb --test cli` in the
  build step, the run beside `test_cpu_corpus`. `ci_coverage.rs` counts a `cargo test` naming the
  package as the bin's build, since building the target builds the bin.
- **`check_s3_datasets.py`** imports `stats.fingerprint` from the prototype, so the check and the
  reader cannot drift; its sidecar logic is held by `scripts/test_check_s3_datasets.py` over local
  parquet, a new step in the cost-report job.

## Departures from the spec

- `scripts/test_check_s3_datasets.py` and its pipeline step are new; the spec names the check,
  not a test of it.
- The fixture's writer runs under its own variable (above).
- `test_stats_sidecar.py`'s served check runs over pbench too, now that it has a sidecar.
- `lib.rs`'s count of components goes from eight to nine: it counts `test_support`, so `stats` is
  the ninth there and the eighth in `COMPONENTS`.
- The stale reason "pbench has no sidecar" for `test_ordered_corpus`'s benchmarks is dropped from
  `build-test.md` and the prototype's README; the test itself is unchanged.

## Own mistakes

- Gated the catalog's `dead_code` on `not(feature = "test-support")` first; the harness build has
  the feature and still leaves most items unread. `not(test)` is the gate.
- Guessed 13 columns for pbench's `dim` in the extent test; it has 12.
- The CLI test's first query was `count(*)`, which DataFusion answers from statistics and the
  planner refuses (#158); and it expected 20,000 for `fact(f_k, f_id)`, forgetting that a tuple
  with a NULL is not counted (18,966).

- Let the CLI's build check accept the run line, so it could not go red; wrote the composite
  list before its sets had counted; read the Arrow hint without unwrapping a dictionary; and
  subtracted NULLs from rows unsaturated. Each is fixed with a test above.

## What a later merge must recheck

- `prototype-widths`: the reference's inputs digest the counts, not the bytes, so format 3 should
  move no stage; run `run.py --reference` and compare `inputs.txt`'s digests after the merge.
- `wiring-split`: `plan_optimized`'s new argument and `corpus.rs`'s catalog against its split.
- `prototype-stages`: `gen_stats.py` is deleted; its sample of condition 1 needs a script of its
  own.

## sf40

- Data: the `tpch-sf40` and `tpcds-sf40` buckets, about 40 times sf1's parquet; only flat columns
  are read, so `partsupp`'s embeddings (most of tpch's bytes) cost nothing.
- Expected: about 5 minutes for tpch and 9 for tpcds on one core, memory near sf1's 69 and 88 MiB.
- The command, the dev-profile binary from `cargo build --features rust-only -p peacockdb`:
  `peacockdb analyze <dir>/tpch.sf40 --composites testdata/stats/tpch.composites --out
  testdata/stats/tpch.sf40.hll.json`, and the same for tpcds. A file without column orders
  refuses the count.
- Then the `s3-datasets` job holds each table's fingerprint to the bucket's footers.
- Counted by the command above, each dataset fetched with `scripts/env/fetch-sf40.sh` (its
  aggregate sha256 matched the pin) and removed before the next: tpch 263 s, 84 MiB, 8 tables, 62
  columns, 3 sets; tpcds 350 s, 115 MiB, 24 tables, 425 columns, 15 sets. Every footer had its
  column orders. A second count of tpcds gave the same file byte for byte.
