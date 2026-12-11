# The engine counts its tables, and reads the counts back

Kind: production

The estimator, the filters and rule R read per-column counts that only the prototype reads today:
the sidecars in `testdata/stats/`, counted exactly by DuckDB through `testdata/gen_stats.py` and
read by `scripts/exec_model/optimizer/stats.py`; no Rust code reads them. This task makes the
counting and the reading the engine's (`optimizer-port-design.md`, section 3.5): `peacockdb
analyze`, the sidecar's format 3, the `StatisticsCatalog`, the composite lists, and the footer
range reader with its cache. Nothing plans by them until `estimator` and `filters`.

## `analyze`

- **The command:** `peacockdb analyze <dir>` counts every table of a dataset directory. `--exact`
  counts exactly and writes `<dir>/../stats/<dir name>.json`; without it the count is estimated
  and written to `<dir name>.hll.json` there, so neither overwrites the other; `--out <file>`
  names another path. `--composites <file>` names the sets to count, by default
  `<dir>/../stats/<bench>.composites` where it exists, `<bench>` the dataset's name before its
  scale. `--asked <log>` needs `--composites`, inserts into that file the sets a decision log
  records as asked and not found, and counts them.
- **The parser.** `main.rs` (`peacockdb/src/main.rs:18-36`) gains `analyze` as a subcommand under
  `subcommand_negates_reqs`, its run fields made optional, so `peacockdb --data-dir … --query …`
  runs as today and `peacockdb analyze <dir>` asks for no `--query`.
- **What it counts,** per flat column (a leaf whose path has no `.`, as `flat_columns` decides,
  `stats.py:43-46`; list and struct leaves are never read, so sf40's `partsupp` embeddings cost
  nothing and one sidecar fits both `--embeddings` modes): its NDV, NULLs not counted, an all-NULL
  column 0; for a string or binary column its mean length in bytes; its non-NULL rows, and for an
  integer, date, timestamp or decimal column its least and greatest value, which the bounds below
  use. Per listed set: the NDV of its tuples over the rows where every column is non-NULL, and that
  row count (`gen_stats.py:82-83`).
- **Values,** as both counts read them: each physical value encoded alone, an INT32 or INT64 as the
  8 little-endian bytes of its value widened to 64 bits, a BOOLEAN as one byte 0 or 1, an INT96 as
  its 12 bytes, a FLOAT or DOUBLE widened to 64 bits after every NaN is made one NaN and -0.0 is
  made 0.0, then its 8 little-endian bytes, a BYTE_ARRAY or FIXED_LEN_BYTE_ARRAY as its length in 4
  little-endian bytes and then its bytes. A set's tuple is its columns' encodings one after another,
  which the lengths keep apart.
- **The mean length** is the bytes over the non-NULL rows as an `f64`, written by Rust's `{:.3}` of
  that binary value, trailing zeros dropped to one digit after the point: `62.5695` over 10,000
  rows of `supplier.s_comment` is `62.569`, as Python's `round` gives, and `18.000` is `18.0`. It is
  0.0 when every row is NULL. Both counts write it exactly.
- **Exact:** a set of encodings per column and per listed set, at sf1 and for pbench. Its counts
  equal `gen_stats.py`'s, which it replaces in the pipeline.
- **Estimated:** per column and per set, a set of encodings while it holds no more than 65,536,
  turned into a HyperLogLog above that and counted on: 14 bits of index, 16,384 registers, the
  estimator of DataFusion's copy
  (`datafusion-functions-aggregate-45.0.0/src/hyperloglog.rs:142-157`), which is `pub(crate)` there
  and refuses dates and decimals (`approx_distinct.rs:300-321`), so the engine has its own. Below
  the threshold the count is exact; HyperLogLog's error is in its largest counts only. Its hash is
  XXH64 at seed 0 (`twox-hash` 2.1.2, already in `Cargo.lock`) over the encoding above, an algorithm
  no dependency's version can change, as ahash's can (`ahash-0.8.12/README.md:23`). Same data, same
  sidecar, byte for byte.
- **The estimate's bounds.** An estimated NDV is held between the greatest `distinct_count` any of
  the column's chunks records (DuckDB writes it, exactly, in about 70 % of sf1's chunks) and the
  least of its non-NULL rows and, for an integer, date, timestamp or decimal column, its greatest
  value less its least plus one, in `i128` units (`key-stats`' conversion, written by whichever of
  the two tasks lands first), computed without overflow; a set's is held under its counted rows. The
  checks at load (below) then hold for estimated entries as for exact ones.
- **One pass per table:** row group by row group, every column's sets or registers filled in the
  same read, so memory is one row group and the counters.

## How far the estimate is from the count

The 2 % that design section 3.5 carried, from section 2's 1.7 %, was measured with ahash's hash over
columns only, and a rerun of the same estimator with other 64-bit hashes over sf1 crossed it (3.45 %
at worst in tpcds, among columns of a few dozen values that the exact count below the threshold now
takes). The bound is measured here, with XXH64 at seed 0, over every column and set of tpch and
tpcds at sf1, as `max(estimate/exact, exact/estimate)` after the bounds, 0 against 0 a match. Its
largest value, rounded up to the next 0.1 %, is written into the test that holds the sf1 estimated
sidecars to the exact ones, into `build-test.md` and into design section 3.5, which names it as the
bound this task measures. The task is `blocked` with the figures if the largest is over 3 %, or if
any column or set whose exact NDV is its non-NULL rows reads under 0.98 of them, since rule 3's
slack would then miss a key.

## Format 3

The format 2 layout stays (`gen_stats.py:85-92`): per table its fingerprint, per flat column `ndv`,
`method` and, for strings, `avg_bytes`, and the `composite` list; tables by file stem, columns in
footer order, one line per column, ending in a newline (`:96-106`, `:127`). Three things change:
- **The fingerprint** stays `{"rows": N, "statistics_sha256": "<hex>"}`, `rows` the footer's, and
  the hash is of a text both languages write alike from the physical statistics: one line per flat
  column and row group, in footer order then group order, of six fields split by one space: the
  column's path, the group's index, its rows, its NULL count or `-`, its minimum and its maximum or
  `-` for both. An INT32 or INT64 is in signed decimal (a `UINT_32` is its physical int), a BOOLEAN
  0 or 1, a FLOAT or DOUBLE the 16 lowercase hex digits of its 64-bit pattern, a BYTE_ARRAY or
  FIXED_LEN_BYTE_ARRAY `x` and its lowercase hex. A minimum and a maximum are both there or both
  `-`; one read from the deprecated fields, or of an INT96, counts as absent. That is the engine's
  rule. pyarrow reads it so only where the footer records its column orders; without them it reads
  the deprecated pair. Every sf1 file records them; before counting sf40, the task reads the
  `tpch-sf40` and `tpcds-sf40` footers for them and is `blocked` if any lacks them. The NULL count
  is read as `df-guards` reads it, so an absent count is `-`, not 0. Format 2 hashed Python's
  `json.dumps` of values (`stats.py:49-67`), whose float text Rust would have to imitate.
- **`"method"`** at the top, `exact` or `hll`, beside `"format": 3`; each entry keeps its own,
  `exact` for one counted below 65,536 values in an estimated file.
- **pbench** has a sidecar.

The committed `tpch.sf1.json` and `tpcds.sf1.json` become format 3 by `analyze --exact`. Every
`ndv` and `avg_bytes` equals format 2's; the comparison of the two is in the artifacts. The
reference's inputs digest the counts, not the bytes (`prototype-widths`, "Inputs"), so no stage
moves.

## The sidecars committed

| file | method | held by |
|---|---|---|
| `testdata/stats/tpch.sf1.json`, `tpcds.sf1.json`, `pbench.sf1.json` | exact | a recount in the pipeline, byte for byte |
| `testdata/stats/tpch.sf1.hll.json`, `tpcds.sf1.hll.json` | hll | a recount in the pipeline, byte for byte, and the measured bound against the exact files |
| `testdata/stats/tpch.sf40.hll.json`, `tpcds.sf40.hll.json` | hll | counted once from the `tpch-sf40` and `tpcds-sf40` buckets' data; the `s3-datasets` job (`pipeline.yml:940-978`), which reads every bucket footer, makes each table's fingerprint again through `stats.py` and compares, and a committed sidecar whose bucket has no manifest is a failure there, since `check_s3_datasets.py:93-96` returns before reading footers |

The sf1 estimated files are what `order-on`'s HyperLogLog pass reads (design section 5.2). A
reader given no path looks beside the data for `<dir name>.json`, then `<dir name>.hll.json`; at
sf40, where the data lies outside `testdata/`, the path is given.

## The composite lists

`testdata/stats/<bench>.composites`, one per benchmark and shared by its scales: one
`table(col, col, …)` per line, the columns as written, the lines sorted by table and then by the
columns as a set; a set is the same set in any order of its columns. tpch's 3 and tpcds' 15 are
`gen_stats.py`'s `COMPOSITE` (`:31-54`); pbench's is empty. A table or column the data lacks is an
error. `--asked` inserts a set only if no listed set has its columns, keeping the order. A test in
the cost-report job holds every sidecar's sets equal to its benchmark's list, and `build-test.md`
states that a change to a list counts every sidecar of that benchmark again, sf40 included. Sets
asked and not found are not added here: `analyze --asked` adds them once `estimator` records
them, and the reference's inputs move then.

## `StatisticsCatalog`

- **The component** `stats` (`peacockdb-core/src/stats/`), new; `lib.rs`, its count of components,
  `COMPONENTS` (`visibility.rs:20`) and `coding-style.md`'s lists gain it. It owns the counting,
  format 3, the catalog and the footer reader. Its catalog and reader have no production caller
  until `probe-first`, and say so with a `cfg_attr` allowing `dead_code`, as
  `coding-style.md:218-222` has components do.
- **Opening:** a sidecar and its data directory in. A missing or unreadable sidecar, or another
  format, fails the opening. A table the sidecar lacks, or whose fingerprint differs from its
  footers', is listed with its reason and answers none, as the prototype refuses a table only when
  it is read (`stats.py:125-137`), so only clusters over it keep their order and rule R names it.
- **Checks at load** (design section 3.5): an entry whose NDV is over the column's rows less its
  NULLs (its rows where a NULL count is absent), under the largest `distinct_count` a chunk
  records, or over an integer, date, timestamp or decimal column's range in `i128` units, is
  dropped, listed with its reason, and not repaired; a check whose figure a chunk lacks is not
  made. A set is checked against its table's rows only. The bounds of `analyze` make an estimated
  entry pass them.
- **What it answers:** per column its NDV and mean length, or none; per set, in any order of its
  columns, its NDV or none, as `composite_ndv` (`stats.py:118-123`); the method; the tables and
  entries listed. Rows, NULLs, minimum and maximum are the footer reader's, over the row groups a
  scan reads.
- **The planner** takes it with the footer cache: `plan_optimized` (`opt-identity`) gains
  `Option<PlanStatistics<'_>>`, the catalog and the cache by reference, and `planner::plan` passes
  none. A CPU opt cell passes its dataset's committed sf1 exact catalog, opened once per test binary
  and shared across threads, so it is `Sync`, and a cache of its own; it asserts nothing is listed.
  Device opt cells pass none until a rule reads them. Nothing reads them yet, so `opt-identity`'s
  identity test holds that opt cells with the catalog and cache equal their written goldens, and a
  `--lib` case holds a cache hit equal to a fresh decode of the same footer; `filters` and
  `estimator`, the first readers, hold their plans with and without the cache.

