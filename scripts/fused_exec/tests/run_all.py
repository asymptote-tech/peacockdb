"""Runs every `test_*.py` beside this file, one process per core, and fails if one of them fails.
Each process gives polars two threads, so that the processes do not crowd the cores.

A file fails by its exit code, by its own count of failed tests, or when it prints no count.
"""

import os
import pathlib
import re
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor

COUNT = re.compile(r"^(\d+) passed, (\d+) failed$", re.M)


def run(path):
    env = {**os.environ, "POLARS_MAX_THREADS": os.environ.get("POLARS_MAX_THREADS", "2")}
    done = subprocess.run([sys.executable, str(path)], stdout=subprocess.PIPE,
                          stderr=subprocess.STDOUT, text=True, env=env)
    return path.name, done.returncode, done.stdout


def failed_files(files):
    """The names of the files that fail, and the output of each file, in the order of `files`."""
    with ThreadPoolExecutor(os.cpu_count()) as pool:
        results = list(pool.map(run, files))
    failed = []
    for name, code, output in results:
        counts = COUNT.findall(output)
        if code or not counts or int(counts[-1][1]):
            failed.append(name)
    return sorted(failed), [(name, output) for name, _, output in results]


def main():
    files = sorted(pathlib.Path(__file__).parent.glob("test_*.py"))
    if not files:
        sys.exit("no fused-exec test files found")
    failed, outputs = failed_files(files)
    for name, output in outputs:
        print(f"== {name}\n{output}", end="")
    if failed:
        sys.exit(f"failed: {', '.join(failed)}")


if __name__ == "__main__":
    main()
