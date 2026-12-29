"""The resident memory of the executor's process, sampled while a pass runs, and a guard that stops
the process above a limit. The process takes a name that a CPU VM's idle watcher counts as a test
(`scripts/nebius/idle_watch.py`)."""

import ctypes
import os
import sys
import threading
import time

PAGE = os.sysconf("SC_PAGE_SIZE")
#: Seconds between two samples.
PERIOD = 0.05
#: The exit code of a run that the guard stops.
STOPPED = 3
PROCESS_NAME = "fused_exec"
#: `prctl`'s option that sets the name of the calling thread, the process's name for `ps`.
PR_SET_NAME = 15


def name_process():
    ctypes.CDLL(None, use_errno=True).prctl(PR_SET_NAME, PROCESS_NAME.encode(), 0, 0, 0)


def rss():
    with open("/proc/self/statm") as f:
        return int(f.read().split()[1]) * PAGE


class Watch:
    """`start` begins a pass, and `peak` gives its highest resident bytes. Above `limit` bytes the
    process ends with `STOPPED`, and says so with `where`, the place in the run."""

    def __init__(self, limit=None, period=PERIOD):
        self.limit, self.period = limit, period
        self.where = None
        self.highest = self.overall = 0
        self._thread = threading.Thread(target=self._sample, daemon=True)
        self._thread.start()

    def start(self):
        self.highest = rss()

    def peak(self):
        self._take(rss())
        return self.highest

    def _take(self, now):
        self.highest = max(self.highest, now)
        self.overall = max(self.overall, now)
        if self.limit is not None and now > self.limit:
            print(f"fused_exec: {now / 2**30:.2f} GiB resident is over the limit of "
                  f"{self.limit / 2**30:.2f} GiB in {self.where or 'the run'}; the run stops", file=sys.stderr, flush=True)
            os._exit(STOPPED)

    def _sample(self):
        while True:
            self._take(rss())
            time.sleep(self.period)
