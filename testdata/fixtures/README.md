# fixtures

Committed input files, each read by a test rather than written by a run, and nothing
regenerates them: they are samples of a convention, not goldens of a run.

`sectioned-cost.txt` is a two-section `.cost.txt`, the numbers a real q6 section's shape,
shortened. `cost-report` reads a total out of one section; the test side's parser reads the same
sections. `cost-report` has no dependencies on purpose, so the two readers share no code — this
file is what holds them to one convention, and both assert the same values off it so they diverge
red rather than silently.

`two-row-registry.csv` is loaded through `Registry::load` so a widget test starts on the far side of
the loader. Every other widget test builds its rows by hand, downstream of the seam where a column
`load` does not read renders as a plausible em-dash rather than as an error.

`row-range-clamp.txt` is the row-range clamp's cases, `offset length rows -> begin end`. The rule
is written twice, `RowRange::clamp` in Rust and `clamp_row_range` in C++, because the cpu backend
never crosses the ABI. Each side's test reads this file and asserts its own clamp, so a case added
here reaches both, and a drift fails the drifting side on the shared line.

`device-cases.csv` is a device case list (`testdata/benchmark-results/<device>/cases.csv`) with one
row of each kind: `ok` at two modes, `wrong` with its ticket, `skipped` with a reason holding a
comma, and a tpcds row. `parse_device_cases` in Rust and `device_cases.py` for scripts each read it
to the same literal, so a drift fails the drifting side.

`duckdb-results.tsv` is DuckDB's results file (`benchmark-results/<tree>/<ds>.sf<sf>/duckdb.tsv`,
`benchmarks/duckdb_minimal.sh --results`): the `# ` line's nine keys, the column line, an `ok` row
and a `failed` row. `parse_duckdb_results` in Rust reads it to a literal, and
`benchmarks/tests/test_duckdb_minimal.py` holds the script's output to its keys and columns. A
script that reads the format is tested against it too, so a drift fails the drifting side.

`sirius-results.tsv` is Sirius's results file (`benchmark-results/h100-80gb-hbm3/<ds>.sf<sf>/sirius.tsv`):
the `# ` line's seven keys, the column line, an `ok` row with ten runs, a `failed` row and a
`skipped` row, each with its note. `parse_sirius_results` in Rust reads it to a literal and
`write_sirius_results` writes it back byte for byte. A script that writes or reads the format is
tested against it too, so a drift fails the drifting side.

`fingerprint.parquet` is a crafted file of every flat physical type — two row groups, an all-NULL
group, a `UINT_32` past `i32::MAX`, -0.0 and 0.0 at the float and double bounds, a
FIXED_LEN_BYTE_ARRAY decimal, an INT96 and a chunk with no NULL count — and `fingerprint.txt` is the
table fingerprint's text over it, lines ending in `\n`. Both were written once by `write_fixture` in
`peacockdb-core/src/stats/tests/fingerprint.rs`, which writes them again only under
`PEACOCK_WRITE_FINGERPRINT_FIXTURE=1` (`scripts/build-test.sh --pass-env
PEACOCK_WRITE_FINGERPRINT_FIXTURE -- …`). The engine's test there and the prototype's
`test_stats.py` each make the text from the file and compare it with the committed one, so a drift
fails the drifting side. The Python half needs the build image's pyarrow (25.0.1,
`docker/venv.lock`): older Arrow (19.0.1) drops INT96 chunk statistics and reads `t96 0 3 - - -`.
