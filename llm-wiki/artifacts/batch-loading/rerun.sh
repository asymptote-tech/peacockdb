#!/usr/bin/env bash
# Runs the tests and every script, and compares each output with its committed copy.
# DuckDB's times depend on the host, so a difference in duckdb_modes.txt is printed, not counted.
set -euo pipefail
cd "$(dirname "$0")"
fresh=$(mktemp -d)
trap 'rm -rf "$fresh"' EXIT
status=0
for t in tests/test_*.py; do
  echo "== $t"
  python3 "$t" || status=1
done
for script in times read_model load_parts reuse execution simulator/run chainq ladder date_order duckdb_modes; do
  name=$(basename "$script")
  [ "$name" = run ] && name=simulator
  echo "== $script.py"
  python3 "$script.py" > "$fresh/$name.txt" || status=1
  if ! diff -u "out/$name.txt" "$fresh/$name.txt"; then
    [ "$name" = duckdb_modes ] || status=1
  fi
done
python3 check_report.py || status=1
exit $status
