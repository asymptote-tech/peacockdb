#!/usr/bin/env bash
# Builds mask_bench and its host tests into build/ beside this file, in the tree's cuDF 25.02
# build image (scripts/build-test.sh), then runs the host tests. No device.
#
#   build.sh
#
# --cudf 25.02 is explicit: the program uses the hash_join constructor of 25.02, and
# PEACOCK_CUDF can name another version.
set -euo pipefail

[ $# -eq 0 ] || { echo "build.sh: takes no arguments" >&2; exit 2; }
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
root=$(cd "$here/../../.." && pwd -P)

# shellcheck disable=SC2016 # $1 expands in the image's bash, not here.
exec "$root/scripts/build-test.sh" --cudf 25.02 -- bash -c '
    set -euo pipefail
    cmake -S "$1" -B "$1/build" -G Ninja -DCMAKE_BUILD_TYPE=Release -DCMAKE_PREFIX_PATH=/opt/cudf
    cmake --build "$1/build"
    "$1/build/mask_bench_host_tests"' build.sh "$here"
