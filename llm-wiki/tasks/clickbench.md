# ClickBench's `hits` table joins the correctness corpus and the benchmark

Kind: production

ClickBench is a public analytics benchmark: one wide table, `hits`, and 43 queries over it. The
table has 105 columns. The queries are scans, filters, `LIKE`, `GROUP BY` over strings and wide
integers, `COUNT(DISTINCT)` and top-N cuts. None has a join. `hits` becomes the fourth corpus
dataset and the third benchmark dataset. The engine does not change.

The reason is coverage that tpch, tpcds and pbench do not give. ClickBench has large string
groups, a row of 90 aggregates, a 105-column `SELECT *`, and timestamp functions. Other GPU
engines also publish their numbers on it. A query that the engine refuses today stays in the
corpus. Its refusal is declared, with a ticket for its cause.

Each measurement and estimate below has a tag. **Measured** means read by a tool, with the date.
**Published** means taken from a source outside the repo. **Modelled** means computed here, with
the computation given.

## The base

Paths and lines below are on master `135cbe82`. DataFusion facts are from DataFusion 45, the
version `peacockdb-core/Cargo.toml` names. DuckDB facts are from the DuckDB 1.5.4 CLI, the
version `docker/pins.env` names.

## The order of the work

Each query text is fixed before any answer to it is recorded. So the steps go in this order.
1. Preparation makes both sets, sf1 and sf10, and the buckets receive them.
2. DuckDB runs the 43 texts over both sets and finds every tie ("Tie-break keys"). Each tie gains
   its keys in the shared text, once.
