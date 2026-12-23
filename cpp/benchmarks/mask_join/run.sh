#!/usr/bin/env bash
# Runs build/mask_bench in the cuDF 25.02 run image on this host's GPUs. Every argument goes
# to the binary. The CSV goes to the terminal and to results/mask-bench-<UTC stamp>.csv; the
# progress and the summary go to stderr.
#
#   run.sh [mask_bench flags...]     run.sh --help lists them
#
# RUN_IMAGE names another run image of cuDF 25.02.
set -euo pipefail

die() { echo "run.sh: $*" >&2; exit 2; }

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)
image=${RUN_IMAGE:-ghcr.io/asymptote-tech/peacockdb-run:cudf-25.02}
[ -x "$here/build/mask_bench" ] || die "no $here/build/mask_bench: build.sh makes it"
command -v docker > /dev/null || die "no docker on PATH"
docker image inspect "$image" > /dev/null 2>&1 || die "docker has no $image: docker pull it, or set RUN_IMAGE"

mkdir -p "$here/results"
out=$here/results/mask-bench-$(date -u +%Y%m%dT%H%M%SZ).csv
docker run --rm --init --gpus all --user "$(id -u):$(id -g)" \
  -v "$here/build:/bench:ro" --entrypoint /bench/mask_bench "$image" "$@" | tee "$out"
echo "run.sh: CSV in $out" >&2
