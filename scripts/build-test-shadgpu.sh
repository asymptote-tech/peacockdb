#!/bin/bash
#
# Build for the GPU host, ship, patch, and gate on it. The gate (--run) and the benchmark
# run (--run-benchmarks) share a toolchain, a target dir, a push and a patch, and must
# never share an exit code: one number cannot mean both "correctness passed" and
# "measurement completed". Hence the validation block, and two staged copies of the
# measurement binary — rust-tests/ runs its own assertions on every gate under
# --skip bench_, rust-benchmarks/ is the release build the cases are timed from. Both
# builds run here, against the cuDF toolchain lib/shadgpu-env.sh pins; every phase after
# them needs this workstation's ssh keys.
#
# USAGE
#   ./scripts/build-test-shadgpu.sh --all                # build+push+patch+run
#
# Both runs are long — the gate tens of minutes, the benchmark about an hour — hence a
# detached form for each:
#   ./scripts/build-test-shadgpu.sh --push-binaries --patch --run-benchmarks-detached
#   ./scripts/build-test-shadgpu.sh --benchmark-status    # going? finished? log tail
#   ./scripts/build-test-shadgpu.sh --pull-benchmarks     # once it reports finished
#
#   PCK_TEST_FILTER=bench_tpch_sf40_q6_tp1_single ./scripts/build-test-shadgpu.sh --run-benchmarks
#
# BENCHMARK OUTPUT
#   testdata/benchmark-results/<dataset>.sf<sf>/<mode>.benchmark.txt
# one file per (dataset, mode), holding a section per query timed at that mode. Written on
# the GPU host and copied back by --pull-benchmarks; llm-wiki/build-test.md has the format.
#
#   testdata/calibration/records.tsv
# The same run also emits calibration rows, one per cuDF call. Unconditionally rather than
# behind a flag: the rows are derived from the run that wrote the tree above, and a flag
# someone has to remember is a way for the two to silently disagree about which measurement
# they describe. Truncated at the start of every run — appending across runs would mix
# allocators and builds under one heading, which record.rs refuses anyway. Not in git:
# --pull-benchmarks publishes it to the `calibration` bucket, a file per dataset keyed by its
# sha256, and pins that sha256 in testdata/calibration/records.sha256 beside the tree.

# pipefail so a failing cargo in stage_cargo_test_binary's pipeline reports as a build
# failure, not a missing binary. The remote scripts do not inherit it: see launch_remote.
set -euo pipefail

# Toolchain pinning, CARGO_TARGET_DIR, REMOTE/REMOTE_REPO, resilient_rsync,
# stage_cargo_test_binary.
. "$(dirname "${BASH_SOURCE[0]}")/lib/shadgpu-env.sh"
# The calibration bucket, its endpoint and the pin --pull-benchmarks writes.
. "$(dirname "${BASH_SOURCE[0]}")/lib/calibration-bucket.sh"

# The glibc the binaries link against is this host's, and the host patches them to a
# prefix of the same version: 2.35 from a 22.04 box, 2.39 from a 24.04 one. Read here,
# where the binaries are built, and handed to both the patch and the run phase.
BUILD_GLIBC=$(getconf GNU_LIBC_VERSION | cut -d' ' -f2)
[ -n "$BUILD_GLIBC" ] || { echo "cannot read this host's glibc version from getconf" >&2; exit 1; }

# The device rung, built with --features gpu: the integration targets that need a device
# — the corpus, the instrument's structural test and the measurement harness, which under
# --skip bench_ runs its own assertions — and the crate's own unit tests, whose `gpu_tests`
# modules exist only under that feature. The lib binary holds every rung — a gpu build
# compiles the CPU and FFI test modules too — so the run loop hands it RUST_LIB_RUNG, a
# path filter that selects the device rung and nothing beneath it. That argument is part
# of what the binary is, not a developer's PCK_TEST_FILTER: the zero-test guard stays
# armed for it.
RUST_TESTS=(test_gpu_corpus test_node_timing peacock_gpu_benchmarks)
RUST_LIB_STAGED=peacockdb_core_gpu_lib
RUST_LIB_RUNG=gpu_tests::
RUST_TESTS_STAGING=cpp/install/rust-tests
# rung_args, the one rule for what each staged binary is run with, sent to the host
# inside the gate script below.
RUNG_ARGS_FN=$(cat "$(dirname "${BASH_SOURCE[0]}")/lib/rung-args.sh")

# The measurement target and the staging dir its release build goes to; setup-glibc.sh
# patches both directories.
BENCH_TARGET=peacock_gpu_benchmarks
BENCH_STAGING=cpp/install/rust-benchmarks
# Relative to testdata/ on both sides, so one name drives the remote export and the pull.
BENCH_RECORD_REL=calibration/records.tsv
# Every `<dataset>.sf<sf>` the case list times, each linked in from DATASETS_DIR on the host.
# Space-separated: the remote script's `for` takes it as one line.
BENCH_DATASETS=$(bench_datasets | tr '\n' ' ') \
  || die "cannot read the datasets from $BENCH_CASES (the reason is above)"

# fetch_on_host <dataset>… — fetch-datasets.sh on the host, into DATASETS_DIR. The keys are the
# host's aws CLI's, on the script's stdin. The script reads its libraries and pins from the tree.
fetch_on_host() {
  ssh "$REMOTE" "mkdir -p $REMOTE_REPO/scripts/env $REMOTE_REPO/scripts/lib"
  resilient_rsync -a scripts/env/fetch-datasets.sh scripts/env/datasets.sha256 "$REMOTE:$REMOTE_REPO/scripts/env/"
  resilient_rsync -a scripts/lib/peacock-config.sh scripts/lib/s3.sh scripts/lib/pinned.sh \
    "$REMOTE:$REMOTE_REPO/scripts/lib/"
  ssh "$REMOTE" bash -s << EOF
set -euo pipefail
key() { $REMOTE_AWS configure get "\$1"; }
printf '%s\n' "AWS_ACCESS_KEY_ID=\$(key aws_access_key_id)" "AWS_SECRET_ACCESS_KEY=\$(key aws_secret_access_key)" \
    AWS_ENDPOINT_URL=https://storage.eu-north1.nebius.cloud:443 AWS_REGION=eu-north-1 \
  | AWS=$REMOTE_AWS $REMOTE_REPO/scripts/env/fetch-datasets.sh --data-dir $DATASETS_DIR --env - $*
EOF
}