## The footer reader and its cache

- **One decode per file:** the cache, keyed by path, decodes a file's footer once through
  `df-guards`' function (an absent NULL count told from 0) and keeps it for as long as its owner
  lives: an opt cell owns one per case, `gpu-session` gives the session one, and `filters`' observer
  is handed the same by reference. It is `Sync` and counts its decodes and hits, which `join-order`
  budgets (design section 6). The planner's three readers today (`rowgroup_prune.rs`,
  `parquet_meta.rs`, `parquet_nulls.rs`) stay as they are.
- **Ranges:** per flat column, matched by path, never by leaf name (`parquet_nulls.rs:30-38` matches
  by name, and pbench's `d_kstruct.a` would meet another `a`), and per row group: rows, the NULL
  count or none, the minimum and maximum as Arrow scalars of the file's type through
  `StatisticsConverter`, or none. `filters` turns them into `i128` by `key-stats`' conversion.
- A truncated or unreadable footer is an error, never a panic.

## The decision log's `asked` line

`asked cluster=<its lowest ordinal> table=<t> columns=<a>,<b>,…`, columns in schema order, one per
set and cluster, as `prototype-stages`' `.ordered.txt` lists them per cluster; added to
`optimizer::log` with its round trip. `estimator` writes it (design section 3.5, rule 8);
`analyze --asked` reads it through the log's reader.

## The prototype

`stats.py` reads format 3: `FORMAT` (`:22`), the loader (`:88-91`) and `fingerprint` (`:49-58`),
with its tests (`test_stats.py`, `test_cardinality.py`), and pbench's sidecar as any other.
`gen_stats.py`'s counting goes. If `prototype-stages` has given it the sample of its condition 1,
that stays, with its benchmarks read from `testdata/stats/*.composites` once `COMPOSITE` is gone,
until `estimator` moves it into `analyze`; if not, the script is deleted, and `prototype-stages`
writes its sample with a script of its own there. `test_stats_sidecar.py`'s recount (`:36-46`) moves
to `analyze`'s; its check that every listed column is served (`:57-72`) stays, over format 3.
`test_stats_embeddings.py`, by hand, runs `peacockdb analyze --exact` over the external-embeddings
`tpch.sf1` and compares its bytes with the committed file: one sidecar fits both modes.

## Tests

- **`--lib`, in `stats/tests/`** (the cpu rung has sf1, `pipeline.yml:302-307`):
  - the exact recount of the three sf1 sidecars, byte for byte;
  - the estimated recount, byte for byte, and the measured bound against the exact files;
  - each sidecar opening against its data with nothing listed;
  - a stale table, a missing table, and each check at load on a crafted file;
  - a struct leaf named like another column;
  - the value encoding: NaN payloads, -NaN, -0.0 and 0.0, a string set whose concatenations
    collide, counted exactly and estimated;
  - the estimate's bounds on a unique key and a dense integer key above 65,536 values;
  - the mean length at a half (`62.5695`) and on whole values;
  - the footer reader: a truncated footer, a NaN bound, decimals stored as INT32, INT64 and
    FIXED_LEN_BYTE_ARRAY, a group with no statistics against an all-NULL group, the cache's counts;
  - format 3's text, and the `asked` line's round trip.
- **The fingerprint, Rust against Python,** over a crafted file of every flat physical type with
  float and double bounds, -0.0 and 0.0 among them (pbench's float chunks carry no bounds), a
  `UINT_32`, a FIXED_LEN_BYTE_ARRAY decimal and a chunk with no NULL count. The file and its
  expected text, lines ending in `\n`, are committed in `testdata/fixtures/` with the writer that
  made them named; the Rust test and the prototype's test each make the text from the file and
  compare it with the committed one.
- **The CLI,** in a new target `peacockdb/tests/cli.rs`: the run arguments unchanged, `analyze
  <dir>` asking for no `--query`, `--asked` on a log. The pipeline's build and run steps name it,
  and the comment it asserts (`pipeline.yml:280-284`) and `ci_coverage.rs` (`:202`, `:376`, `:754`)
  change with it.
- **The lists:** every sidecar's sets equal to its benchmark's `.composites`, in the cost-report
  job.

## Scope

- `peacockdb-core/src/stats/` (new); `lib.rs`; `planner/mod.rs` (`PlanStatistics`,
  `plan_optimized`'s argument); `optimizer/log` (`asked`); `peacockdb-core/Cargo.toml`: `twox-hash`
  and `serde_json`, and `sha2` from an optional dependency behind `test-support` to a production
  one, its comment with it.
- `peacockdb/src/main.rs` (`analyze`), `peacockdb/tests/cli.rs`; `SURFACE` (`visibility.rs:44-118`)
  gains the rows the binary calls in `stats`, each with its receipt.
- `test_support`: `corpus.rs`, the opt cell's catalog and cache.
- `testdata/stats/`: the files above and the three `.composites`; `testdata/gen_stats.py`.
- `scripts/exec_model/`: `optimizer/stats.py` and its tests, `tests/test_stats_sidecar.py`,
  `tests/test_stats_embeddings.py`, `README.md` (`:25`, `:85`, `:281`) and `design.md` (`:546`),
  which name `gen_stats.py` as the counter. `scripts/check_s3_datasets.py` (the sf40 fingerprints).
- `.github/workflows/pipeline.yml`: the Python step (`:190-214`), the cost-report job's `elsewhere`
  (`:622-624`, `:632-633`), the CLI target, the `s3-datasets` check.
- `llm-wiki/architecture.md`: a section on table statistics (none exists): the component, format 3,
  the estimate and its bounds, the catalog, the footer cache; `:53` and `:649-651` beside it.
- `llm-wiki/build-test.md`: `:7`, `:28`, the rows `:1286-1287` and the CLI target's, `:1439-1440`,
  `:1455-1457`, the tree `:1519-1524`, `:1561-1565`; the bound; the rule for a list change; the
  sf40 command.
- `llm-wiki/coding-style.md`: the components and the `dead_code` list.
- `optimizer-port-design.md`, section 3.5: the estimate exact below 65,536 values, its bounds, the
  measured bound in place of the 2 %, the `.hll.json` names.

## Constraints

- Nothing plans by the counts: every plan golden, `.cpu.txt`, `.cost.txt` and answer, the
  prototype's goldens (`<mode>.cardinality.txt`, `run.py`'s, `cost_report.html`) and the reference
  stay byte for byte.
- CPU only. The sf40 sidecars are counted once on a host that has the buckets' data, by the command
  `build-test.md` records.

## Verification bar

- The sf1 exact sidecars equal format 2's counts, and recount byte for byte in the pipeline.
- The bound measured and written in, or the task `blocked` with its figures; the sf1 estimated
  sidecars recount byte for byte and lie within it.
- The sf40 sidecars committed, and the `s3-datasets` job green over them.
- `test_stats_embeddings.py` green once by hand over external embeddings.
- Every test above green; the pipeline's `dataset-matrix`, `cost-report` and `s3-datasets` jobs
  green.
- `llm-wiki/artifacts/table-stats/`: format 2 against format 3, count for count; the estimate's
  error per column and set at sf1, its largest, and how many the bounds moved; `analyze`'s time and
  memory at sf1 and sf40.

## Signoff

Solved under its constraints: no plan, golden or reference stage moved; format 3's counts equal
format 2's, 505 of 505; the bound measured at 2.1 %, no key under 0.98 at sf1. Departures, none of
them a shortcut or bandaid:
- The `i128` conversion is `executor::value_as_i128`, where `key-stats` names it; `stats` calls it.
- `check_s3_datasets.py` has a test file of its own; the fingerprint fixture is rewritten under a
  switch of its own; the CLI's build line is `cargo test --no-run … --test cli`.
- At sf40 one key reads 0.9797 of its rows (`store_returns`' primary key); the artifacts list it
  for the tasks that read sf40.
