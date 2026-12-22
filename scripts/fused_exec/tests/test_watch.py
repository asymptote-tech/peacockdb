"""`watch.py`: the peak of a pass, and the guard that stops a run over its limit."""

import subprocess
import sys

import support
from harness import main
from watch import PROCESS_NAME, STOPPED, Watch, rss


def test_the_peak_of_a_pass_holds_what_it_allocated():
    watch = Watch()
    watch.start()
    block = bytearray(64 << 20)
    block[::4096] = b"x" * len(block[::4096])
    assert watch.peak() >= rss() - (1 << 20) and watch.peak() > 64 << 20


def test_a_run_over_its_limit_stops_with_its_own_code():
    code = (f"import sys; sys.path.insert(0, {str(support.SCRIPTS / 'fused_exec')!r})\n"
            "import time, watch\n"
            "w = watch.Watch(limit=watch.rss() + (32 << 20), period=0.01)\n"
            "block = bytearray(256 << 20); block[::4096] = b'x' * len(block[::4096])\n"
            "time.sleep(1)\n")
    done = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert done.returncode == STOPPED and "over the limit" in done.stderr


def test_the_guard_names_where_the_run_is():
    code = (f"import sys; sys.path.insert(0, {str(support.SCRIPTS / 'fused_exec')!r})\n"
            "import time, watch\n"
            "w = watch.Watch(limit=watch.rss() + (32 << 20), period=0.01)\n"
            "w.where = 'cluster 1 pass 2 lineitem, chunk 3 of 12, line q1/0'\n"
            "block = bytearray(256 << 20); block[::4096] = b'x' * len(block[::4096])\n"
            "time.sleep(1)\n")
    done = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert done.returncode == STOPPED, done.stderr
    assert "in cluster 1 pass 2 lineitem, chunk 3 of 12, line q1/0" in done.stderr, done.stderr


def test_the_process_takes_the_name_that_the_cpu_idle_watcher_counts_as_a_test():
    code = (f"import sys; sys.path.insert(0, {str(support.SCRIPTS / 'fused_exec')!r})\n"
            "import watch\n"
            "watch.name_process()\n"
            "print(open('/proc/self/comm').read().strip())\n")
    done = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert done.stdout.strip() == PROCESS_NAME, done
    sys.path.insert(0, str(support.SCRIPTS / "nebius"))
    import idle_watch
    assert idle_watch.matches([PROCESS_NAME], idle_watch.CPU_TEST_NAMES)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