# Runner, log, exit code and run id of a detached run, per phase. Outside
# cpp/install/, which --push-binaries mirrors with --delete.
REMOTE_STATE=$REMOTE_REPO/.run-state

BUILD=0
BUILD_BENCH=0
RSYNC=0
PATCH=0
RUN=0
RUN_ATTACHED=0
RUN_DETACH=0
RUN_STATUS=0
RUN_BENCH=0
RUN_BENCH_ATTACHED=0
BENCH_DETACH=0
BENCH_STATUS=0
PULL_BENCH=0
PULL_RESULTS=0
# Both spellings of each run set RUN/RUN_BENCH; the *_ATTACHED flags exist so the
# contradiction between them is still visible after both have set it.

usage() {
  cat >&2 <<'USAGE'
Usage: build-test-shadgpu.sh [flags]

  --build                     C++ build+install, stage the rust tests
  --build-benchmarks          C++ build+install, stage the measurement target
  --push-binaries             mirror cpp/install/ to the host + goldens + registry
  --patch                     glibc-patch the shipped binaries on the host
  --run                       the correctness gate
  --run-detached              setsid on the host; poll with --run-status
  --run-status                read-only: still going / finished / log tail
  --run-benchmarks            attached measurement run
  --run-benchmarks-detached   setsid on the host; poll with --benchmark-status
  --benchmark-status          read-only: still going / finished / log tail
  --pull-benchmarks           fetch testdata/benchmark-results/ and the calibration record;
                              publish the record to S3 and pin it, a whole passing run only
  --pull-results              fetch testdata/goldens/*/gpu-result*.txt, the device's answers

  --all                       = --build --push-binaries --patch --run

Knobs read from the environment, not flags:
  PCK_TEST_FILTER=<sub>       cargo-test name filter forwarded to the rust binaries
  PCK_WRITE_GPU_RESULT=1      the device corpus tier records its answers in gpu-result.txt
                              (any other NON-EMPTY value: gpu-result-<value>.txt, a
                              non-25.02 cuDF; empty or unset records nothing). The value
                              must name the cuDF this build links against, or the cycle
                              refuses to record: the committed file is 25.02's.
  PCK_GPU_RESULT_VERSION=<v>  read, not written, and NOT a knob this script forwards: it
                              points the local `duckdb_gpu_*` cases at gpu-result-<v>.txt
                              after --pull-results. Set it to the value recorded with.

--all deliberately does not imply the benchmark phases: that is what keeps a
measurement out of the merge gate. A pull's record is published under its own sha256, so
nothing in the bucket is replaced: committing records.sha256 beside the tree keeps the run,
and `git checkout` of it drops the run.

Nsight captures are scripts/create_nsys_profile.sh, which runs against the binaries
this script pushes.

A status flag exits 0 only when the latest run of that phase finished with 0.
USAGE
  exit 1
}

[ $# -eq 0 ] && usage

while [ $# -gt 0 ]; do
  case "$1" in
    --build) BUILD=1 ;;
    --build-benchmarks) BUILD_BENCH=1 ;;
    --push-binaries) RSYNC=1 ;;
    --patch) PATCH=1 ;;
    --run) RUN=1; RUN_ATTACHED=1 ;;
    --run-detached) RUN=1; RUN_DETACH=1 ;;
    --run-status) RUN_STATUS=1 ;;
    --run-benchmarks) RUN_BENCH=1; RUN_BENCH_ATTACHED=1 ;;
    --run-benchmarks-detached) RUN_BENCH=1; BENCH_DETACH=1 ;;
    --benchmark-status) BENCH_STATUS=1 ;;
    --pull-benchmarks) PULL_BENCH=1 ;;
    --pull-results) PULL_RESULTS=1 ;;
    --all) BUILD=1; RSYNC=1; PATCH=1; RUN=1; RUN_ATTACHED=1 ;;
    *) echo "Unknown flag: $1" >&2; usage ;;
  esac
  shift
done

# --- validation: every contradiction named, none resolved by argument order ---

if [ "$RUN" -eq 1 ] && [ "$RUN_BENCH" -eq 1 ]; then
  die "a gate run with a benchmark run: one exit code cannot mean both 'correctness
     passed' and 'measurement completed'. Run them as two invocations."
fi
if [ "$RUN_ATTACHED" -eq 1 ] && [ "$RUN_DETACH" -eq 1 ]; then
  die "--run with --run-detached: pick who owns the process."
fi
if [ "$RUN_BENCH_ATTACHED" -eq 1 ] && [ "$BENCH_DETACH" -eq 1 ]; then
  die "--run-benchmarks with --run-benchmarks-detached: pick who owns the process."
fi
if [ "$PULL_BENCH" -eq 1 ] && [ "$BENCH_DETACH" -eq 1 ]; then
  # Reject rather than silently downgrade: the run has not finished, so a pull here
  # returns a partial tree that looks like a completed measurement.
  die "--pull-benchmarks with --run-benchmarks-detached: the run has not finished yet.
     Poll with --benchmark-status, then --pull-benchmarks."
fi
if [ "$PULL_RESULTS" -eq 1 ] && [ "$RUN_DETACH" -eq 1 ]; then
  # Reject rather than silently downgrade, as --pull-benchmarks does: the gate has not
  # finished, so what is on the host is the answers of the cells that ran so far — which
  # the coverage test would then read as cells that are not enabled.
  die "--pull-results with --run-detached: the run has not finished yet.
     Poll with --run-status, then --pull-results."
fi
if [ "$RUN_BENCH" -eq 1 ] && [ "$BUILD_BENCH" -eq 0 ] && [ ! -x "$BENCH_STAGING/$BENCH_TARGET" ]; then
  # Here rather than on the host: --push-binaries mirrors this directory with --delete, so
  # a measurement run from a checkout that never built one deletes the host's copy and then
  # fails for want of it, half an hour and one deploy later.
  die "--run-benchmarks, but $BENCH_STAGING/$BENCH_TARGET is not staged here.
     Build it first: $0 --build-benchmarks"
fi

# --- build --------------------------------------------------------------------
# The C++ half is not optional for either target: the staged binary resolves
# libpeacock_gpu.so from cpp/install/lib, and the per-node timing lives in that library.
# A fresh binary against a stale .so fails to link on the host, or — if the symbol
# happens to resolve — reports zeros for every node.
if [ "$BUILD" -eq 1 ] || [ "$BUILD_BENCH" -eq 1 ]; then
  ./scripts/build.sh --cudf_ROOT "$CUDF_ROOT" --gcc-version "$GCC_VERSION" --configure
  ./scripts/build.sh --cudf_ROOT "$CUDF_ROOT" --gcc-version "$GCC_VERSION" --build
  ./scripts/build.sh --cudf_ROOT "$CUDF_ROOT" --gcc-version "$GCC_VERSION" --install

  # peacockdb-ffi builds its own libpeacock_gpu.so through the `cmake` crate, which
  # caches the resolved cudf_DIR/Arrow in OUT_DIR. A cache from a different cuDF
  # root makes the link pick the wrong Arrow (`ld returned 1`), so clean the crate
  # to force a reconfigure — but only when the root actually changed, since a clean
  # rebuilds the whole cmake sub-tree (flatbuffers + gtest + libpeacock_gpu.so) and
  # dominates wall-clock otherwise. The stamp survives `cargo clean -p peacockdb-ffi`,
  # which removes only that crate's artifacts. PEACOCK_FFI_CLEAN=1 forces.
  ffi_root_stamp="$CARGO_TARGET_DIR/.peacock-ffi-cudf-root"
  if [ "${PEACOCK_FFI_CLEAN:-0}" = "1" ] \
     || [ ! -f "$ffi_root_stamp" ] \
     || [ "$(cat "$ffi_root_stamp" 2>/dev/null)" != "$CUDF_ROOT" ]; then
    echo "--- peacockdb-ffi: cuDF root changed or clean forced; cleaning to reconfigure cmake"
    cargo clean -p peacockdb-ffi
    mkdir -p "$CARGO_TARGET_DIR"
    printf '%s\n' "$CUDF_ROOT" > "$ffi_root_stamp"
  else
    echo "--- peacockdb-ffi: cuDF root unchanged ($CUDF_ROOT); skipping clean (reuse cmake _deps)"
  fi

  # Stage from empty. The remote runner globs the directory rather than reading
  # RUST_TESTS, so a binary left here by an earlier build is shipped and executed even
  # when its target no longer exists: a renamed target runs on against goldens renamed
  # out from under it and fails as if the change were broken. rsync --delete cleans the
  # host, not this.
  rm -rf "$RUST_TESTS_STAGING"
  mkdir -p "$RUST_TESTS_STAGING"
  for t in "${RUST_TESTS[@]}"; do
    stage_cargo_test_binary "$t" "$RUST_TESTS_STAGING" --features gpu
  done
  stage_cargo_lib_binary "$RUST_LIB_STAGED" "$RUST_TESTS_STAGING" --features gpu
fi

if [ "$BUILD_BENCH" -eq 1 ]; then
  # --release, not a profile of its own: the harness refuses to measure under debug
  # assertions and writes `build=release` into every file it produces, so the profile is
  # named once, here. The first release build is a cold compile of the DataFusion stack
  # plus a second libpeacock_gpu.so; the gate's caches are untouched.
  rm -rf "$BENCH_STAGING"
  stage_cargo_test_binary "$BENCH_TARGET" "$BENCH_STAGING" --release
fi

# --- push ---------------------------------------------------------------------
if [ "$RSYNC" -eq 1 ]; then
  # Unstripped binaries are ~565MB each against ~155MB stripped, and the link to the
  # host is slow and bursty. --strip-debug keeps the dynamic symbol table patchelf
  # needs.
  for t in "${RUST_TESTS[@]}" "$RUST_LIB_STAGED"; do
    [ -f "$RUST_TESTS_STAGING/$t" ] && strip --strip-debug "$RUST_TESTS_STAGING/$t"
  done

  # cpp/install/ and not cpp/install/*: a glob makes --delete stop removing host
  # orphans, and the runner globs that directory. The mirror covers rust-benchmarks/,
  # so a gate push from a checkout without --build-benchmarks deletes the benchmark.
  # -a, not -r: lib/ is soname chains, and -r skips the symlinks the linker asks for.
  resilient_rsync -a --delete cpp/install/ "$REMOTE:$REMOTE_REPO/cpp/install/"
  # The goldens the rust GPU tests assert against. Without this the host keeps
  # whatever a previous run left, so a locally-regenerated golden is compared
  # against a stale one and goes false-red.
  ssh "$REMOTE" "mkdir -p $REMOTE_REPO/testdata/goldens"
  resilient_rsync -r --delete testdata/goldens/ "$REMOTE:$REMOTE_REPO/testdata/goldens/"
  # A committed fixture the registry tests read; goldens alone leave them failing on
  # "cannot read cost-registry.csv", which is a mis-provisioned run rather than a
  # product fault. Every provisioning path names its files by hand, so a new fixture
  # has to be added to each one independently.
  resilient_rsync -a testdata/cost-registry.csv "$REMOTE:$REMOTE_REPO/testdata/"
  # The fixtures the C++ cpu tests read (peacock_cpu_tests runs here by glob).
  resilient_rsync -a testdata/fixtures "$REMOTE:$REMOTE_REPO/testdata/"
  # The query text every corpus case reads: a missing file is loud, a stale one silently runs old SQL.
  resilient_rsync -a testdata/tpch-queries testdata/tpcds-queries "$REMOTE:$REMOTE_REPO/testdata/"
  # pbench's queries AND its parquet: the data is committed, under 600 KB, and generated by
  # nothing on this host — the "Generate SF-1 testdata" step above covers tpch and tpcds only.
  resilient_rsync -a testdata/pbench-queries testdata/pbench.sf1 "$REMOTE:$REMOTE_REPO/testdata/"
  resilient_rsync -a testdata/clickbench-queries "$REMOTE:$REMOTE_REPO/testdata/"
  # clickbench.sf1 is fetched, not generated. testdata/ links it, and a set of the tree's own is
  # kept.
  fetch_on_host clickbench.sf1
  ssh "$REMOTE" bash -s << EOF
link=$REMOTE_REPO/testdata/clickbench.sf1
if [ ! -e "\$link" ] || [ -L "\$link" ]; then ln -sfn $DATASETS_DIR/clickbench.sf1 "\$link"; fi
EOF
  # Our setup-glibc.sh, so --patch uses the version that knows both rust dirs.
  ssh "$REMOTE" "mkdir -p $REMOTE_REPO/scripts"
  resilient_rsync -a scripts/setup-glibc.sh "$REMOTE:$REMOTE_REPO/scripts/"
fi

if [ "$PATCH" -eq 1 ]; then
  # --install is a no-op once the prefix exists; the first patch from a new host class builds it.
  ssh "$REMOTE" "GLIBC_VERSION=$BUILD_GLIBC $REMOTE_REPO/scripts/setup-glibc.sh --repo-dir $REMOTE_REPO --install --patch"
fi

# --- the launcher -------------------------------------------------------------
# The run is launched by phase name, so the state files below are per phase rather
# than one pair of names the next phase would have to share.
#
# The script is installed on the host and executed from there, so attached and
# detached run byte-identical remote code and the only difference is who holds the
# process. Detached hands it to setsid — a session with no controlling terminal, so
# the SIGHUP that follows a dropped ssh never reaches it — with stdin from
# /dev/null, since the process would otherwise block or die on the closed channel.
#
# The remote script does not inherit this file's `set -e`: it runs every binary it is
# given and ORs the exit codes, because a single crashing binary must not hide every
# later one's result. That is a property of the runner, not of the launcher.
#
# Each launch writes a fresh run id and removes the previous exit code. The runner
# writes "<id> <rc>" last, and a status call reports a result only when that id is
# the latest launch's — otherwise an older run's completion reads as this one's.
remote_state_paths() {
  phase_runner=$REMOTE_STATE/$1.sh
  phase_log=$REMOTE_STATE/$1.log
  phase_rc=$REMOTE_STATE/$1.rc
  phase_id=$REMOTE_STATE/$1.id
}

# launch_remote <phase> <detach>, remote script on stdin.
# Attached: returns the run's exit code. Detached: returns 0 only once the run is
# confirmed alive, or the run's code if it has already finished.
launch_remote() {
  local phase=$1 detach=$2 run_id
  remote_state_paths "$phase"
  run_id="$(date +%Y%m%dT%H%M%S)-$$"

  ssh "$REMOTE" "mkdir -p $REMOTE_STATE && cat > $phase_runner && chmod +x $phase_runner"

  if [ "$detach" -eq 0 ]; then
    ssh "$REMOTE" bash <<EOF
      printf '%s\n' '$run_id' > $phase_id
      rm -f $phase_rc
      bash $phase_runner 2>&1 | tee $phase_log
      status=\${PIPESTATUS[0]}
      printf '%s %s\n' '$run_id' "\$status" > $phase_rc
      exit "\$status"
EOF
    return
  fi

  # pgrep matches the wrapper rather than the binary: it is alive for the whole run,
  # including between binaries, and it is what the runner's own path identifies.
  # The pattern reaches the host through a heredoc, so pgrep cannot match the shell
  # carrying it.
  ssh "$REMOTE" bash <<EOF
    printf '%s\n' '$run_id' > $phase_id
    rm -f $phase_rc
    setsid nohup bash -c 'bash $phase_runner > $phase_log 2>&1; printf "%s %s\n" "$run_id" "\$?" > $phase_rc' \
      < /dev/null > /dev/null 2>&1 &
    sleep 3
    if [ -f $phase_rc ]; then
      rc=\$(cut -d' ' -f2 $phase_rc)
      echo "==> $phase run finished within 3s, exit code \$rc"
      tail -20 $phase_log
      exit "\$rc"
    fi
    if pgrep -f $phase_runner > /dev/null; then
      echo "==> detached $phase run going on $REMOTE (pid \$(pgrep -f $phase_runner | head -1))"
      exit 0
    fi
    echo "!!! detached $phase run is neither alive nor finished — it never started"
    tail -20 $phase_log 2>/dev/null || echo "(no log)"
    exit 1
EOF
}

# report_status <phase>. Read-only, safe to call as often as you like.
# Exits 0 only when the latest launch finished with 0. Running, died, and an exit
# code belonging to an earlier run are all non-zero: the detached form exists to
# carry the run's code across the ssh session, and a status that always returns 0
# drops it on arrival.
report_status() {
  local phase=$1
  remote_state_paths "$phase"

  ssh "$REMOTE" bash <<EOF
    id=\$(cat $phase_id 2>/dev/null || true)
    if [ -z "\$id" ]; then
      echo "!!! no $phase run has been launched on $REMOTE"
      exit 1
    fi
    echo "--- tail of $phase_log"
    tail -15 $phase_log 2>/dev/null || echo "(no log yet)"
    if [ -f $phase_rc ]; then
      rc_id=\$(cut -d' ' -f1 $phase_rc)
      rc=\$(cut -d' ' -f2 $phase_rc)
      if [ "\$rc_id" = "\$id" ]; then
        echo "==> run \$id FINISHED, exit code \$rc"
        exit "\$rc"
      fi
      echo "!!! the newest exit code is run \$rc_id's, not the current run \$id's"
    fi
    if pgrep -f $phase_runner > /dev/null; then
      echo "==> run \$id STILL GOING (pid \$(pgrep -f $phase_runner | head -1))"
      exit 1
    fi
    echo "!!! run \$id left no exit code and has no process — it died (host reboot,"
    echo "    OOM-killer, manual kill). Anything it wrote before that is intact."
    exit 1
EOF
}

# Filters are human-typed and reach the remote script as a single-quoted literal,
# so quote them for the shell rather than assuming they contain no apostrophe.
: "${PCK_TEST_FILTER:=}"
filter_q=$(printf '%q' "$PCK_TEST_FILTER")

# --- run: the correctness gate ------------------------------------------------
# Knobs, set in the caller's env rather than as flags:
#   PEACOCK_GPU_DEBUG=1    PCK_TRACE + a per-node cudaStreamSynchronize in
#                          src/expr.cpp, which localizes async errors
#   PCK_TEST_FILTER=<sub>  cargo-test name filter forwarded to the rust binaries
#   PCK_RUN_CPP=0          skip the C++ suites (default: run them)
#   PCK_WRITE_GPU_RESULT=1 the device corpus tier writes gpu-result.txt; any other NON-EMPTY
#                          value writes gpu-result-<value>.txt, for a cuDF that is not 25.02.
#                          The tier refuses a value naming a cuDF other than the one the
#                          binaries were built against, and stamps the file with it.
#
# The heredoc marker is unquoted, so $VARS expand locally before the text is sent;
# escape with \$ anything the remote shell should expand.
remote_gate_script() {
  : "${PEACOCK_GPU_DEBUG:=}"
  : "${PCK_WRITE_GPU_RESULT:=}"
  : "${PCK_RUN_CPP:=1}"
  cat <<EOF
    # Superset env, mirroring CI: every binary gets every variable it might need and
    # ignores the rest. Without PEACOCK_TPCH_{SF40_DIR,GOLDEN_DIR,VEC_PARAMS} the
    # sf40 suites fall back to a relative golden path and fail as a mis-provisioned
    # run. That dataset lives outside the repo and is read in place.
    export PEACOCK_TESTDATA_DIR=$REMOTE_REPO/testdata
    export PEACOCK_TPCH_SF40_DIR=$SF40_DIR
    export PEACOCK_TPCH_GOLDEN_DIR=$REMOTE_REPO/testdata/goldens/tpch.sf40
    export PEACOCK_TPCH_VEC_PARAMS=$REMOTE_REPO/testdata/tpch-vec-queries/query_params.jsonl
    export PEACOCK_GPU_DEBUG='$PEACOCK_GPU_DEBUG'
    # The device's own answers, written beside the cpu's goldens before the device asserts
    # against them, so an answer the cpu rejects is still recorded for DuckDB to judge.
    # --pull-results brings the file home. Exported on EVERY cycle, per the superset rule
    # above, so empty is what a cycle that is not recording sends and the reader treats it
    # as absent (test_support::gpu_recording); do not read it as a version suffix.
    export PCK_WRITE_GPU_RESULT='$PCK_WRITE_GPU_RESULT'
    # cpp/install/lib first, so libpeacock_gpu.so resolves for the rust binaries: their
    # baked-in rpath points at the build host's cargo target. Applied per command and
    # never exported, which is why both loops below use shell builtins to read a log.
    PATCHED_LD="$PATCHED_LD"

    # Deliberately no \`set -e\`, matching CI: run every binary even after one fails and
    # OR the codes into rc. Under set -e a SIGSEGV in one GPU binary cost us every
    # later result, which read as "not run" but looked like "fine".
    rc=0
$RUNG_ARGS_FN

    # Glob peacock_*_tests, matching CI: a hardcoded name meant three of the four
    # binaries never ran locally, so a "C++ green" sign-off covered one of them. The
    # two guards are CI's as well — a suite that skips everything exits 0, and a glob
    # that matches nothing makes every C++ test vanish silently.
    if [ '$PCK_RUN_CPP' = '1' ]; then
      ran_any=0
      for t in $REMOTE_REPO/cpp/install/bin/peacock_*_tests; do
        [ -x "\$t" ] || continue
        tname=\${t##*/}
        # The multi-GPU suites are EXCLUDE_FROM_ALL and need two visible GPUs. If
        # someone builds them locally they land in install/bin, where this glob would
        # sweep them into the gate and they would fail for want of a second GPU.
        case "\$tname" in peacock_multi_gpu_*) echo "==> \$tname (skipped: multi-GPU is manual-only)"; continue ;; esac
        echo "==> \$tname (C++)"
        tlog=/tmp/\$tname.log
        env LD_LIBRARY_PATH="\$PATCHED_LD" "\$t" > "\$tlog" 2>&1
        trc=\$?
        [ "\$trc" -eq 0 ] || { echo "!!! \$tname FAILED (exit \$trc)"; rc=1; }
        tzero=0
        while IFS= read -r line; do
          printf '%s\n' "\$line"
          case "\$line" in *"[  PASSED  ] 0 tests"*) tzero=1 ;; esac
        done < "\$tlog"
        if [ "\$tzero" -eq 1 ]; then
          echo "!!! \$tname ran 0 tests (all skipped) — nothing was verified"
          rc=1
        fi
        ran_any=\$((ran_any + 1))
      done
      if [ "\$ran_any" -eq 0 ]; then
        echo "!!! no peacock_*_tests binaries found — every C++ test vanished"
        rc=1
      fi
      echo "==> ran \$ran_any C++ test binaries"
    fi

    echo "==> rust GPU integration tests (filter=$filter_q)"
    rust_ran=0
    for t in $REMOTE_REPO/cpp/install/rust-tests/*; do
      [ -x "\$t" ] || continue
      tname=\${t##*/}
      echo "--- \$tname"
      rlog=/tmp/\$tname.rustlog
      # A checked assignment, so a listing that fails is the binary not running rather
      # than an empty intersection — which with a filter set the guard below excuses.
      if ! args_text=\$(rung_args "\$t" $RUST_LIB_STAGED $RUST_LIB_RUNG $filter_q env LD_LIBRARY_PATH="\$PATCHED_LD"); then
        echo "!!! \$tname could not list its cases — it was not run"
        rc=1
        continue
      fi
      mapfile -t args <<< "\$args_text"
      # The measurement binary is staged here for its own assertions; its bench_ cases are
      # the measurement --run-benchmarks owns, about an hour of device time, and they
      # would write a tree from a gate run.
      skip=""
      case "\$tname" in $BENCH_TARGET) skip="--skip bench_" ;; esac
      # --test-threads=1: the GPU/RMM context is process-wide, parallel tests OOM.
      env LD_LIBRARY_PATH="\$PATCHED_LD" "\$t" --nocapture --test-threads=1 \$skip "\${args[@]}" > "\$rlog" 2>&1
      status=\$?
      # Zero tests is a fault only when nothing was filtered out: with a filter set,
      # every other binary legitimately matches nothing, and a red banner for a run
      # that did exactly what was asked is how people learn to ignore the banner.
      rzero=0
      while IFS= read -r line; do
        printf '%s\n' "\$line"
        case "\$line" in *"test result:"*" 0 passed"*) rzero=1 ;; esac
      done < "\$rlog"
      if [ "\$status" -ne 0 ]; then
        # 139 is SIGSEGV; a bare non-zero code here has already been mistaken for an
        # assertion failure.
        echo "!!! \$tname FAILED (exit \$status)"
        rc=1
      elif [ "\$rzero" -eq 1 ] && [ -z $filter_q ]; then
        echo "!!! \$tname ran 0 tests (its arguments \${args[*]} matched nothing?) — nothing was verified"
        rc=1
      fi
      rust_ran=\$((rust_ran + 1))
    done
    if [ "\$rust_ran" -eq 0 ]; then
      echo "!!! no rust test binaries found in cpp/install/rust-tests — every rust GPU test vanished"
      rc=1
    fi
    echo "==> ran \$rust_ran rust test binaries"

    if [ "\$rc" -ne 0 ]; then
      echo "==> GPU test run FAILED (see '!!!' lines above)"
    else
      echo "==> GPU test run OK"
    fi
    exit "\$rc"
