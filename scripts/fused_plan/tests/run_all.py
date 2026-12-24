"""Runs every `test_*.py` beside this file, one process per core, and fails if one of them fails."""

import os
import pathlib
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor


def run(path):
    done = subprocess.run([sys.executable, str(path)], stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True)
    return path.name, done.returncode, done.stdout


def main():
    files = sorted(pathlib.Path(__file__).parent.glob("test_*.py"))
    if not files:
        sys.exit("no fused-plan test files found")
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        results = list(pool.map(run, files))
    for name, _, output in results:
        print(f"== {name}\n{output}", end="")
    failed = [name for name, code, _ in results if code]
    if failed:
        sys.exit(f"failed: {', '.join(failed)}")


if __name__ == "__main__":
    main()
