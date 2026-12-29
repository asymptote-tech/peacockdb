"""`run.sh`: the command of one benchmark's run, with its threads and its memory limit from the
host, and the refusal of an unknown benchmark. A copy of `run.sh` in a tree of fakes links a set
that the data dir holds, and fetches one that it lacks."""

import os
import pathlib
import shutil
import subprocess
import tempfile
import time

import support
from harness import main

RUN = support.SCRIPTS / "fused_exec" / "run.sh"


def dry(*args, env=None):
    return subprocess.run(["bash", str(RUN), "--dry-run", *args], capture_output=True, text=True,
                          env={**os.environ, **(env or {})})


def test_the_threads_and_the_memory_limit_come_from_the_host():
    with open("/proc/meminfo") as f:
        kib = next(int(line.split()[1]) for line in f if line.startswith("MemTotal:"))
    env = {k: v for k, v in os.environ.items() if k != "POLARS_MAX_THREADS"}
    done = subprocess.run(["bash", str(RUN), "--dry-run", "tpcds"], capture_output=True, text=True,
                          env=env)
    assert done.returncode == 0, done.stderr
    assert done.stdout.split() == [
        "env", f"POLARS_MAX_THREADS={len(os.sched_getaffinity(0))}", str(support.REPO / "scripts/build-test.sh"),
        "--pass-env", "POLARS_MAX_THREADS", "--", "python3", "scripts/fused_exec/execute.py",
        "tpcds", "--max-rss", str(kib // 1048576 - 8)]


def test_the_options_keep_their_own_memory_limit_and_threads():
    done = dry("clickbench", "--max-rss", "20", "--resume", env={"POLARS_MAX_THREADS": "4"})
    assert done.stdout.split()[1] == "POLARS_MAX_THREADS=4"
    assert done.stdout.split()[-4:] == ["clickbench", "--max-rss", "20", "--resume"]
    assert dry("tpch", "--max-rss=20").stdout.split()[-2:] == ["tpch", "--max-rss=20"]


FAKE = """#!/usr/bin/env bash
printf '%s\\n' "$*" >> "$(dirname "$0")/{name}.calls"
"""


def fake_tree():
    """A tree with `run.sh`, and fakes of `build-test.sh` and `fetch-datasets.sh` that record
    their arguments."""
    tree = pathlib.Path(tempfile.mkdtemp(prefix="run-sh-"))
    for path, name in (("scripts/build-test.sh", "build-test"),
                       ("scripts/env/fetch-datasets.sh", "fetch-datasets")):
        (tree / path).parent.mkdir(parents=True, exist_ok=True)
        (tree / path).write_text(FAKE.format(name=name))
        (tree / path).chmod(0o755)
    (tree / "scripts/fused_exec").mkdir()
    shutil.copy(RUN, tree / "scripts/fused_exec/run.sh")
    (tree / "testdata").mkdir()
    return tree


def started(tree, data, *args):
    done = subprocess.run(["bash", str(tree / "scripts/fused_exec/run.sh"), "tpch", *args],
                          capture_output=True, text=True,
                          env={**os.environ, "PEACOCK_DATA_DIR": str(data)})
    assert done.returncode == 0, done.stderr
    log = tree / ".home-img/fused-exec-tpch.log"
    for _ in range(200):
        if log.exists() and "run.sh: exit " in log.read_text():
            break
        time.sleep(0.05)
    return done, (tree / "scripts/build-test.calls").read_text()


def test_the_log_keeps_the_stopped_run_and_ends_in_the_exit_code():
    tree, data = fake_tree(), pathlib.Path(tempfile.mkdtemp())
    (data / "tpch.sf40").mkdir()
    (tree / "scripts/build-test.sh").write_text(FAKE.format(name="build-test") + "echo stopped\nexit 3\n")
    (tree / ".home-img").mkdir()
    log = tree / ".home-img/fused-exec-tpch.log"
    log.write_text("the stopped run\n")
    started(tree, data, "--resume")
    assert log.read_text().splitlines() == ["the stopped run", "stopped", "run.sh: exit 3"]


def test_a_link_to_no_set_is_replaced_by_the_set_of_the_data_dir():
    tree, data = fake_tree(), pathlib.Path(tempfile.mkdtemp())
    (data / "tpch.sf40").mkdir()
    (tree / "testdata/tpch.sf40").symlink_to(data / "gone")
    started(tree, data)
    assert os.readlink(tree / "testdata/tpch.sf40") == str(data / "tpch.sf40")


def test_a_link_to_no_set_with_no_set_in_the_data_dir_is_refused():
    tree, data = fake_tree(), pathlib.Path(tempfile.mkdtemp())
    (tree / "testdata/tpch.sf40").symlink_to(data / "gone")
    done = subprocess.run(["bash", str(tree / "scripts/fused_exec/run.sh"), "tpch"],
                          capture_output=True, text=True,
                          env={**os.environ, "PEACOCK_DATA_DIR": str(data)})
    assert done.returncode == 2 and "which does not exist" in done.stderr, done
    assert not (tree / "scripts/env/fetch-datasets.calls").exists()
    assert not (tree / "scripts/build-test.calls").exists()


def test_a_host_of_8_gib_or_less_is_refused():
    meminfo = pathlib.Path(tempfile.mkdtemp()) / "meminfo"
    meminfo.write_text(f"MemTotal:       {8 * 1048576} kB\n")
    done = dry("tpch", env={"PEACOCK_MEMINFO": str(meminfo)})
    assert done.returncode == 2 and "8 GiB of RAM leave no room for the run" in done.stderr


def test_a_set_that_the_data_dir_holds_is_linked_and_not_fetched():
    tree, data = fake_tree(), pathlib.Path(tempfile.mkdtemp())
    (data / "tpch.sf40").mkdir()
    done, calls = started(tree, data)
    link = tree / "testdata/tpch.sf40"
    assert link.is_symlink() and os.readlink(link) == str(data / "tpch.sf40")
    assert not (tree / "scripts/env/fetch-datasets.calls").exists()
    assert "-- python3 scripts/fused_exec/execute.py tpch --max-rss " in calls, calls
    assert str(tree / ".home-img/fused-exec-tpch.log") in done.stdout


def test_a_set_that_the_data_dir_lacks_is_fetched_into_testdata():
    tree = fake_tree()
    started(tree, pathlib.Path(tempfile.mkdtemp()))
    assert (tree / "scripts/env/fetch-datasets.calls").read_text() == \
        f"--data-dir {tree / 'testdata'} tpch.sf40\n"
    assert not (tree / "testdata/tpch.sf40").exists()


def test_an_unknown_benchmark_is_refused():
    done = dry("tpch.sf40")
    assert done.returncode == 2 and "tpch, tpcds or clickbench" in done.stderr


if __name__ == "__main__":
    raise SystemExit(main(globals()))