EOF
}

# --- run: the benchmark measurement -------------------------------------------
# PEACOCK_GPU_DEBUG is deliberately not forwarded here, unlike in the gate: it adds
# a cudaStreamSynchronize after every operator, which changes exactly the thing
# being measured, and the numbers would not be comparable with any other run.
remote_bench_script() {
  cat <<EOF
    export PEACOCK_TESTDATA_DIR=$REMOTE_REPO/testdata
    export PEACOCK_TPCH_VEC_PARAMS=$REMOTE_REPO/testdata/tpch-vec-queries/query_params.jsonl

    # The rust side resolves data as <testdata>/<dataset>.sf<sf> and nothing else, so a
    # symlink is what lets a dataset live outside the repo without a second way to name a
    # dataset path — which is how a run ends up reading one dataset and reporting another.
    # Never replaces a real directory: that would be someone else's provisioning.
    for name in $BENCH_DATASETS; do
      link=\$PEACOCK_TESTDATA_DIR/\$name
      want=$DATASETS_DIR/\$name
      if [ -L "\$link" ]; then
        have=\$(readlink "\$link")
        if [ "\$have" != "\$want" ]; then
          echo "!!! \$link -> \$have, expected \$want"
          exit 1
        fi
      elif [ -e "\$link" ]; then
        echo "!!! \$link exists and is not a symlink -- not touching it"
        exit 1
      elif [ ! -d "\$want" ]; then
        echo "!!! no dataset at \$want"
        exit 1
      else
        ln -s "\$want" "\$link"
        echo "==> linked \$link -> \$want"
      fi
    done

    # Per-command, never exported: the mkdir/find/wc below would load the patched glibc
    # under the host's own loader and SIGSEGV, and the run would report a bogus code having
    # actually succeeded. (setup-glibc.sh warns about this at the end of --patch.)
    bench_ld="$PATCHED_LD"

    bin=$REMOTE_REPO/$BENCH_STAGING/$BENCH_TARGET
    if [ ! -x "\$bin" ]; then
      echo "!!! benchmark binary not found at \$bin"
      echo "    Build it with --build-benchmarks and ship it with --push-binaries."
      echo "    (A --push-binaries from a checkout that never built benchmarks mirrors"
      echo "     it away again — see the --delete note in build-test-shadgpu.sh.)"
      exit 1
    fi

    results=\$PEACOCK_TESTDATA_DIR/benchmark-results
    mkdir -p "\$results"

    # Calibration rows alongside the tree. Removed rather than appended to:
    # record.rs writes the header only into a fresh file, so a leftover from an
    # earlier run would swallow this one's rows under the earlier one's heading.
    export PEACOCK_RECORD_PATH=\$PEACOCK_TESTDATA_DIR/$BENCH_RECORD_REL
    mkdir -p "\$(dirname "\$PEACOCK_RECORD_PATH")"
    rm -f "\$PEACOCK_RECORD_PATH"
    # What this run wrote, not what is on the host: the tree accumulates across runs,
    # so a total can only go red on a first-ever run and a filter that matches nothing
    # would read green having measured nothing. mktemp gives the comparison point.
    stamp=\$(mktemp)

    # Assigned as remote shell variables, not passed as arguments. \`printf %q ""\` is two
    # quote characters: read by the shell they vanish, handed on as a string they survive
    # as the argument \`''\`, which libtest matches against no test name at all. That is
    # how the first end-to-end run measured nothing and reported "0 passed".
    main_filter=$filter_q

    # To the terminal and to \$blog: libtest's own "N passed" is the only honest answer
    # to "did the filter match anything". --test-threads=1 is not optional — cuDF/RMM
    # share one pool and one default stream, so concurrent cases would measure each
    # other's contention.
    bench_run() {
      local label=\$1 filter=\$2
      blog=/tmp/$BENCH_TARGET.\$label.log
      LD_LIBRARY_PATH="\$bench_ld" \\
        "\$bin" --nocapture --test-threads=1 \$filter 2>&1 | tee "\$blog"
      return \${PIPESTATUS[0]}
    }

    # Red on "the filter matched nothing", not on "no .benchmark.txt appeared": the
    # binary carries tests that legitimately write no tree file, and failing those is how
    # people learn to ignore a red banner. Per pass and right after it — a check reading
    # whichever log was written last once passed a main pass that had run nothing.
    $(declare -f passed_count)
    ran_check() {
      local label=\$1 filter=\$2
      local n
      n=\$(passed_count "/tmp/$BENCH_TARGET.\$label.log")
      if [ "\$n" -eq 0 ]; then
        echo "!!! the \$label pass ran no tests (filter '\$filter' matched nothing?)"
        exit 1
      fi
      echo "==> the \$label pass ran \$n tests"
    }

    echo "==> $BENCH_TARGET (filter=$filter_q)"
    bench_run main "\$main_filter"
    status=\$?
    if [ "\$status" -ne 0 ]; then
      echo "!!! $BENCH_TARGET FAILED (exit \$status)"
      exit "\$status"
    fi
    ran_check main "\$main_filter"
    written=\$(find "\$results" -name '*.benchmark.txt' -newer "\$stamp" | wc -l)
    total=\$(find "\$results" -name '*.benchmark.txt' | wc -l)
    rm -f "\$stamp"
    echo "==> benchmark records written by this run: \$written (on host: \$total)"
    echo "==> calibration rows: \$(grep -vc '^#' "\$PEACOCK_RECORD_PATH" 2>/dev/null || echo 0)"
    # Not a failure: see ran_check. The main pass having run tests is already established.
    if [ "\$written" -eq 0 ]; then
      echo "==> no .benchmark.txt written: none of the tests that ran times a case"
    fi

EOF
}

