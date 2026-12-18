# prototype-widths — detail

## Routing

- Worktree `/build/peacock/tmp/q-prototype-widths`, branch `ENS-prototype-widths` from
  `ENS-df-guards` (`0c43b5b1`, not yet on master).
- CPU only, all local. Python: venv `/build/peacock/venv-exec-model-313` (Python 3.13, pandas
  3.0.6, pyarrow 25.0.1; other pandas versions give other string bytes). The sf1 datasets are
  linked in from the main clone's `testdata/{tpch,tpcds}.sf1`.
- The machine has 12 cores and 14 GiB: tpcds at `--jobs 1` (a worker takes up to 8 GB), tpch at
  `--jobs 2`. A whole run is several hours: run it in the background with a monitor.
- Temporary files under `/build/peacock/tmp/`; `/build` is tight on disk, check `df -h /build`.

## Run log

- The engine's hash: comet's crate source is under `/build/peacock/cargo-home/registry/src/`
  (`datafusion-comet-spark-expr-0.6.0/src/hash_funcs/murmur3.rs`), not the default cargo home.
  The vectors in `test_murmur3.py` beyond comet's published ones came from a verbatim copy of its
  function built with rustc in a scratch directory, with the engine's three departures applied by
  hand.
- Probe before the run, tpch q1 and q3 at `tp4-sized`: every node equal less overhead and every
  lane equal, but `GpuUnload` priced at 0 bytes — its line declares no schema. Priced under its
  input's schema since (`engine_run._engine_sizes`, `reference.output_schema`).
- First tpch run: tpch q2 failed its answer against DuckDB. A TPC-H comment can begin with a space
  (`' even theodolites…'`) and the table reader stripped both sides of every cell; the rendering
  pads on the right only. Now `rstrip`, and ours lose their trailing spaces too
  (`test_duckdb_answers`'s `" c "` row). Restarted; resume kept the 10 sections made before.
- tpch: `run.py --reference --stage written --bench tpch --jobs 2`, 230 runs + 10 kept, 2543 s,
  0 failed; q9 at `tp4-rowgroup` 1269 s alone. Every node of all 240 sections equal to the
  engine's less overhead, every lane equal, and every raw total equal byte for byte (overhead
  included): x = 0 for tpch. tpch q1 at `tp4-sized` prices to 1,453,290,539, the engine's
  `-mini.cost.txt` figure. The partial aggregates the spec expected to differ at the row-group and
  sized modes do not: the prototype's aggregate-batches already emits per batch as the engine's.
- Five new test files called `main(globals())` without `raise SystemExit(...)`: a failure exited
  0, which CI would have read as green. Caught when `test_reference_cost.py` printed `1 failed`
  with rc 0; fixed in all five.
- The code digest in `inputs.txt` differs between sections made before and after a code edit
  during the run (a docstring); it is recorded, not an input, so resume and the stale test ignore
  it, as the spec has it.
- tpcds q75 at `tp4-single`: two scatters lane rows apart from the engine over equal inputs. Their
  key `sales_amt` is `Decimal128(31,15)` (cents less a return amount cast to scale 15). The
  encoding rebuilt the unscaled value as `rint(v·10^15)` in int64, which overflows above 9223
  and carries the float's noise. 15 significant digits was not enough either: the values are cents
  summed in float, 380.6399999999994 for 380.64, noise up to 1.4e-14 relative. Now the decimal of
  fewest places within 1e-12 of the float, relative, in 128 bits (`murmur3._decimal_words`);
  captured from the run, both scatters' lane counts then equal the engine's exactly. The cost: a
  decimal key with 13 or more true significant digits is past telling from noise; no corpus key
  has one. The tpcds run was restarted twice for it, and every query with a decimal scatter key
  (tpch q2 q10 q15 q18, tpcds q24 q37 q75 q82) is made again with `--query` after it.
- Cheap tier on the final code: 55 files, 621 tests, 0 failed (three more in `test_reference.py`,
  one more each in `test_reference_cost.py` and `test_join_capability.py`).
  `test_run_corpus.py`: 1 passed, 21 s.
- Final regeneration, every query forced with `--query`, on code digest `bf8cabee1ed1c09c`:
  tpch `--jobs 2`, 240 sections, 2545 s wall, 0 failed; tpcds `--jobs 1`, 410 sections, 7486 s
  wall, 0 failed. Every `.cpu.txt`, `.costs.txt` and `differences.txt` is byte for byte the one
  it replaced; `inputs.txt` differs only in `code=`, now one digest on all 650 sections. x = 0 on
  both benches, no `failed:` section (answers 650 of 650), both `differences.txt` header-only.
- On the regenerated stage: `test_reference_cost.py` 3 passed, 135 s; `test_reference.py` 11
  passed; `test_reference_corpus.py` 3 passed, 57 s.
- `merged` moved to `plans/goldens.py` and the inputs' rule under `WHOLE` after the regeneration:
  the code digest is now `e32c421158d69eed`, the committed sections keep `bf8cabee1ed1c09c`. The
  digest is not an input, so nothing is made again; `test_reference_corpus.py` 3 passed, 57 s.
- The committed sections were made at code digest `bf8cabee1ed1c09c`. The steps since changed only
  the writer (`goldens.merged`, the `inputs.txt` filter, a `WHOLE` run rewriting every selected
  file before its runs), not what a section holds.
- The statistics digest reads the counts alone: each table's rows, each column's `ndv` and
  `avg_bytes`, each composite's columns and `ndv`; not `statistics_sha256` nor any `method`. The
  `statistics=` field of both `inputs.txt` was rewritten to it (tpch `046a396d8d7d8b8d`, tpcds
  `c34a477449f11f56`); no section's content reads the digest, so none was made again.
- The stage a section is made over is an input: where `STAGES[stage]` names one, `inputs()` adds
  the digest of that stage's `<mode>.cpu.txt` section for the query (`-` while it has none), and
  the stale check walks every stage.
- On code digest `30c15dfc07c447ad`: cheap tier 55 files, 623 tests, 0 failed. Dataset tier:
  `test_stats_sidecar.py` 4 passed, 17 s, with `DUCKDB=/build/peacock/duckdb-1.5.4/duckdb` (with
  no `duckdb` on the PATH it stops at `FileNotFoundError`); `test_cardinality_corpus.py` 3 passed,
  3 s; `test_ordered_corpus.py` 2 passed, 79 s; `test_run_corpus.py` 1 passed, 17 s;
  `test_reference_corpus.py` 3 passed, 57 s. The cost-report job's checks in the build image:
  `cargo test -p cost-report --bin cost-report` 49 passed, `--test test_source_formatting` 61
  passed; `cost_report.py` renders the committed `cost_report.html` byte for byte.
