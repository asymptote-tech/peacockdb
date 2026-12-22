#!/usr/bin/env bash
# run.sh [--dry-run] <tpch|tpcds|clickbench> [execute.py's options] — one benchmark's executor run
# in a session of its own, so a dropped ssh session leaves it running. llm-wiki/build-test.md,
# "Fused-plan executor runs", has its steps and options.
#
# It links testdata/<set> to $PEACOCK_DATA_DIR/<set> (else /var/lib/peacock) or fetches the set.
# The output goes to the end of .home-img/fused-exec-<ds>.log, whose last line is `run.sh: exit
# <code>`. $PEACOCK_MEMINFO is the file that gives MemTotal, /proc/meminfo by default.
#
# Exit 0 when the run started; 2 bad input or a host of 8 GiB or less; 1 the fetch failed.
set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd -P)
refuse() { echo "run.sh: $*" >&2; exit 2; }

dry=0
if [ "${1:-}" = --dry-run ]; then dry=1; shift; fi
case "${1:-}" in
  tpch | tpcds) ds=$1 set=$1.sf40 ;;
  clickbench) ds=$1 set=$1.sf10 ;;
  *) refuse "the first argument is tpch, tpcds or clickbench, not '${1:-}'" ;;
esac
shift
options=("$@")

threads=${POLARS_MAX_THREADS:-$(nproc)}
if [[ " ${options[*]} " != *" --max-rss "* && " ${options[*]} " != *" --max-rss="* ]]; then
  ram_kib=$(awk '$1 == "MemTotal:" { print $2 }' "${PEACOCK_MEMINFO:-/proc/meminfo}")
  limit=$(( ram_kib / 1048576 - 8 ))
  [ "$limit" -gt 0 ] || refuse "$(( ram_kib / 1048576 )) GiB of RAM leave no room for the run: it needs more than 8 GiB"
  options+=(--max-rss "$limit")
fi
log=$root/.home-img/fused-exec-$ds.log
command=(env POLARS_MAX_THREADS="$threads" "$root/scripts/build-test.sh" --pass-env POLARS_MAX_THREADS --
         python3 scripts/fused_exec/execute.py "$ds" "${options[@]}")
if [ "$dry" = 1 ]; then
  echo "${command[*]}"
  exit 0
fi

data=${PEACOCK_DATA_DIR:-/var/lib/peacock}
link=$root/testdata/$set
if [ ! -e "$link" ]; then
  if [ -d "$data/$set" ]; then
    # -f replaces a link whose target is gone; -n keeps a link to a folder from being followed.
    ln -sfn "$data/$set" "$link"
  elif [ -L "$link" ]; then
    refuse "$link links $(readlink "$link"), which does not exist, and $data/$set does not either"
  else
    "$root/scripts/env/fetch-datasets.sh" --data-dir "$root/testdata" "$set" || exit 1
  fi
fi

mkdir -p "$(dirname "$log")"
cd "$root"
# shellcheck disable=SC2016  # $@ and $? are the inner shell's
setsid nohup bash -c '"$@"; echo "run.sh: exit $?"' run "${command[@]}" >> "$log" 2>&1 < /dev/null &
echo "run.sh: $ds runs as pid $!; its output goes to the end of $log"