run_rc=0
if [ "$RUN" -eq 1 ]; then
  remote_gate_script | launch_remote gate "$RUN_DETACH" || run_rc=$?
fi
if [ "$run_rc" -ne 0 ]; then exit "$run_rc"; fi

# Its own code, never OR'd into the gate's: the validation block has already refused both
# in one invocation, so exactly one of the two can have run.
bench_rc=0
if [ "$RUN_BENCH" -eq 1 ]; then
  # The case list's fetched sets, clickbench's: the run links each from DATASETS_DIR.
  bench_fetched=$(tr ' ' '\n' <<< "$BENCH_DATASETS" | grep '^clickbench\.' || true)
  if [ -n "$bench_fetched" ]; then
    # shellcheck disable=SC2086 # one word per set
    fetch_on_host $bench_fetched
  fi
  remote_bench_script | launch_remote benchmark "$BENCH_DETACH" || bench_rc=$?
fi
if [ "$bench_rc" -ne 0 ]; then exit "$bench_rc"; fi

status_rc=0
if [ "$RUN_STATUS" -eq 1 ]; then
  report_status gate || status_rc=$?
fi
if [ "$BENCH_STATUS" -eq 1 ]; then
  report_status benchmark || status_rc=$?
fi

# publish_record — the pulled record into the bucket by content, a file per dataset, and each
# sha256 into the pin. Only a whole, plain, passing run: the record must still be the host's (no
# run started since the pull), the run must have exited 0 (a failed case appends none of its rows,
# so the record lacks it), and split_record.py refuses a captured run and one short of, or beyond,
# what this checkout declares. Uploaded through the host's CLI, read back, then pinned and moved where
# fetch_record.sh puts it, so the pin never names an object the bucket lacks.
publish_record() {
  local here host names name sha key landed s3
  here=$(sha256sum "testdata/$BENCH_RECORD_REL" | cut -d' ' -f1)
  host=$(ssh "$REMOTE" bash <<EOF
    sha256sum $REMOTE_REPO/testdata/$BENCH_RECORD_REL | cut -d' ' -f1
    id=\$(cat $phase_id 2>/dev/null || true)
    grep "^\$id " $phase_rc 2>/dev/null || echo "\$id none"
EOF
  ) || die "reading the record's state on $REMOTE failed (above); nothing was published."
  if [ "$(sed -n 1p <<< "$host")" != "$here" ]; then
    die "not published: testdata/$BENCH_RECORD_REL is not the record on $REMOTE any more —
     a run has started since the pull. The tree came home."
  fi
  if [ "$(sed -n 2p <<< "$host" | cut -d' ' -f2)" != 0 ]; then
    die "not published: the run that wrote the record ($(sed -n 2p <<< "$host")) did not exit 0,
     and a failed case appends none of its rows, so the record lacks it. The tree came home."
  fi
  PUBLISH_DIR=$(mktemp -d)
  trap 'rm -rf "$PUBLISH_DIR"' EXIT
  names=$(python3 scripts/calibration/split_record.py --record "testdata/$BENCH_RECORD_REL" \
            --cases "$BENCH_CASES" \
            --out-dir "$PUBLISH_DIR") \
    || die "not published (the reason is above). The tree came home."
  s3=$(printf '%q ' "$REMOTE_AWS" "${CALIBRATION_S3[@]}")
  for name in $names; do
    sha=$(sha256sum "$PUBLISH_DIR/$name/records.tsv" | cut -d' ' -f1)
    key=$(record_key "$name" "$sha")
    ssh "$REMOTE" "${s3}s3 cp --content-type text/tab-separated-values - s3://$CALIBRATION_BUCKET/$key" \
      < "$PUBLISH_DIR/$name/records.tsv" || die "uploading $key through $REMOTE failed (above)."
    landed=$(ssh "$REMOTE" bash -o pipefail <<EOF
${s3}s3 cp s3://$CALIBRATION_BUCKET/$key - | sha256sum | cut -d' ' -f1
EOF
    ) || die "reading s3://$CALIBRATION_BUCKET/$key back failed (above); it is not pinned."
    [ "$landed" = "$sha" ] || die "s3://$CALIBRATION_BUCKET/$key reads back as $landed, not the
     $sha sent; it is not pinned. Pull again."
    { awk -v path="$name/records.tsv" '$2 != path' "$CALIBRATION_PIN"
      printf '%s  %s\n' "$sha" "$name/records.tsv"; } | LC_ALL=C sort -k2 > "$CALIBRATION_PIN.new"
    mv "$CALIBRATION_PIN.new" "$CALIBRATION_PIN"
    mkdir -p "testdata/calibration/$name"
    mv "$PUBLISH_DIR/$name/records.tsv" "testdata/calibration/$name/records.tsv"
    echo "==> s3://$CALIBRATION_BUCKET/$key, pinned for $name"
  done
  echo "==> commit $CALIBRATION_PIN beside the tree to keep this run; check it out to drop it"
}

