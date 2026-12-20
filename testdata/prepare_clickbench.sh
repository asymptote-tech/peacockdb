#!/usr/bin/env bash
# prepare_clickbench.sh --sf 1|10 [--source-dir DIR] [--check] — a ClickBench set from its sources
#
# testdata/clickbench.sf<N>/hits.parquet is hits_0 … hits_<10N-1>.parquet through
# clickbench/prepare.sql, on DuckDB v1.5.4 (DUCKDB, else `duckdb`). Sources come from DIR,
# testdata/clickbench-source/ by default, else from datasets.clickhouse.com, refused under CI.
# Each must match clickbench/source.sha256. The file is built outside the set's directory and
# checked before it moves in. --check builds it again and compares it with its pin in
# scripts/env/datasets.sha256. build-test.md, "ClickBench is prepared once", has the rest.
#
# Exit 0; 2 bad input or a refused DuckDB or download; 1 a download, a check or DuckDB failed.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")
. "$root/scripts/lib/pinned.sh"

refuse() { echo "${0##*/}: $*" >&2; exit 2; }
die() { echo "${0##*/}: $*" >&2; exit 1; }

sf="" source_dir=$here/clickbench-source check=0
while [ $# -gt 0 ]; do
  case $1 in
    --sf) [ $# -ge 2 ] || refuse "--sf needs 1 or 10"; sf=$2; shift 2 ;;
    --source-dir) [ $# -ge 2 ] || refuse "--source-dir needs a directory"; source_dir=$2; shift 2 ;;
    --check) check=1; shift ;;
    *) refuse "unknown argument $1: --sf 1|10 [--source-dir DIR] [--check]" ;;
  esac
done
case $sf in
  1 | 10) ;;
  *) refuse "--sf takes 1 or 10, not '${sf:-nothing}'" ;;
esac
[[ $source_dir != *"'"* ]] || refuse "--source-dir must not hold a quote: DuckDB reads it as a string"

duckdb=${DUCKDB:-$(command -v duckdb || true)}
[ -n "$duckdb" ] && [ -x "$duckdb" ] || refuse "no DuckDB CLI: set DUCKDB, or run in the build image"
version=$("$duckdb" --version | awk '{print $1}')
[ "$version" = v1.5.4 ] || refuse "$duckdb is $version; the pinned bytes come from DuckDB v1.5.4"

ds=clickbench.sf$sf
pins=$here/clickbench/source.sha256
pinned=""
if [ "$check" = 1 ]; then
  pinned=$(awk -v ds="$ds" '$2 == ds { print $1 }' "$root/scripts/env/datasets.sha256")
  [ -n "$pinned" ] || refuse "scripts/env/datasets.sha256 has no line for $ds"
fi

if [ "$check" = 0 ] && [ -d "$here/$ds" ]; then
  leftover=$(find "$here/$ds" -mindepth 1 ! -name hits.parquet -print -quit)
  [ -z "$leftover" ] || refuse "$leftover is in the set's directory, which holds hits.parquet alone"
fi

names=() missing=()
for ((n = 0; n < sf * 10; n++)); do
  names+=("hits_$n.parquet")
  grep -q "  hits_$n.parquet\$" "$pins" || refuse "$pins has no line for hits_$n.parquet"
  [ -f "$source_dir/hits_$n.parquet" ] || missing+=("hits_$n.parquet")
done
if [ ${#missing[@]} -gt 0 ] && { [ -n "${CI:-}" ] || [ -n "${GITHUB_ACTIONS:-}" ] || [ -n "${PEACOCK_NO_FETCH:-}" ]; }; then
  refuse "${#missing[@]} sources are not in $source_dir (${missing[*]}); CI, GITHUB_ACTIONS or PEACOCK_NO_FETCH refuses their download"
fi

# The fetch takes the same lock, so the two never write one set at once.
exec {lock}> "$here/.$ds.lock"
flock "$lock"
out=$here/.$ds.part
trap 'rm -f "$out"' EXIT
rm -f "$out"

mkdir -p "$source_dir"
for name in "${missing[@]}"; do
  echo "$ds: downloading $name"
  download_checked "https://datasets.clickhouse.com/hits_compatible/athena_partitioned/$name" \
    "$(awk -v f="$name" '$2 == f { print $1 }' "$pins")" "$source_dir/$name.part"
  mv "$source_dir/$name.part" "$source_dir/$name"
done
sums=$(cd "$source_dir" && printf '%s\0' "${names[@]}" | xargs -0 -n 1 -P "$(nproc)" sha256sum)
while read -r sum name; do
  want=$(awk -v f="$name" '$2 == f { print $1 }' "$pins")
  [ "$sum" = "$want" ] || die "$source_dir/$name has sha256 $sum, pinned $want"
done <<< "$sums"

list=""
for name in "${names[@]}"; do
  list+=", '$source_dir/$name'"
done
sql=$(< "$here/clickbench/prepare.sql")
sql=${sql//@FILES@/[${list#, }]}
sql=${sql//@OUT@/$out}
"$duckdb" -c "SET threads=1; $sql" > /dev/null || die "$ds: DuckDB failed"

groups=$(python3 -I - "$root/scripts" "$out" "$sf" << 'PY'
import sys
sys.path.insert(0, sys.argv[1])
import dataset_checks as dc
import pyarrow.parquet as pq
f = pq.ParquetFile(sys.argv[2])
rows, _ = dc.expected_rows("clickbench", "hits", int(sys.argv[3]))
problems = [] if f.metadata.num_rows == rows else [f"{f.metadata.num_rows} rows, not {rows}"]
for column, want in dc.expected_types("clickbench", "hits").items():
    got = str(f.schema_arrow.field(column).type)
    if got != want:
        problems.append(f"{column} is {got}, not {want}")
if problems:
    sys.exit("; ".join(problems))
print(f.metadata.num_row_groups)
PY
) || die "$ds: the written file fails its footer check"

sum=$(sha256sum < "$out")
agg=$(printf '%s  hits.parquet\n' "${sum%% *}" | sha256sum)
agg=${agg%% *}
size=$(stat -c %s "$out")
if [ "$check" = 1 ]; then
  [ "$agg" = "$pinned" ] || die "$ds: aggregate sha256 $agg, pinned $pinned"
  echo "$ds: $size bytes, $groups row groups, aggregate $agg, as pinned"
  exit 0
fi
mkdir -p "$here/$ds"
mv -f "$out" "$here/$ds/hits.parquet"
echo "$ds: $size bytes, $groups row groups, aggregate $agg"