3. Two measurements settle cells before any registry row. They are the CLI run of Q43 ("Q43's
   sort key") and the peak RSS of each query's cpu cells ("CPU memory").
4. The registry rows, the corpus lines and the sf1 goldens are made, then the CI steps.
5. The device cycle sets the `gpu_*` cells.
6. The first sf10 run times the cases and records the answers ("The benchmark"). Its tie check
   finds no tie and changes no text.

## Words

- The **source files** are ClickHouse's `hits_0.parquet` … `hits_99.parquet`, the
  `athena_partitioned` copy of `hits` on `datasets.clickhouse.com`. They hold 99,997,497 rows.
  `hits_99` holds 997,497 rows, and `hits_0` … `hits_9` hold 1,000,000 each (measured: parquet
  footers and a full read with DuckDB 1.5.4, 2026-12-18).
- A **set** is one directory `testdata/clickbench.sf<N>` that holds one file, `hits.parquet`, and
  nothing else. The engine makes one table per file and refuses a scan over two files
  (`peacockdb-core/src/lib.rs:74-128`, `scan_mapping/parquet_meta.rs:40-51`). The word names only
  the two clickbench sets; tpch and tpcds data are **datasets**.
- **sf** gives a set's size in units of ten source files. **`clickbench.sf1`** is `hits_0..9`.
  **`clickbench.sf10`** is `hits_0..99`.
- **Preparation** is the one DuckDB step that turns source files into a set. It changes the types
  of some columns and nothing else.
- A **cell** is one registry column of one query: a plan cell, a `cpu_*` cell or a `gpu_*` cell
  (`testdata/cost-registry.csv`). A cell is **on** when the registry says `enabled`. The code
  also counts `skip` as live (`test_cpu_corpus.rs:180-184`), but no clickbench cell is `skip`.
- A **refusal** is a cell that is off because the engine does not plan or run the query there. It
  names a ticket, as `test_support/registry.rs` requires of every off cell. A **refusal class** is
  one cause that several refusals share, with one ticket.
- A **tie** is two rows of an ordered answer that are equal on every `ORDER BY` key and differ in
  another output column. A row-by-row comparison has no tie rule (#306), so a tie fails a correct
  answer. A **cut** is the boundary that a `LIMIT` or an `OFFSET` makes. A tie can be inside the
  answer or across a cut.
- The **device cycle** is the GPU run of the corpus lines that records `gpu-result.txt` and sets
  the `gpu_*` cells (`llm-wiki/build-test.md`, "Golden files").
- The **pin** of a fetched set or dataset is its aggregate sha256, one line in
  `scripts/env/datasets.sha256` (see "Names").

## The sets

| set | source files | rows | bytes | row groups | read by |
|---|---|--:|--:|--:|---|
| `clickbench.sf1` | `hits_0..9` | 10,000,000 | 1,442,018,074 | 82 | the corpus, on CPU and GPU, in CI |
| `clickbench.sf10` | `hits_0..99` | 99,997,497 | about 14.3 GB | about 820 | the benchmark, on GPU and on CPU |

- The sf1 row is measured: preparation by DuckDB 1.5.4 on one thread, 2026-12-18. It took 33 s and
  peaked at 0.58 GB of RSS. Its row groups hold 32,562 to 124,814 rows. Its 105 columns are
  3.73 GB before compression; `Title`, `Referer` and `URL` are 0.83–0.86 GB each.
- The sf10 bytes are modelled: the 14.78 GB of all source files (measured, 2026-12-18) times
  sf1's ratio of output to source, 1.442 / 1.487. Its row groups are modelled as ten times sf1's.
- sf1 is close to `tpch.sf1` in bytes, 987 MB (`build-test.md`, "Datasets").

Both sets read one list of source files in one order, so sf1 is the first tenth of sf10, row for
row. In sf1, `CounterID` never decreases from row to row. The 100 files are not one sorted sequence.
In 16 of them, the smallest `CounterID` is below the largest of the file before. The footers'
statistics show it (measured with DuckDB 1.5.4, 2026-12-18).

Q37–Q43 filter on `CounterID = 62`. Three source files hold such rows: `hits_0` 413,825, `hits_1`
199,665, and `hits_57` 124,682. All of `hits_57`'s are on 2013-07-15. The footers' statistics ruled
out the other files, and a count read the three (measured, 2026-12-18). So these seven queries give
one answer on sf1 and another on sf10. Q42 returns no row on sf1 and 10 rows on sf10.

**The name follows the repo's `<dataset>.sf<N>` rule.** Many readers use the rule: `data_dir_for`
and `golden_dir_for` (`test_support/mod.rs:90-100`), the registry's `sf` column, and
`duckdb_result.py`'s sf1 path. Others are the benchmark report's `split_once(".sf")`
(`test_support/benchmark_report.rs:207,264`), the bucket regex and the calibration keys. With sf1
as the corpus set, every reader that takes the corpus to be at sf1 holds as it is.

## Preparation

`testdata/prepare_clickbench.sh --sf 1|10 [--source-dir DIR] [--check]` makes a set.
`testdata/clickbench/prepare.sql` holds its one statement:

```sql
COPY (SELECT * REPLACE (make_date("EventDate") AS "EventDate",
                        make_timestamp("EventTime" * 1000000) AS "EventTime")
      FROM read_parquet(@FILES@, binary_as_string = true))
TO '@OUT@' (FORMAT parquet);
```

The script replaces `@FILES@` with the list of source paths in number order, `hits_0` first. A plain
name sort would put `hits_10` before `hits_2`.

It replaces `@OUT@` with a temporary name per set, `testdata/.clickbench.sf<N>.part`, outside the
set's directory. The engine reads every file of a
set's directory and panics on an incomplete parquet file (`lib.rs:105-127`). So no partial
`.parquet` file is ever in that directory. The fetch's own temporary file, `hits.parquet.part`
inside the set's directory (`fetch-sf40.sh:120-127`), does not end in `.parquet`. The steps:

1. It downloads the source files the sf needs into `DIR`, if they are not there. `DIR` is
   `testdata/clickbench-source/` by default, which `testdata/.gitignore` ignores. Each file is
   checked against `testdata/clickbench/source.sha256`, which holds 101 lines: the 100 source
   files and the query file of "The queries". Under `CI`, `GITHUB_ACTIONS` or
   `PEACOCK_NO_FETCH` the script refuses to download, as `fetch_embeddings.sh` does.
2. It asserts the DuckDB version `"v1.5.4"`, as `generate_testdata.sh:67` does. It runs in the
   build image: `scripts/build-test.sh -- testdata/prepare_clickbench.sh …`.
3. It runs the statement under `SET threads=1`. The rows and the columns keep their source order.
4. It reads the written file's footer back. It asserts the row count and three types, then moves
   the file to the set's directory as `hits.parquet`. It prints the size, the row groups and the
   aggregate sha256.
5. If a step fails, the script removes the temporary file.

The statement changes three kinds of column:
- `binary_as_string` reads every `BYTE_ARRAY` column as `VARCHAR`. The source has no UTF-8
  annotation, so DataFusion would read `Binary`, and the device maps no `Binary`
  (`cpp/src/expr.cpp:80-100`).
- `EventDate`, `UINT_16` days since 1970, becomes `DATE`. `make_date(15901)` is 2013-07-15.
- `EventTime`, `INT64` seconds since 1970, becomes `TIMESTAMP`. Parquet stores it as `INT64
  TIMESTAMP_MICROS` with `isAdjustedToUTC=0`, which DataFusion reads as `Timestamp(Microsecond,
  None)`.

Every other column keeps its type. `ClientEventTime` and `LocalEventTime` stay `INT64`: no query
reads them except through Q24's `SELECT *`.

**A string that is not UTF-8 stops preparation.** DuckDB refuses it at the read: "Invalid string
encoding found in Parquet file" (measured on a two-row file, 2026-12-18). DuckDB leaves an
incomplete output file, which step 5 removes. All strings of `clickbench.sf1` are valid UTF-8
(measured: pyarrow 19's full validation of each of its 82 row groups, 2026-12-18).

**The bytes follow from the sources, the statement and DuckDB.** Two preparations of sf1 gave the
same sha256, `9f6ca2a9…2f5a` (measured, 2026-12-18). `--check` makes the set again in a temporary
directory and compares its aggregate with the pin. It downloads, so CI never runs it.

**The test** is `testdata/test_prepare_clickbench.py`. It writes two small source files with
pyarrow. Each holds the 105 columns in source order, in the source's own types: for example
`binary` strings, a `uint16` `EventDate` and an `int64` `EventTime`. The names come from
`dataset_checks.expected_columns`, and the test holds a map of the 105 source types. It then runs
`prepare.sql` through the DuckDB CLI. It checks:
- one output file, with the three types and every other type unchanged;
- 15901 as 2013-07-15, and 1373860800 as 2013-07-15 04:00:00;
- the rows of the second source file after the rows of the first;
- two preparations give the same bytes;
- a source string that is not UTF-8 stops preparation, and leaves the set's directory with no
  file and its parent with no temporary file;
- a DuckDB other than v1.5.4 is refused, and so is a download under `CI`.

The cost-report job runs it with the other `testdata/test_*.py` files (`pipeline.yml:581-593`). That
step's comment, "Neither file needs duckdb or parquet" (`:574-576`), changes: this file needs the
image's DuckDB CLI and pyarrow.

## S3

Each set has a private bucket, `clickbench-sf1` and `clickbench-sf10`, made with the same access
as `tpcds-sf40`. Its layout is the tpch and tpcds one: `hits.parquet` flat at the root, then
`manifest.json` = `{"hits.parquet": <bytes>}`, written last as the completion sentinel.

`scripts/upload_datasets.sh clickbench.sf1 clickbench.sf10` publishes the sets. Its map gains the
two. `BASE` names a directory that holds the sets to publish, and `AWS` the aws CLI. The script
writes `manifest.json` into each set's directory. That directory is not a corpus data directory:
`read_table` does not skip a file that is not parquet (`lib.rs:78-80`).

**The s3-datasets check** covers both buckets.
- `scripts/check_s3_datasets.py`: `BUCKET_RE` takes `clickbench`, and `BUCKETS` gains the two.
- `scripts/dataset_checks.py`: `CLICKBENCH_TABLES = ["hits"]`. `tables_for` returns it for
  `clickbench`; today it returns tpcds's tables for any bench but tpch (`:105-106`).
  `expected_rows("clickbench", "hits", sf)` is exact: 10,000,000 at sf1 and 99,997,497 at sf10.
  `expected_columns` gives the 105 names; the check holds each one present.
- A new `expected_types` gives three arrow types: `EventDate` `date32[day]`, `EventTime`
  `timestamp[us]`, `URL` `string`. A set published without preparation fails on them. The check
  reads them from the footer, as it reads the rows.

No `validate_clickbench.py` is added. The pin fixes the bytes that CI reads, and the footer check
and preparation's step 4 check the shape.

## The fetch

`scripts/env/fetch-datasets.sh` fetches a set from its bucket, never from
`datasets.clickhouse.com`. It is `fetch-sf40.sh` under a true name (see "Names"). It takes
`clickbench.sf1` and `clickbench.sf10` beside `tpch.sf40` and `tpcds.sf40`. It reads the manifest,
checks the sizes, and checks the pin.

- **The pin is required for a set.** The fetch refuses a clickbench set that has no line in
  `datasets.sha256`. Today an unpinned dataset's aggregate is printed and the fetch passes
  (`fetch-sf40.sh:137-143`); tpch and tpcds keep that, as both have a pin line.
- **`--verify`** checks the set's files in the data directory against the pin, with no S3 call. It
  refuses a missing file, a file of another aggregate and a set with no pin line.
- **Keys, endpoint and region** come from the env file, as today: `AWS_ACCESS_KEY_ID`,
  `AWS_SECRET_ACCESS_KEY`, `AWS_ENDPOINT_URL`, `AWS_REGION` (`scripts/lib/s3.sh`). `--env -` reads
  the file from stdin.
- `--data-dir testdata` puts a set where the corpus reads it. The default stays the machine's data
  directory, `PEACOCK_DATA_DIR`.
- `testdata/.gitignore` gains `/clickbench.sf*`, `/.clickbench.sf*.lock`, `/.clickbench.sf*.part`
  and `/clickbench-source/`.

Each place that fetches `clickbench.sf1` gets the env lines from:

| where | env lines from |
|---|---|
| dataset-matrix | the step's `env:`: `S3_ACCESS_KEY_ID` and `S3_SECRET_ACCESS_KEY` from secrets; endpoint `https://storage.eu-north1.nebius.cloud:443` and region `eu-north-1`, as the s3-datasets job names them |
| `gpu-tests`' `prepare` | an env file that the job writes from the same two secrets and the same endpoint and region, at `PEACOCK_ENV`, mode 600, before `prepare` |
| `bootstrap-vm.sh`, a developer VM | the VM's `~/.config/peacock/peacock.env` ("The env file") |
| a developer's own machine | the same file: `scripts/env/fetch-datasets.sh --data-dir testdata clickbench.sf1` |

## The queries

`testdata/clickbench-queries/q1.sql` … `q43.sql` hold the 43 queries. They are numbered from 1 in
the order of ClickBench's `datafusion/queries.sql` at commit
`cb6cabfacee7b6b389b8c7d82964e253c84964a6`. That file's sha256 is
`7dfe5506deaf23e885492745a1533c1337f00d6cf07e3e5793bef20195299673`. ClickBench's own pages number
the queries from 0.

`testdata/clickbench/queries-upstream.sql` holds that file as fetched. The last line of
`source.sha256` pins it.
A case in `test_prepare_clickbench.py` applies the changes below to it and compares the result
with the 43 files. So a text that leaves the pinned source without a listed change fails.

**One text for both engines.** `duckdb_result.py` runs a query file's text through `duckdb_text`
(`:376`), and `DUCKDB_SPELLING` holds one pbench entry. The clickbench files add none. With
`EventTime` a `TIMESTAMP`, four queries change.

| Q | ClickBench's text | the shared text |
|---|---|---|
| 19 | `extract(minute FROM to_timestamp_seconds("EventTime"))` | `extract(minute FROM "EventTime")` |
| 28 | `AVG(octet_length("URL"))` | `AVG(length("URL"))` |
| 29 | `AVG(octet_length("Referer"))` | `AVG(length("Referer"))` |
| 43 | `DATE_TRUNC('minute', to_timestamp_seconds("EventTime"))`, in the select list and in `GROUP BY` | `DATE_TRUNC('minute', "EventTime")` in both; `ORDER BY DATE_TRUNC('minute', M)` stays |

- DuckDB has no `to_timestamp_seconds`. DuckDB 1.5.4 refuses `octet_length(VARCHAR)`: it takes
  only `BLOB` and `BIT` (measured, 2026-12-18).
- `length` is DataFusion 45's `character_length` under an alias, and DuckDB's `length` also counts
  characters. A URL with Cyrillic letters gave 23 under `length` and 29 under `strlen` (measured in
  DuckDB). So Q28 and Q29 average characters, where ClickBench averages bytes. Both oracles read the
  same text, so the comparison holds.
- DataFusion 45's `regexp_replace` reads Q29's `\1` as the first group, as DuckDB does.
- Q37–Q42 compare the `DATE` column `EventDate` with a string such as `'2013-07-01'`. Both engines
  cast the string to a date, so these texts do not change.

**Tie-break keys.** Ten queries hold a tie on `clickbench.sf1`, and Q42 holds one on
`clickbench.sf10`. Each gains `ORDER BY` keys after ClickBench's own. They are its group keys in
select order, or `"WatchID"` for Q25, which groups nothing. `WatchID` is unique in sf1: 10,000,000
distinct values (measured). With the keys, none of the eleven holds a tie on the rows measured.

| Q | tie (rows counted from 1) | keys added after ClickBench's |
|---|---|---|
| 19 | inside, 7/8 | `"UserID", m, "SearchPhrase"` |
| 22 | inside at 8 pairs, and across the `LIMIT` | `"SearchPhrase"` |
| 23 | inside, 7/8 to 9/10 | `"SearchPhrase"` |
| 25 | inside, 4/5, 6/7, 8/9 | `"WatchID"` |
| 31 | inside, 2/3 | `"SearchEngineID", "ClientIP"` |
| 32 | every pair, and across the `LIMIT` | `"WatchID", "ClientIP"` |
| 33 | every pair, and across the `LIMIT` | `"WatchID", "ClientIP"` |
| 39 | every pair, and across both cuts | `"URL"` |
| 40 | every pair, and across both cuts | `"TraficSourceID", "SearchEngineID", "AdvEngineID", Src, Dst` |
| 41 | 7 pairs, and across both cuts | `"URLHash", "EventDate"` |
| 42 | sf10 only: every pair, and across both cuts | `"WindowClientWidth", "WindowClientHeight"` |

The measurement ran each ordered query one row wider at each cut, on DuckDB 1.5.4 (2026-12-18).
It compared every adjacent pair of rows on the `ORDER BY` keys. It ran all 43 texts over the
prepared sf1, where Q24 and Q42 hold no tie. On sf10 it ran Q37–Q43 alone, over the rows that hold
`CounterID = 62`. Those rows are the whole input of the seven queries, so their sf10 result is
complete. Only Q42 held a tie.

The other 36 queries are measured on sf10 at step 2 of "The order of the work", right after
preparation. Q24 is the likely case: it orders by `EventTime` alone, as Q25 did on sf1. A tie found
there gains keys the same way, before any golden exists.

With the keys, `build-test.md:1343` stays true: "no corpus answer compared row for row has rows
tying on its sort keys".

**All 43 shared texts run on DuckDB.** Each of the 43, with the four changes and the tie-break
keys, ran on DuckDB 1.5.4 over the prepared sf1 with no error (measured, 2026-12-18). They took
18 s in all on 8 threads. Q20 and Q42 return no row on sf1. No DataFusion 45 run was made, since
no binary was built. The corpus's CPU cells and their DataFusion oracle are that run.

**What each query meets.** The table gives one row per query. "order" is the `sort` or `no_sort`
of its oracles. "float" marks a float answer. "CPU" and "device" give the expected state of its
cells, from reading the engine.

The CPU side resolves any DataFusion 45 scalar function by name
(`cpu_backend/expr_physical.rs:144-157`). The device has `date_part`, `substr`, `abs`, `round`,
`lower`, `upper`, `concat` and `coalesce` (`cpp/src/expr.cpp:668-802`). It groups only by a bare
column (`cpp/src/operators/aggregate.cpp:481-482`, #264).

| Q | features | order | float | CPU | device |
|---|---|---|---|---|---|
| 1 | `COUNT(*)` | — | | refused, #158 | refused, #158 |
| 2 | filter on `Int16`, `COUNT` | sort | | on | on |
| 3 | `SUM`, `COUNT`, `AVG` | sort | yes | on | on |
| 4 | `AVG(UserID)` | sort | yes | on | on |
| 5–6 | `COUNT(DISTINCT)` | sort | | on | on |
| 7 | `MIN`, `MAX` of `EventDate` | — | | refused, #158 | refused, #158 |
| 8 | `GROUP BY`, `ORDER BY COUNT(*)` | no_sort | | on | on |
| 9–12 | top 10 by `COUNT(DISTINCT)`; Q10 also `AVG` | no_sort | Q10 | on | on |
| 13–17 | top 10 `GROUP BY SearchPhrase` or `UserID` | no_sort | | on | on |
| 18 | `GROUP BY`, `LIMIT 10`, no `ORDER BY` | sort | | off, #316 | off, #316 |
| 19 | top 10 by a computed key, `date_part(MINUTE)` | no_sort | | on | refused, #264 |
| 20 | point filter on `Int64` | sort | | on | on |
| 21 | `LIKE`, `COUNT` | sort | | on | on |
| 22–23 | `LIKE`, `NOT LIKE`, `MIN` of strings, top 10 | no_sort | | on | on, or #142 |
| 24 | `SELECT *`, `ORDER BY EventTime LIMIT 10` | no_sort | | on | on, or #142 |
| 25–27 | `ORDER BY EventTime` or `SearchPhrase`, `LIMIT 10` | no_sort | | on | on |
| 28 | `AVG(length)`, `HAVING` | no_sort | yes | on | refused, new scalar ticket |
| 29 | `regexp_replace` as a group key, `AVG(length)`, `HAVING` | no_sort | yes | on | refused, #264 and the new scalar ticket |
| 30 | 90 × `SUM(ResolutionWidth + k)` | sort | | on | on |
| 31–33 | top 10 `GROUP BY (…, ClientIP)`, `AVG` | no_sort | yes | on | on |
| 34–35 | top 10 `GROUP BY URL`; Q35 also a constant | no_sort | | on | on |
| 36 | `GROUP BY ClientIP - k`: computed keys | no_sort | | on | refused, #264 |
| 37–39 | `CounterID = 62`, a date range, top 10; Q39 `OFFSET 1000` | no_sort | | on | on |
| 40 | as 39, grouped by a `CASE` | no_sort | | on | refused, #264 |
| 41–42 | as 39, `IN (-1, 6)`, `OFFSET` 100 and 10000 | no_sort | | on | on |
| 43 | `date_trunc` as a group key, `ORDER BY` an expression, `OFFSET 1000` | no_sort | | on, or refused (below) | if it plans, refused, #264 and the new scalar ticket; else the plan ticket (below) |

Notes on the table:
- "order" is `no_sort` exactly when the plan at one partition ends in a sort, as the order guard in
  `test_cpu_corpus` requires. The plan golden settles it.
- Q7: DataFusion 45's `ListingOptions` collects statistics and marks a parquet column's min and max
  exact. So its `AggregateStatistics` rule answers `MIN`/`MAX` of a plain column, as it answers
  Q1's `COUNT(*)`. If Q7 plans after all, its cells are on.
- Q35: DataFusion 45's `EliminateGroupByConstant` rule, on by default, removes the constant key
  before the plan reaches the engine. The device groups by `URL` alone.
- Q29, and Q43 if it plans, fail on #264 first: the aggregate checks its keys before any
  expression is built. The scalar ticket comes next, once #264 is fixed.
- "on, or #142": at `tp1-single` a lane reads its input as one batch. Q23 reads `Title` and `URL`,
  0.86 and 0.83 GB of sf1 before compression; Q24 reads 3.73 GB. A batch over the 2 GiB budget
  (`GPU_BUDGET`) stops the run (#142). The device cycle gives the cells.

**Q43's sort key.** `ORDER BY DATE_TRUNC('minute', M)` sorts on an expression over the projection.
The planner refuses an expression as a sort key: "sort key … is an expression rather than a
column" (`planner/translator/common.rs:112-137`). DataFusion may instead give the sort a projected
column. The CLI settles which, as it plans before it runs:
`cargo run -p peacockdb -- --data-dir testdata/clickbench.sf1 --target-partitions 1 --query "$(cat
testdata/clickbench-queries/q43.sql)"`. A refusal prints "this query cannot be planned: …"
(`peacockdb/src/main.rs:51-52`). The tp1-single plan golden that `UPDATE_CANONICAL=1` writes shows
the same.
- If Q43 plans, its CPU cells are on.
- If the planner refuses it, Q43's plan cells are `na`, and its CPU and `gpu_*` cells are off. Their
  ticket is new, in `tickets/complete-coverage.md`: "the planner refuses a sort key that is an
  expression". The plan fails before any device check, so this ticket replaces #264 for Q43, as
  #158 does for Q1 and Q7. Q43's text stays ClickBench's.

**Totals.** CPU: 40 of 43 lines on, or 39 if Q43 is refused. Device: 34 of 43, before any #142
cell (modelled from the table).

## Refusals

A refusal is declared in the corpus line, in the registry row and in a ticket. The table gives
each class.

| class | queries | where | ticket |
|---|---|---|---|
| DataFusion answers the aggregate from statistics | Q1, Q7 | plan, both engines | #158 |
| a `LIMIT` with no `ORDER BY` has no oracle | Q18 | the oracle, both engines | #316 |
| the device groups only by a bare column | Q19, Q29, Q36, Q40; Q43 if it plans | device | #264 |
| the device has no `character_length`, `regexp_replace` or `date_trunc` | Q28; Q29 after #264; Q43 after #264, if it plans | device | a new ticket, in `tickets/scalars.md` |
| one batch over the device budget | from the device cycle; Q23, Q24 modelled | device | #142 |
| the planner refuses a sort key that is an expression | Q43, if the CLI shows it | plan, both engines | a new ticket, in `tickets/complete-coverage.md` |
| a CPU cell does not fit the runner's memory | from the measurement in "CI" | CPU in CI, and the `gpu_*` cell at that mode | a new ticket, in `tickets/testinfra.md`, naming each query |

The tickets that exist gain the clickbench queries in their text:
- #158's "No corpus query reaches it" (`tickets/optimizer.md:319`) becomes false: it names Q1 and
  Q7.
- #264's "Corpus queries" (`tickets/complete-coverage.md:213`) gains Q19, Q29, Q36 and Q40, and
  Q43 if it plans.
- #316 (`tickets/testinfra.md:102-110`) gains Q18, beside tpch `scan-limit`.

The new tickets follow the ticket rules of `coding-style.md`: at most 15 lines, with the query and
set named, and each number tagged. A device refusal quotes the error text, for example
"CudfAggregate: only ColumnRef group exprs supported".

## The corpus

**The lines.** `corpus_cases.inc` gains a `// --- clickbench ---` block after pbench's, one line per
query: `corpus_query!(clickbench, 1, q<N>, …)`. Its header comment states the refusals in one
paragraph, as pbench's does. The oracles:
- **DuckDB:** `duckdb(<order>, exact)` for an answer with no float. An answer with a float takes
  `approx`, a float within 1e-11 relative.
- **CPU:** `data_fusion(sort, exact)`, and `data_fusion(sort, approx)` for Q4 alone.
- **Device:** `golden(<order>, exact)`, and `golden(sort, approx_std)` for Q4 alone. A section
  over the cap takes `live_cpu`, as the grammar requires.
- **Schema validation:** `schema_validation_enabled`.

**Q4 is the one float sum that moves with its order.** It averages 10M `UserID` values near
2.5 × 10^18. Summed in `Float64`, its answer moved by up to 6.2e-13 relative between three orders:
forward, reverse and four lanes (measured in Python over sf1, 2026-12-18).

DuckDB's `AVG` equals the exact sum's average. So 1e-11 holds with a margin of 16 for DuckDB's
`approx` and the device's `approx_std`. DataFusion's `approx` at 1e-12 holds with a margin of 1.6.
The other float answers average small integers, whose `Float64` sums are exact in any order. So
`data_fusion(…, exact)` serves them from the oracle's per-process cache
(`test_support/corpus.rs:149`).

**Two lines with no `gpu_*` or `cpu_*` cell on.** Q1 and Q7 have no plan on our side. Q18 plans,
so its plan cells are on, and its CPU and device cells are off on #316. Each takes the line pbench's
`in-is-null` has (`corpus_cases.inc:322`):

```
corpus_query!(clickbench, 1, q18, none, none, duckdb_none, data_fusion(sort, exact), golden(sort, exact), schema_validation_enabled);
```

**Where the lines' parts go:**
- `test_support/mod.rs`: `CORPUS_DATASETS` gains `("clickbench", "1")`. `small_table_bytes_for`
  keeps the default for it: `hits.parquet` is far over the 5 MB threshold.
- `test_support/tests.rs`: `the_corpus_datasets_are_the_three` becomes `…_are_the_four`.
  `every_corpus_dataset_has_its_data_queries_and_goldens` (`:48-54`) holds `clickbench.sf1` present,
  so a host that runs `--lib` fetches the set first.
- `planner/tests/plan_goldens.rs`: five tests, `clickbench_tp1_single` … `clickbench_tp4_sized`.
- `testdata/cost-registry.csv`: 43 rows, `clickbench,1,q1` … `q43`, written before any golden. The
  features use the existing words only: `avg`, `count_distinct`, `limit_offset`, `string_like`,
  `top_n`.
- `testdata/duckdb_result.py`: `clickbench` in `--dataset`'s choices and in the default list.

**The payload golden is expected to stay.**
`the_payload_golden_covers_every_kind_and_call_shape_the_modes_produce` (`plan_goldens.rs:569`)
loops over `CORPUS_DATASETS`. No clickbench query is expected to carry a node kind or call shape
that the 22 payload queries lack. If that test names one, a clickbench query joins
`PAYLOAD_QUERIES`, and clickbench joins the list at `:281`. Then `recipe-payloads.txt` is rewritten
under `PEACOCK_REWRITE_RECIPE_BYTES=1`.

**A `|` or a line break in a string cell.** `duckdb_result.py`'s `cell` (`:51-70`) and the Rust
result text write a string as it is, and `split_cells` (`test_support/result_text.rs:386`) splits on
`|`. Q23's `MIN("Title")` holds a `|` in 2 of its 10 rows on sf1 (measured). So the escape is:
- The two table writers escape `\` as `\\`, `|` as `\|` and a line break as `\n`, as they write a
  table row. `cell` itself does not escape.
- `split_cells` reads the escape and returns the value unescaped.
- The three fingerprint paths hash unescaped values: `duckdb_result.py`'s `fingerprint` (`:138`),
  and `fingerprint_of` and `fingerprint_of_rendered` (`test_support/fingerprint.rs:60,95-100`). So
  the two writers' fingerprints stay equal byte for byte (`duckdb_result.py:80`).

No committed result golden holds a `\` or a `|` inside a cell (measured: every `*result*.txt` under
`testdata/goldens/`, 2026-12-18). So every committed golden stays byte for byte.

**The goldens** are in `testdata/goldens/clickbench.sf1/`, the 18 files pbench has (`build-test.md`,
"Golden files"):
- `duckdb-result.txt`, from `duckdb_result.py --dataset clickbench` in the build image;
- five `<mode>.plans.txt`, from `plan_goldens` with `UPDATE_CANONICAL=1`;
- five `<mode>-mini.cpu.txt`, five `.cost.txt` and `mini.result.txt`, from the cpu tier;
- `gpu-result.txt`, from the device cycle under `PCK_WRITE_GPU_RESULT=1`, brought home by
  `run-gpu.sh pull`.

They are made in the order `build-test.md` gives: the registry rows, then each golden, then
`git diff --numstat` on the registry.

**The device cycle** runs the clickbench lines on a GPU under cuDF 25.02, through `run-gpu.sh`. It
records `gpu-result.txt` and sets each `gpu_*` cell. A cell that fails is off with its class's
ticket. A failure of another cause gets a new ticket. The cycle runs about 170 cells (modelled:
34 lines × 5 modes).

**The prototype's reader learns three functions.** Each `<mode>.plans.txt` of any sf1 dataset goes
through the prototype's reader and its gates (`build-test.md`, "A plan golden answers to the
prototype too"; `scripts/exec_model/plans/goldens.py:20-22`). Its lowering has no
`character_length`, `regexp_replace` or `date_trunc` (`plans/engine_ir.py:354-357`, `:582-607`). It
gains each, as an IR expression with a pandas lowering:
- `character_length`, kind `INTEGER`: the count of characters;
- `regexp_replace` with three arguments, kind `STRING`: the first match replaced, `\1` read as the
  first group;
- `date_trunc` with a literal unit, kind `DATE`: the timestamp floored to that unit.

Each has a case in the prototype's `tests/plans/` beside the `substr` and `date_part` cases. Three
tests name the datasets and gain `clickbench.sf1`: `tests/plans/test_engine_ir.py:37`,
`tests/plans/test_engine_corpus.py:56`, and `tests/plans/test_cost_model.py:120`, whose count goes
from 15 to 20. `scripts/exec_model/tests/corpus.py` and `plans/goldens.py`'s `BENCHES` gain nothing:
the prototype runs no clickbench query.

**No statistics sidecar.** Every reader of `testdata/stats/` is in the prototype, and each names
tpch and tpcds (`test_stats_sidecar.py:75`, `run.py:179`). pbench has no sidecar either.

## The cost report and the widget

- `cost-report/src/main.rs`: `all_datasets` gains `ClickBench` (`:556-562`), and the cost-golden
  walk gains `goldens/clickbench.sf1` (`:1449`). The test labels at `:2404` gain it.
- `scripts/ticket_widget.py`: `DATASETS` and `REGISTRY_NAME` gain `ClickBench` (`:64-69`).
- **DuckDB's per-query cost** is not profiled for clickbench, as for pbench
  (`build-test.md:1436-1437`). `every_registry_query_has_a_duckdb_cost` (`:2591-2596`) excludes a
  list of labels, `pbench` and `ClickBench`, and its doc comment says so. The widget shows
  clickbench's cells with no cost ratio.
- **The PR comment** gives ClickBench a full table when `the_pr_comment_fits_under_the_body_cap`
  shows room for 43 more rows. Else ClickBench gets a one-line summary, as pbench does
  (`Markdown::tables`, `:1111-1113`). The summary line at `:1154` writes `**pbench**` literally;
  it takes the dataset's label. The test's printed margin is recorded in
  `llm-wiki/tasks/clickbench-detail.md`.
- `testdata/report.html` is regenerated in the commit that adds the registry rows.

## CI

**dataset-matrix**, both legs, gains five steps after "Generate SF-1 test data". Every Rust step
comes after them.
1. "The ClickBench sf1 pin": reads `clickbench.sf1`'s line from `scripts/env/datasets.sha256` into
   a step output, and fails with no line.
2. "Restore the ClickBench sf1 set": `actions/cache/restore` with the key `clickbench-sf1-<pin>`
   and the path `testdata/clickbench.sf1/`.
3. "Fetch the ClickBench sf1 set", on a miss: `scripts/env/fetch-datasets.sh --env - --data-dir
   testdata clickbench.sf1`, with the env lines of "The fetch" on stdin. The keys reach the script
   on stdin only, never in an argv. The step runs unless the run is a pull request from another
   repo: `github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name ==
   github.repository`. So a push, a `workflow_dispatch` and a pull request from this repo fetch,
   and each has the secrets. The s3-datasets job keeps its own condition.
4. "Save the ClickBench sf1 set", after a fetch: `actions/cache/save` under the same key. It runs
   at once, so a later failed step does not lose the set. `actions/cache` saves only in its post
   step, and only when the job succeeds (published: the action's `action.yml`).
5. "Check the ClickBench sf1 set": `fetch-datasets.sh --verify --data-dir testdata clickbench.sf1`,
   on every run.

On a pull request from another repo, the set comes only from the cache that master's runs saved. If
that cache is gone, step 5 fails and names the cause. The set adds 1.44 GB to the repo's 10 GB
cache store (published: GitHub's cache limit), which the Rust and ccache caches share.

`generate_testdata.sh` and `DATA_SETS` do not change: generation runs with no network, and the set
is fetched.

**The guard.** `cost-report/tests/test_source_formatting/ci_coverage.rs` holds the fetch and the
verify lines, as it holds `generate_pbench.sh --check` (`:217-265`). A commented-out line fails it.

**Time.** The baselines are from green runs before clickbench (measured: job and step times from
the GitHub API, 2026-12-18):
- dataset-matrix's 25.02 leg, 21.2 min, of which "Run Rust tests" is 317 s; run 50365440276,
  2026-12-18, on master `135cbe82` and one script commit;
- dataset-matrix's 25.10 leg, 26.7 min, of which "Run Rust tests" is 431 s; the same run.

A leg's total is not the bar, as it moves with the image pull and a cold build. The 25.10 leg took
45.8 min in master run 48890038956 (2026-12-11), and "Run Rust tests" only 444 s of it (measured).
So the bar covers the steps clickbench changes. In each leg, "Run Rust tests" and the five new
steps together take at most the baseline's "Run Rust tests" plus 10 min. That is 917 s for the
25.02 leg and 1031 s for the 25.10 leg. The leg totals are recorded beside it.

gpu-tests' step "Run the L40S list" is not the device bar either. Two green runs of it took
27.5 min (run 49478318770, 2026-12-15) and 46.9 min (run 50267495362, 2026-12-18). The test log
holds no time per case, only one "finished in" line per test binary (`docker/run-tests.sh:49-57`).
So the device bar is a run of the list filtered to clickbench: `PCK_TEST_FILTER=clickbench
run-gpu.sh … run list`. Its `test_gpu_corpus` "finished in" line is at most 10 min.

The table gives a model of what clickbench adds.

| step | adds | model |
|---|---|---|
| the cache or the fetch | under 1 min | 1.44 GB from the cache or from S3, and one sha256 |
| plan goldens | seconds | 43 queries planned at 5 modes; planning reads the footer only |
| the cpu corpus | 3–8 min | 200 cells at 1–5 s of one core, on 4 cores; the heavy cells apart |
| the L40S list | 3–9 min | about 170 cells at 1–3 s, mostly the load of 10M rows |

The heavy cpu cells are modelled apart. Q16, Q17 and Q32–Q35 group up to 10M keys, Q29 runs a regex
over every `Referer`, and Q24 reads 105 columns. Each is modelled at up to 15 s a cell, 30 cells.

The first green run measures both legs' steps, and the filtered run measures the device side. The
times go into `llm-wiki/tasks/clickbench-detail.md` beside the baselines.

**CPU memory.** `run_cpu` runs a cell with no memory budget (`test_support/corpus.rs:75`), so a cell
too large for the runner kills the test process. The runner has 16 GB and 4 cores (published:
GitHub's standard Linux runner for a public repo). `test_cpu_corpus` runs four cases at once, and in
name order, so Q24's five modes run side by side. Q24 at `tp1-single` holds all 105 columns of its
lane as one batch, 3.73 GB before compression on sf1.

The peak RSS of each clickbench query's cpu cells is measured under a 14 GB limit and four test
threads. The limit leaves 2 GB of the runner's 16 GB to the Docker daemon and the runner's own
processes. A container with `--memory 14g` gives it. The peaks go into the detail file. A cell that
does not fit is off on the runner-memory ticket of "Refusals", which names each such query and mode.

`every_device_cell_has_a_cpu_cell_at_the_same_mode` (`test_cpu_corpus.rs:174`) fails on a `gpu_*`
cell whose cpu cell is off. So it requires the `gpu_*` cell at that mode off, on the same ticket.
The benchmark list follows the registry's `gpu_*` cells, so the sf10 case at that mode goes too. It
goes although the sf10 run's host has no 14 GB limit. The counts of "Tests" follow.

The runner's free disk is measured with `df -h` after the fetch. A job stops below 16 GB free
(`build-test.md`, "The runner's disk").

**gpu-tests** (`run-gpu.sh … prepare --no-bench-sets`, then `ship` and `run list`):
- The job writes the env file of "The fetch" before `prepare`.
- `prepare` fetches `clickbench.sf1` into the machine's data directory, with or without
  `--no-bench-sets`. The fetch is once per VM and per pin; later runs keep the file.
- `ship` links the set into the tree's `testdata/` as a required link, as it links the generated
  sets (`vm_ship_ready`).
- The L40S list then runs the clickbench `gpu_*` cells.

**bootstrap-vm.sh** fetches `clickbench.sf1` and links it into the clone's `testdata/`, as it links
the generated sets. `build-test-shadgpu.sh` ships `testdata/clickbench-queries` (`:278-281`), and
its host fetches the set with `fetch-datasets.sh`.

**s3-datasets** has no workflow change. The script covers the two buckets.

## The benchmark

The benchmark times `clickbench.sf10` on a GPU and DuckDB on a CPU, by hand, as for the sf40
datasets. Its first run is part of this change.

**One list of benchmark sets.** Five places hold the benchmark sf as the value `"40"`, and two more
read it through `declared_sf`. All of them read one list in `test_support/mod.rs` instead, beside
`CORPUS_DATASETS`: `BENCHMARK_SETS = [("tpch", "40"), ("tpcds", "40"), ("clickbench", "10")]`.

| place | today | with the list |
|---|---|---|
| `tests/test_corpus_goldens/benchmark.rs:292-293,388` | `BENCHMARK_DATASETS` and `BENCHMARK_SF = "40"` | the list; `case_list_text` writes each set's sf |
| `test_support/corpus_golden.rs:376-381` `declared_sf` | maps `"40"` to `"1"` | `declared_sf(dataset, sf)` maps a set's benchmark sf to its corpus sf |
| `test_support/corpus_golden.rs:333-336` | the gpu-result writer keeps rows at `declared_sf` | the same, through the new `declared_sf` |
| `test_support/corpus_benchmark.rs:219-232` `answer_order` | finds the sf1 row through `declared_sf` | the same |
| `test_support/device_cases.rs:137` | `const SF = "40"` for every row | the sf of the row's dataset |
| `test_support/duckdb_oracle.rs:561-563` | `const SF = "40"` | the case row's sf |
| `tests/test_corpus_goldens/benchmark_lists.rs:369,379` | keeps lines at `"40"`, reads `<ds>.sf40/` | the set's sf |

`corpus_golden/tests.rs:285` pins `declared_sf` and takes the new map. `CASE_LIST_HEADER` names
tpch, tpcds and clickbench. Four new cases hold the new reads:
- the gpu-result writer keeps a clickbench sf10 section;
- `answer_order` finds the sf1 row of an sf10 case;
- `device_lines` writes a clickbench row at sf 10;
- `declared_sf` maps clickbench 10 and tpch 40 to 1.

**The case list.** `the_benchmark_cases_follow_the_registry` with `UPDATE_CANONICAL=1` writes the
clickbench block of `corpus_benchmark_cases.inc`. Each registry row with a `gpu_*` cell on gives
`corpus_query_benchmark!(clickbench, 10, q<N>, <modes>)`. The list goes from 650 cases to about 820
(modelled: 34 queries × 5 modes).

**The answers.** `bench_answer_verdict` reads `goldens/<dataset>.sf<sf>/` for the case row's sf.
`every_bench_device_answer_meets_duckdb` then holds the clickbench rows of the device's `cases.csv`
to DuckDB's sf10 answers.

**The first sf10 run** times the clickbench cases at `tp1_single` and `tp4_sized`, the two modes
the committed H100 tree has. DuckDB's sf10 answers are its oracle. Its results go to the tree that
`BENCH_ANSWER_DEVICE` names, `testdata/benchmark-results/h100-80gb-hbm3/clickbench.sf10/`. The case
list and the answer check read only that tree (`benchmark_lists.rs:335-336`,
`test_cpu_corpus.rs:801`), so the run needs an H100 80GB HBM3. The GPU host is started only by
hand, for this run, and is stopped after it.
1. `run-gpu.sh`: `BENCH_SETS` gains `clickbench.sf10`, so `prepare` fetches it, and `ship` links
   it as optional. `run bench` runs the clickbench cases at the two modes with
   `PCK_WRITE_GPU_RESULT=1`. `pull` brings home the sections and
   `goldens/clickbench.sf10/gpu-result.txt`.
2. `device_lines` writes the clickbench rows of the device tree's `cases.csv`.
3. On a CPU: `benchmarks/duckdb_minimal.sh --dataset clickbench --sf 10 --cases <that cases.csv>
   --answers … --results …`. `--dataset` takes `clickbench`: the bucket `clickbench-sf10`, and its
   one table read from the parquet, as for tpcds. The results go to DuckDB's tree, under
   `clickbench.sf10/duckdb.tsv`. `benchmarks/tests/test_duckdb_minimal.py` (`:193`) holds the new
   choice.
4. The tie measurement of "The queries" runs on DuckDB's sf10 answers. It finds no tie, as step 2
   of "The order of the work" already added every key. A tie here stops the run's commit.
5. `duckdb_result.py --dataset clickbench --sf 10 --answers …` writes
   `goldens/clickbench.sf10/duckdb-result.txt`.
6. `the_benchmark_report_matches_the_trees` with `UPDATE_CANONICAL=1` rewrites
   `testdata/benchmark-report.html` and `testdata/benchmarks.csv`. The report groups by
   `(dataset, sf)`, so `clickbench sf10` gets its own tables.

The run's cost is modelled from the sf40 runs:
- the fetch, about 4 min: 14.3 GB at the sf40 fetch's rate, about 56 GB in 12 min;
- the GPU run, 40–75 min. The sf40 `tp1_single` run took 65 min for 130 cases, mostly process and
  load time, so about 30 s a case. 68 cases with a larger load give the range;
- the DuckDB side, 15–30 min. Its tpcds pass took 9 min.

Q33 groups about 100 million keys on sf10 (modelled: `WatchID` is unique on sf1). Q16 and Q17 group
about 17 million `UserID` values or more (modelled from ClickBench's published row count and
`UserID`'s spread). They are the device's memory risks. A case that fails is recorded as failed,
with its reason. The device's `cases.csv` marks it `skipped` or `wrong`, with its ticket.

Sirius keeps tpch and tpcds at sf40: `docker/sirius-bench.py`, `bench-sirius.sh` and
`run-sirius.sh` do not gain clickbench. So do `scripts/calibration/batching_report.py` and the fused
prototype.

## Names

`coding-style.md:120` holds that an inaccurate name is worse than a vague one. Each name below
becomes false when it serves sf1 and sf10 sets, so it changes.

| today | becomes |
|---|---|
| `scripts/env/fetch-sf40.sh` | `scripts/env/fetch-datasets.sh` |
| `scripts/env/sf40.sha256` | `scripts/env/datasets.sha256` |
| `scripts/env/tests/test_fetch_sf40.py` | `scripts/env/tests/test_fetch_datasets.py` |
| `run-gpu.sh`'s `SF40_SETS`, `prepare --no-sf40` | `BENCH_SETS`, `prepare --no-bench-sets` |
| `sf40_answer_verdict`, `duckdb_oracle::sf40_verdict`, `Sf40Answer` | `bench_answer_verdict`, `bench_verdict`, `BenchAnswer` |
| `every_sf40_device_answer_meets_duckdb`, `SF40_DEVICE` | `every_bench_device_answer_meets_duckdb`, `BENCH_ANSWER_DEVICE` |

Each reader of an old name changes with it (found with `git grep` on the base):
- `run-gpu.sh`'s `KIT`, `run-gpu-vm.sh:230` and `run-sirius-vm.sh:17`;
- `pipeline.yml`'s gpu-tests line and its comment;
- `scripts/env/tests/gpu_host.py:5,39,500`, `test_run_gpu.py`, `test_run_gpu_records.py`,
  `test_run_gpu_runs.py`, `test_run_gpu_vm.py` and `test_run_sirius.py:136-139`;
- `test_support/mod.rs:784-801` and `tests/test_cpu_corpus.rs`, `tests/test_cpu_corpus/sirius.rs`;
- `llm-wiki/build-test.md`, `llm-wiki/prompts.md:386` and `llm-wiki/tickets/testinfra.md:74`.

**The boundary with Sirius.** Sirius runs only at sf40, so its own names stay true and keep `sf40`:
`run-sirius.sh`'s `SF40_SETS` and `sf40_sirius_verdict`. Sirius reads the renamed shared items.
`sf40_sirius_verdict` calls `bench_verdict(dataset, "40", query, BenchAnswer::Sirius)`, since
`bench_verdict` takes the sf. `sirius.rs` reads `BENCH_ANSWER_DEVICE`. `run-sirius-vm.sh` refuses a
VM prepared with `--no-bench-sets`, as it refuses `--no-sf40` today.

## Every dataset list

Each place in the repo that names the datasets, and its change.

| place | today | change |
|---|---|---|
| `testdata/generate_testdata.sh`, `scripts/lib/data-inputs.sh:9` | the generated sets | none: clickbench is fetched |
| `testdata/.gitignore` | `/tpch.sf*`, `/tpcds.sf*` | four clickbench lines |
| `scripts/upload_datasets.sh:25-34` | four datasets | two sets |
| `scripts/check_s3_datasets.py:43-44`, `scripts/dataset_checks.py:32-106` | tpch, tpcds | clickbench's table, rows, columns, types |
| `scripts/env/fetch-datasets.sh`, `datasets.sha256` | two datasets | two sets, two pins |
| `scripts/env/run-gpu.sh:158` | two datasets | `clickbench.sf10`; `clickbench.sf1` always |
| `scripts/env/bootstrap-vm.sh`, `scripts/build-test-shadgpu.sh:278-281` | the sf1 datasets | `clickbench.sf1` |
| `scripts/env/tests/test_bootstrap.py:380-440`, `test_run_gpu.py:150,394,406` | the sf1 dataset lists | `clickbench.sf1` |
| `pipeline.yml:249-253` validators | tpch, tpcds | none |
| `testdata/gen_stats.py`, `test_stats_sidecar.py` | tpch, tpcds | none |
| `corpus_cases.inc` | 205 lines | 43 more |
| `test_support/mod.rs:211`, `test_support/tests.rs:36-42` | three datasets | four |
| `planner/tests/plan_goldens.rs` | five tests a dataset | five for clickbench |
| `testdata/cost-registry.csv` | 225 rows | 43 more |
| `testdata/duckdb_result.py:436,458` | three choices | four |
| `testdata/gen_duckdb_cost.sh:156-167` | tpch, tpcds | none |
| `cost-report/src/main.rs:556-562,1154,1449,2404,2591-2596` | three datasets | four; the cost exclusion a list |
| `scripts/ticket_widget.py:64-69` | three | four |
| the prototype's three gate tests | three directories | four |
| `scripts/exec_model/plans/goldens.py:14`, `exec_model/tests/corpus.py` | tpch, tpcds (and pbench) | none |
| the benchmark's sf readers ("The benchmark") | `"40"` | `BENCHMARK_SETS` |
| `benchmarks/duckdb_minimal.sh:35,117-119` | tpch, tpcds | clickbench |
| Sirius's scripts, `batching_report.py:23` | tpch, tpcds | none |

## Tests

New and changed cases. Each count is modelled from the table of "The queries", with Q43 planned, no
#142 cell and no cell off for runner memory.

| group | where | cases |
|---|---|---|
| cpu cells | `test_cpu_corpus` | 200: 40 lines × 5 modes |
| DuckDB, one per line | `test_cpu_corpus` | 43 |
| DuckDB, one per `gpu_*` cell | `test_cpu_corpus` | 170 |
| the order tier, one per line with a `gpu_*` cell | `test_cpu_corpus` | 34 |
| `gpu_*` cells | `test_gpu_corpus` | 170 |
| plan goldens | `--lib`, `plan_goldens.rs` | 5 |
| the benchmark sf readers | `--lib`, `test_support` | 4 |
| the benchmark list | `peacock_gpu_benchmarks` | 170 |
| preparation and the query texts | `testdata/test_prepare_clickbench.py` | 9: the 7 of "Preparation", the texts against the pin, all 43 texts on DuckDB over the test's file |
| the S3 expectations | `testdata/test_prepare_clickbench.py` | 2: `tables_for("clickbench")`; `expected_types` equals what preparation writes |
| the result escape | `testdata/test_duckdb_result.py`, `test_support/result_text.rs`'s tests | 4 a side: `\|`, `\` and a line break round-trip; a fingerprint of an escaped cell equals the other writer's |
| the fetch | `scripts/env/tests/test_fetch_datasets.py` | 5: an unpinned set refused; `--verify` refuses a missing file, another aggregate and a set with no pin line; an unknown set refused |
| the prototype's three functions | `scripts/exec_model/tests/plans/` | 3 |
| the CI guard | `ci_coverage.rs` | 2: the lines are there; a commented-out line is refused |

So `test_cpu_corpus` goes from 2455 to about 2902, or 2897 with Q43 refused. A cell off for
runner memory takes away four cases at its mode. They are its cpu case, the DuckDB case of its
`gpu_*` cell, its `test_gpu_corpus` case and its sf10 benchmark case. `test_gpu_corpus` goes
up by about 170: 1009 to 1179 in its block header (`build-test.md:1067`) and 1008 to 1178 in its
row (`:1071`). `peacock_gpu_benchmarks` goes from 659 to about 829. `test_corpus_goldens` and
`test_cost_model` loop over `CORPUS_DATASETS`; a count changes only where a loop makes a case per
dataset.

`llm-wiki/build-test.md` takes the measured counts: the grand total, the block headers, and the rows
"Corpus, cpu", "Corpus, device" and "Plan goldens".

## Scope

- New: `testdata/prepare_clickbench.sh`, `testdata/clickbench/prepare.sql`,
  `testdata/clickbench/source.sha256`, `testdata/clickbench/queries-upstream.sql`,
  `testdata/test_prepare_clickbench.py`, `testdata/clickbench-queries/q1.sql` … `q43.sql`,
  `testdata/goldens/clickbench.sf1/` (18 files), `llm-wiki/tasks/clickbench-detail.md`.
- Data and lists: `testdata/.gitignore`, `testdata/cost-registry.csv`, `testdata/report.html`,
  `testdata/duckdb_result.py`, `testdata/test_duckdb_result.py`.
- S3: `scripts/upload_datasets.sh`, `scripts/check_s3_datasets.py`, `scripts/dataset_checks.py`.
- The fetch: `scripts/env/fetch-datasets.sh`, `scripts/env/datasets.sha256`,
  `scripts/env/run-gpu.sh`, `scripts/env/bootstrap-vm.sh`, `scripts/build-test-shadgpu.sh`,
  `scripts/env/run-gpu-vm.sh`, `scripts/env/run-sirius-vm.sh`, and in `scripts/env/tests/`:
  `test_fetch_datasets.py`, `gpu_host.py`, `test_run_gpu.py`, `test_run_gpu_records.py`,
  `test_run_gpu_runs.py`, `test_run_gpu_vm.py`, `test_run_sirius.py`, `test_bootstrap.py`.
- CI: `.github/workflows/pipeline.yml` (dataset-matrix's five steps, gpu-tests' env file and
  flag, the cost-report step's comment); `cost-report/tests/test_source_formatting/ci_coverage.rs`.
- Corpus: `peacockdb-core/tests/common/corpus_cases.inc`; in `peacockdb-core/src/test_support/`,
  `mod.rs`, `tests.rs` and `result_text.rs`; `peacockdb-core/src/planner/tests/plan_goldens.rs`.
- Benchmark: `test_support/corpus_golden.rs` and its tests, `corpus_benchmark.rs`,
  `device_cases.rs`, `duckdb_oracle.rs`; `peacockdb-core/tests/test_corpus_goldens/benchmark.rs`,
  `benchmark_lists.rs`; `peacockdb-core/tests/test_cpu_corpus.rs` and `test_cpu_corpus/sirius.rs`
  (the renames);
  `peacockdb-core/tests/common/corpus_benchmark_cases.inc`; `benchmarks/duckdb_minimal.sh` and
  `benchmarks/tests/test_duckdb_minimal.py`.
- The first sf10 run: `testdata/benchmark-results/`, `testdata/goldens/clickbench.sf10/`,
  `testdata/benchmarks.csv`, `testdata/benchmark-report.html`.
- Report: `cost-report/src/main.rs`, `scripts/ticket_widget.py`.
- Prototype: `scripts/exec_model/plans/engine_ir.py` and the operators it lowers to; the three gate
  tests and the three new cases.
- Tickets: #158, #264 and #316 in their files; the new tickets of "Refusals"; `llm-wiki/tickets.md`;
  the old names in `llm-wiki/tickets/testinfra.md:74` and `llm-wiki/prompts.md:386`.
- `llm-wiki/build-test.md`: the counts; two rows in "Datasets" and its notes, with the fetch command
  for `clickbench.sf1`; the renamed names. These of its sentences become false and change:
  - `:45-48`, 205 lines and the one `duckdb_none` line;
  - `:68-73`, the oracle tallies;
  - `:1393`, the S3 checks keyed on tpch and tpcds;
  - `:1433` and `:1440`, the golden directories;
  - `:1466`, tpch and tpcds rows timed at sf40.
- Component API: none. No facade item, trait signature, ABI symbol or wire field changes.

## Constraints

- The engine does not change. Outside `test_support/` and `planner/tests/`, no file under
  `peacockdb-core/src/` is in the diff, and nothing under `cpp/`, `peacockdb-ffi/` or
  `flatbuffers/`.
- Every tpch, tpcds and pbench golden, registry row, answer and benchmark file stays byte for byte.
- No CI step and no VM reads `datasets.clickhouse.com`. Only preparation reads it, by hand.
- The buckets are private. CI reads them with the repo's S3 secrets, or reads the cache.
- One query text serves DuckDB, DataFusion and the engine. `DUCKDB_SPELLING` gains no entry.
- A refusal is declared, not worked around. A query text changes only for `EventTime`'s type and
  for a tie.
- A set's directory holds `hits.parquet` alone, and while the fetch runs, its `hits.parquet.part`.
  It never holds a partial `.parquet` file.
- The GPU host of the first sf10 run is started only by hand, and is stopped after the run.

## Verification bar

- Preparation made both sets, and `--check` gave each pin again. The s3-datasets job's lines for
  `clickbench-sf1` and `clickbench-sf10` say checked, not skipped.
- `test_prepare_clickbench.py`, the fetch tests and the prototype's tests are green.
- DuckDB's answer to each `no_sort` line holds no tie, read one row past each cut, on sf1 and sf10.
  The sf10 measurement is recorded in the detail file before the first sf1 golden.
- The pipeline's CPU jobs and `gpu-tests` are green on the final commit. The detail file records
  both dataset-matrix legs beside the baselines of "Time". In the 25.02 leg, "Run Rust tests" and
  the five new steps take at most 917 s; in the 25.10 leg, at most 1031 s.
- The L40S list filtered to clickbench gives a `test_gpu_corpus` "finished in" line of at most
  10 min, recorded in the detail file.
- The detail file records each clickbench query's peak RSS under the 14 GB limit. Every cell over
  it is off on its ticket, with the `gpu_*` cell and the sf10 benchmark case at that mode.
- The device cycle ran every clickbench line. Each `gpu_*` cell is on, or off with its class's
  ticket.
- The CLI's output for Q43 is in the detail file, and Q43's cells follow it.
- Every off cell names a ticket, and each new ticket exists.
- The first sf10 run is committed: the device's and DuckDB's trees, `goldens/clickbench.sf10/`, and
  the regenerated report. `every_bench_device_answer_meets_duckdb` and
  `the_benchmark_report_matches_the_trees` are green on them.

## Glossary

- **cell**, **on**: see "Words".
- **cut**, **tie**: see "Words" and "Tie-break keys" in "The queries".
- **device cycle**: see "Words".
- **measured**, **modelled**, **published**: see the opening.
- **pin**: see "Words" and "The fetch".
- **preparation**: see "Words" and "Preparation".
- **refusal**, **refusal class**: see "Words" and "Refusals".
- **set**, **dataset**, **sf**: see "Words" and "The sets".
- **source files**: see "Words".

## Signoff

The task is solved under its constraints. The engine does not change, and every refused query names
its ticket. The pipeline is green with `gpu-tests`. `clickbench-detail.md` has each departure in
"Departures from the spec". The main ones:
- The report has no DuckDB time for clickbench sf10, because no 128-core CPU host exists (#329).
- The CPU memory was measured under 11 GB, not 14 GB. CI's 16 GB runner holds the result.
- The answer check covers every recorded mode, past what the spec asks. The sf40 `tp4_sized` answers
  of tpch and tpcds are not recorded, so the check leaves them out.
- The cause of the slow loads at `tp4_sized` is open (#330).