if [ "$PULL_BENCH" -eq 1 ]; then
  # The detached workflow is two invocations, and this is the second one. All three states
  # that are not "finished" refuse: a pull mid-run brings home a partial tree that looks
  # like a finished measurement, and a run that died wrote part of one — which is the same
  # thing wearing a completed run's file names. Re-run it; the host keeps what it wrote.
  remote_state_paths benchmark
  pull_state=$(ssh "$REMOTE" bash <<EOF
    id=\$(cat $phase_id 2>/dev/null || true)
    if [ -z "\$id" ] || grep -q "^\$id " $phase_rc 2>/dev/null; then
      echo settled
    elif pgrep -f $phase_runner > /dev/null; then
      echo running
    else
      echo died
    fi
EOF
  )
  case "$pull_state" in
    running)
      die "a benchmark run is still going on $REMOTE; --pull-benchmarks now would bring
     home a partial tree. Poll with --benchmark-status." ;;
    died)
      die "the last benchmark run on $REMOTE left no exit code — it died partway, so what
     is on the host is part of a measurement under a completed one's names. Re-run it." ;;
  esac
  # Asked of the host, and before the transfer: the local tree always holds the committed
  # records, so counting it after an rsync answers "is there a benchmark tree here" — a
  # question whose answer is yes whatever the pull did. Same reason pull_one asks.
  trees=$(ssh "$REMOTE" \
    "find $REMOTE_REPO/testdata/benchmark-results -name '*.benchmark.txt' 2>/dev/null | wc -l")
  mkdir -p testdata/benchmark-results
  # No --delete, unlike every push: a filtered run rewrites only the cases it ran,
  # and mirroring would wipe every record of the others. Nothing prunes the host
  # tree either, so a renamed case's record lives there until someone removes it and
  # rides home on every later pull.
  resilient_rsync -r "$REMOTE:$REMOTE_REPO/testdata/benchmark-results/" testdata/benchmark-results/
  echo "==> fetched $trees benchmark records"
  # The record beside the tree; the captures are create_nsys_profile.sh's.
  record_home=1
  pull_one "$BENCH_RECORD_REL" "the calibration record" || {
    [ $? -eq 1 ] || die "pulling testdata/$BENCH_RECORD_REL from $REMOTE failed, so the copy
     here is broken and nothing was published. Pull again."
    record_home=0
  }
  # A pull that moved neither product is a failure and not an empty success: the two ways
  # it happens — a run that measured nothing, a host tree someone cleared — both leave the
  # caller with whatever the last pull left, which is indistinguishable from fresh data.
  if [ "$trees" -eq 0 ] && [ "$record_home" -eq 0 ]; then
    die "nothing came home: no .benchmark.txt on $REMOTE and no $BENCH_RECORD_REL.
     Did the run measure anything? --benchmark-status has its log."
  fi

  # What is here now, not what this pull moved. The two differ whenever a filter ran, and
  # the question a caller has after one invocation is "do I have what the plots need" —
  # which is about the tree, not about the transfer.
  echo "==> what is here now:"
  for f in $(find testdata/benchmark-results -name '*.benchmark.txt' | sort); do
    echo "      $f ($(grep -c '^== ' "$f") queries)"
  done
  if [ "$record_home" -eq 1 ]; then
    echo "      testdata/$BENCH_RECORD_REL ($(($(grep -vc '^#' "testdata/$BENCH_RECORD_REL") - 1)) rows)"
    publish_record
  else
    echo "==> no record came home, so none is published"
  fi
