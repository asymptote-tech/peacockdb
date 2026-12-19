
# Infrastructure tickets

Tests, CI, hosts, testdata etc

## Contents

- [#178 (shared shad-gpu pool) the GPU host is shared, and a pool that cannot be built is a neighbour's fault](#t178)
- [#176 (CI coverage one-way) the CI coverage guard checks one direction only](#t176)
- [#306 (no_sort ties by position) a `no_sort` comparison pairs rows by position, so tied rows in another order fail](#t306)
- [#309 (no en_US in build image) the build image has no en_US.UTF-8 locale and no name for a foreign uid, so five script test files cannot run in it](#t309)
- [#310 (nebius-gpu fills with images) `gpu-tests` keeps every image and sf1 set it pulls, so nebius-gpu's disk runs out](#t310)
- [#316 (LIMIT without ORDER BY) a `LIMIT` with no `ORDER BY` is checked against DuckDB's own rows, so another engine's right rows fail](#t316)
- [#312 (start waits out a refusal) `nebius.sh start` waits its full 900 s after the API has already refused the start](#t312)
- [#314 (bootstrap skips the clone) `bootstrap-vm.sh` never updates an existing clone, so a pin or script bumped in git reaches a VM only by hand](#t314)
- [#315 (no free-space check) neither `bootstrap-vm.sh` nor `build-test.sh` checks free space first, so a small disk fails mid-build](#t315)
- [#328 (cpu cell over runner RAM) a cpu corpus cell can need more memory than a CI runner has](#t328)

<a id="t178"></a>
### #178 (shared shad-gpu pool) the GPU host is shared, and a pool that cannot be built is a neighbour's fault
Each gtest main reserves a fixed byte budget (`kPoolBytes` beside its `main()`, listed in
`build-test.md`). The GPU host is nebius-gpu now (`build-test.md`, "Nebius host"). Our CI runs
queue on the `nebius-gpu` concurrency group. The other chains and the developers share the VM
and do not queue, and neither does work outside this repo. So a neighbour holding part of the
card still fails us. **Tentatively closed**: it cannot
be proven closed from here.

The pool line says whose failure it is. `[rmm] pool of N GiB could not be built with M GiB free`
at the top of the log is a neighbour: date a line below naming the run and the binary, re-run the
job once, and do not debug it. A pool that *was* built and a test that then dies with `Maximum
pool size exceeded` is ours: the budget is too small, and a re-run buys nothing.

- 2026-09-12: CI run `34659896447` on PR #144 (`d41f223a`), `peacock_tpch_tests`: `pool of 69.0
  GiB could not be built with 14.9 GiB free` at 00:08 UTC; `peacock_tpchv_tests` four binaries
  later saw 103.0 GiB free, so a stranger held ~129 GiB for those minutes. Re-run once.
- bp-benchmarks, dispatch 5: not CI — a non-CI process held 62 GiB and 90–98 % of the card
  for six hours, and `peacock_gpu_benchmarks` measured q6 at six times its committed time
  beside it. Nothing measured beside a neighbour is published; the gate ran green meanwhile.

<a id="t176"></a>
### #176 (CI coverage one-way) the CI coverage guard checks one direction only
Priority: low
`every_rust_test_target_is_named_by_ci` fails when a target exists that no workflow runs. Nothing
fails when a workflow names a target that does not exist.

That way round is not silent, but it is expensive and late: cargo errors inside the cuDF leg after
the C++ build and the dataset generation, so a typo or a step added ahead of its test file costs a
full run to discover. The case: a `--test test_cpu_end_to_end` step was added three commits
before the file, and both legs went red on it.

The converse is nearly free — `workspace_test_targets()` and the `--test` line parsing both exist,
so it is one assertion that every target pipeline.yml names is in the workspace set. The exemption
list already gets this treatment; the step lines do not.

<a id="t306"></a>
### #306 (no_sort ties by position) a `no_sort` comparison pairs rows by position, so tied rows in another order fail
`same_sequence` in `test_support/duckdb_oracle.rs` compares a `no_sort` line row by row, with no
tie rule, so two engines that order tied rows differently both fail, though each is right.

Found at sf40, H100, tp1_single (sf40-baseline). Both sides hold the same rows; only rows tied on
every `ORDER BY` key swap (rows counted from 1):

- tpcds q18 (`… LIMIT 100`): the `AAAAAAAAAACJAAAA` pair at 24/25 and the `AAAAAAAAAAHHAAAA`
  pair at 61/62, each a rollup group whose other keys are null.
- tpcds q73 (`ORDER BY cnt DESC, c_last_name`): the Hamilton pair at 16/17 (Nicholas, Harry) and
  the Jones pair at 22/23 (Cynthia, Robert). Sirius's q73 (sirius-bench) swaps the Jones pair and
  rows 51/52, two with a null `c_last_name` at cnt 5.

Both are `wrong #306` in the H100's `cases.csv`, and q73 in Sirius's `sirius.tsv`, until the oracle
accepts a permutation of tied rows. The fix needs the sort keys, which the oracle does not hold.

<a id="t309"></a>
### #309 (no en_US in build image) the build image has no en_US.UTF-8 locale and no name for a foreign uid, so five script test files cannot run in it
Two tests need a locale that sorts unlike C, and fail without one.
`test_fetch_datasets.py::test_fetch_aggregate_is_in_the_c_locales_order` proves
`fetch-datasets.sh` checks a set in C order under en_US.
`test_image.py::test_the_inputs_are_the_same_in_every_locale` proves an image's label is the same
in every locale. In the build image `locale -a` lists `C`, `C.utf8` and `POSIX`, and there are no
locale sources to build one. So the cost-report job runs both files on the runner, its `on_runner`
list.

`test_bootstrap.py` and `test_provision.py` need a user name (`id -un`), and `test_ssh_retry.py`
runs the real ssh, which refuses a uid with no name. In the image the runner's uid 1001 has none:
only uid 1000, `peacock`, does. So they run on the runner too, and any developer whose uid is not
1000 hits the same. The fix is a passwd entry made at run time for the caller's uid; it too
changes the build image's inputs.

The fix: the `locales` package and `en_US.UTF-8` generated in `docker/build.Dockerfile`, then the
files join the in-image loop and their `RUNNER_SIDE` entry in `ci_images.rs` goes. It changes the
build image's inputs, so it needs a publication of its own.

<a id="t310"></a>
### #310 (nebius-gpu fills with images) `gpu-tests` keeps every image and sf1 set it pulls, so nebius-gpu's disk runs out
`run-gpu.sh prepare` pulls a build and run image pair, about 15 GB, for each change of the image
inputs, and generates an sf1 set, about 0.8 GB, for each change of the generator's inputs. Nothing
removes the old ones. nebius-gpu's disk is 96 GB, shared by the chains and CI; about 17 GB was free
on 2026-11-08 (containers-only). #309's fix is itself such a change. After about two more,
`gpu-tests` fails at `prepare` on a full disk.

The fix: `prepare` removes the VM's peacockdb images of the same kind and version whose
`peacockdb.inputs` label is not this tree's and that no container uses, and sf1 sets older than the
one it generates; or a prune step in `gpu-tests`'s cleanup.

<a id="t316"></a>
### #316 (LIMIT without ORDER BY) a `LIMIT` with no `ORDER BY` is checked against DuckDB's own rows, so another engine's right rows fail
tpch `scan-limit` is a `LIMIT 10` with no `ORDER BY`, so any ten rows of the scan are a right
answer. Its oracle is `duckdb(sort, exact)` (`corpus_cases.inc`), and DuckDB's stored answer holds
only the ten DuckDB returned. Sirius's sf40 answer (sirius-bench, 2026-11-10) shares none of them
and is `wrong #316` in its `sirius.tsv`. peacockdb passes only because its scan returns the same ten.
clickbench sf1 Q18 is the same shape over a `GROUP BY`, so its cpu and device cells are off here.

The fix: an oracle for a bare `LIMIT` that checks the row count and that each row is in the
unlimited result, as `data_fusion_subset` does on the CPU side.
<a id="t312"></a>
### #312 (start waits out a refusal) `nebius.sh start` waits its full 900 s after the API has already refused the start
`cmd_start` sends `compute instance start --async`, then polls the state until `RUNNING` for
`START_TIMEOUT`, 900 s. When the region has no capacity, the start operation fails with
`NotEnoughResources` in about five minutes and the instance stays `STOPPED`, yet the poll runs on to
900 s before the exit 75. `gpu-tests`' 30-minute retry window so holds two attempts, not six.

The fix: keep the operation's ID from `--async` and, while polling, read the operation; a finished
operation with an error exits at once, through `classify_error`, so a capacity refusal is 75.

<a id="t314"></a>
### #314 (bootstrap skips the clone) `bootstrap-vm.sh` never updates an existing clone, so a pin or script bumped in git reaches a VM only by hand
`bootstrap-vm.sh` clones `~/peacockdb` when it is missing and otherwise leaves it as it is, yet
reads the clone's `docker/pins.env`, `scripts/lib/` and `testdata/generate_testdata.sh`.
`provision-vm.sh` pipes the caller's own `bootstrap-vm.sh`, so the two disagree once the branch
moves. On a fresh VM, after `SUPERPOWERS_VERSION` was bumped and pushed, a rerun still refused
with the old pin until the clone was pulled by hand; the refusal names `docker/pins.env`, not the
clone's copy of it.

The fix: on a clean clone on `--ref`'s branch, `git pull --ff-only` before anything reads it; a
dirty or diverged clone is refused, naming the clone, its commit and the remote's.

<a id="t315"></a>
### #315 (no free-space check) neither `bootstrap-vm.sh` nor `build-test.sh` checks free space first, so a small disk fails mid-build
A developer machine needs the build image (15.5 GB unpacked), an incremental
`target-img-<v>` (about 14 GB for the rust-only build) and sf1 (0.8 GB): about 30 GB free, more
for the C++ build. On a 48 GB VM with 27 GB free, `build-test.sh --rust-only --build` ran 15
minutes and ended in a rustc panic, `No space left on device`. CI's build-image action refuses
below 25 GB up front (`need_gb`).

The fix: `bootstrap-vm.sh` and `build-test.sh` refuse below a stated free-space floor before the
pull or the build, naming the space free, the floor and `docker system df`.

<a id="t328"></a>
### #328 (cpu cell over runner RAM) a cpu corpus cell can need more memory than a CI runner has
`run_cpu` runs a cell with no memory budget (`test_support/corpus.rs`), so a cell too large for
the runner kills the whole `test_cpu_corpus` process. The runner has 16 GB, and the test runs four
cells at once, in name order, so a query's five modes run side by side.

**Corpus queries:** clickbench sf1 Q24, `SELECT *` over the `URL LIKE '%google%'` rows, at
`tp1-single`, its cpu and device cells off here. Measured in the build image at one test thread:
`tp1-single` was killed at an 11 GB cap. `tp4-single` peaked at 8.83 GB and `tp4-sized`
at 4.82 GB, so in CI `tp1-single` runs beside at least 13.6 GB of its neighbours. The fix: a memory
budget for the cpu run, as the device has.