fi

if [ "$PULL_RESULTS" -eq 1 ]; then
  # The device's own answers, which only a gate run under PCK_WRITE_GPU_RESULT writes. One
  # file per dataset, keyed by (query, mode); the DuckDB cases in the cpu binary and the
  # coverage test are what read them. Classified on the host and before the transfer: the
  # local tree holds the committed file, and so does the host's, because --push-binaries
  # mirrors testdata/goldens/ over on every deploy. So EXISTENCE answers yes on both sides
  # whatever the cycle did, and what is asked instead is whether the gate run wrote it —
  # see device_result_files. One hole left, named rather than closed: a --push-binaries
  # between the run and the pull re-dates the pushed copies, and --all does neither in
  # that order.
  remote_state_paths gate
  listing=$(ssh "$REMOTE" bash <<EOF
$(declare -f device_result_files)
device_result_files "$REMOTE_REPO/testdata" "$phase_id"
EOF
  )
  if [ "$listing" = "no-marker" ]; then
    die "no gate run has ever been launched on $REMOTE, so nothing dates its device
     answers. Run the cycle first: --run with PCK_WRITE_GPU_RESULT=1 in the environment."
  fi
  pulled=0
  stale=0
  while read -r state rel; do
    [ -n "${rel:-}" ] || continue
    case "$state" in
      fresh) pull_one "$rel" "the device's answers ($rel)" && pulled=$((pulled + 1)) ;;
      stale)
        stale=$((stale + 1))
        echo "==> $rel predates the gate launch: the pushed committed copy, not a recording"
        ;;
      *) die "device_result_files answered '$state $rel', which this cannot read" ;;
    esac
  done <<< "$listing"
  # Nothing fresh reads exactly like a cycle that recorded everything, and nothing compares
  # the file against its previous version by design — so an empty `git diff` afterwards would
  # read as "no device answer moved" when it means "nothing was recorded". The ways it
  # happens: a gate run without PCK_WRITE_GPU_RESULT, and a host tree someone cleared.
  if [ "$pulled" -eq 0 ]; then
    die "nothing came home: $stale goldens/*/gpu-result*.txt on $REMOTE, none of them newer
     than the gate launch, so this cycle recorded nothing. A gate run records only under
     PCK_WRITE_GPU_RESULT=1 — was it run with it?"
  fi
  echo "==> $pulled device result file(s) refreshed, $stale left as pushed; read"
  echo "    \`git diff testdata/goldens/*/gpu-result.txt\` before committing. A moved"
  echo "    section the change did not intend is a finding."
fi

exit "$status_rc"
