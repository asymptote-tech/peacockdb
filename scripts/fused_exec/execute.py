#!/usr/bin/env python3
"""Run the fused plan of one benchmark over its data, and write the outputs. `--help` gives the
options, and llm-wiki/build-test.md, "Fused-plan executor runs", the steps.

It refuses a set that does not meet its pin. It writes the answers and statuses beside the goldens
(`testdata/goldens/<ds>.sf<N>/fused-exec-*`), and the sizes and comparison to
`llm-wiki/artifacts/fused-exec/`. Each query and pass also goes to `<ds>.partial/` there as it
ends, which `--resume` reads.
"""

import argparse
import hashlib
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import time

if __name__ == "__main__":
    # pyarrow's mimalloc pool gives freed pages back at once, so a pass's peak is what it holds.
    os.environ.setdefault("MIMALLOC_PURGE_DELAY", "0")
    HERE = os.path.dirname(os.path.abspath(__file__))
    sys.path[1:1] = [os.path.join(HERE, "..", "fused_plan"), os.path.join(HERE, "..", "..")]

import polars as pl  # noqa: E402
import pyarrow as pa  # noqa: E402

import trees  # noqa: E402
from answer_text import render_answers  # noqa: E402
from chunks import file_types  # noqa: E402
from engine import Batch  # noqa: E402
from exec_report import write_comparison  # noqa: E402
from outputs import (PassFigures, pass_line, query_sizes, read_passes, read_statuses,  # noqa: E402
                     sizes_head, statuses_text)
from recorded import recorded as recorded_queries  # noqa: E402
from schemas import sf1_match  # noqa: E402
from text import parse  # noqa: E402
from watch import Watch, name_process, rss  # noqa: E402
from widths import GROUP_ROWS, Widths  # noqa: E402

PLANS = trees.REPO / "llm-wiki" / "artifacts" / "fused-plan"
ARTIFACTS = trees.REPO / "llm-wiki" / "artifacts" / "fused-exec"
GOLDENS = trees.REPO / "testdata" / "goldens"
FETCH = trees.REPO / "scripts" / "env" / "fetch-datasets.sh"


def paths(dataset, out=None):
    """Where the outputs of a benchmark go: the committed files, or files in `out`."""
    sf = trees.SF[dataset]
    goldens = out or GOLDENS / f"{dataset}.sf{sf}"
    artifacts = out or ARTIFACTS
    return {"result": goldens / "fused-exec-result.txt", "status": goldens / "fused-exec-status.tsv",
            "sizes": artifacts / f"{dataset}.sizes.txt", "comparison": artifacts / f"{dataset}.txt"}


def verify(data_set, data_dir):
    """`fetch-datasets.sh --verify` over `<data_dir>/<data_set>`: its files meet their pin."""
    done = subprocess.run([str(FETCH), "--data-dir", str(data_dir), "--verify", data_set],
                          capture_output=True, text=True)
    if done.returncode:
        sys.exit(f"execute.py: {data_set} does not meet its pin: {done.stderr.strip()}")
    print(done.stdout.strip(), file=sys.stderr, flush=True)


def host(seconds, base_rss, resumed=False):
    """The values of the `run` line: the run, and the host that it ran on. The seconds of a
    resumed run are the sum of its passes."""
    with open("/proc/meminfo") as f:
        ram = next(int(line.split()[1]) * 1024 for line in f if line.startswith("MemTotal:"))
    return {"seconds": f"{seconds:.1f}", "threads": pl.thread_pool_size(), "cores": os.cpu_count(),
            "ram": ram, "polars": pl.__version__, "pyarrow": pa.__version__, "base_rss": base_rss,
            "resumed": int(resumed)}


def _put(path, text):
    """`text` in `path` whole, or not at all."""
    staged = path.with_name(path.name + ".tmp")
    staged.write_text(text)
    staged.replace(path)


def fingerprint(text):
    """The sha256 of a plan text, and of the code of the executor and of the fused-plan script that
    it imports. A run's folder of outputs so far starts with this line."""
    code = hashlib.sha256()
    here = pathlib.Path(__file__).parent
    for path in sorted([*here.glob("*.py"), *(here.parent / "fused_plan").glob("*.py")]):
        code.update(path.read_bytes())
    return f"plan={hashlib.sha256(text.encode()).hexdigest()} executor={code.hexdigest()}\n"


class Partial:
    """The outputs of a run so far, in a folder beside the sizes. It has the answer and the sizes of
    each query that is done, and the `pass` line of each pass that ended. A query's answer is
    written last, so a run that stops in a write leaves that query undone. `run.txt` names the plan
    and the executor."""

    def __init__(self, out):
        self.folder = out["sizes"].with_name(out["sizes"].name.replace(".sizes.txt", ".partial"))

    def start(self, text):
        shutil.rmtree(self.folder, ignore_errors=True)
        self.folder.mkdir(parents=True)
        _put(self.folder / "run.txt", fingerprint(text))

    def add(self, name, answer, sizes):
        _put(self.folder / f"{name}.sizes", sizes)
        _put(self.folder / f"{name}.answer", answer)

    def add_pass(self, number, line):
        _put(self.folder / f"pass-{number}.txt", line + "\n")

    def read(self, text):
        """`(answers, sizes, pass lines)` of the queries and passes that are done, by the plan
        `text` and this executor."""
        if not self.folder.is_dir():
            sys.exit(f"execute.py: nothing to resume: no {self.folder}")
        run = self.folder / "run.txt"
        if not run.exists() or run.read_text() != fingerprint(text):
            sys.exit(f"execute.py: {self.folder} is of another plan or executor; remove it, or run "
                     f"without --resume")
        names = [p.stem for p in self.folder.glob("*.answer")]
        answers = {n: (self.folder / f"{n}.answer").read_text() for n in names}
        sizes = {n: (self.folder / f"{n}.sizes").read_text() for n in names}
        passes = sorted(self.folder.glob("pass-*.txt"), key=lambda p: int(p.stem[5:]))
        return answers, sizes, "".join(p.read_text() for p in passes)


def execute(dataset, sf, text, recorded, files, widths, out, copies=None, watch=None, only=None,
            resume=False, log=None):
    """Run the plan `text`, and write the answers, the statuses and the sizes to the paths `out`.
    With `resume`, the queries that the folder of a stopped run has are not run again."""
    started, base_rss = time.perf_counter(), rss()
    partial = Partial(out)
    answers, sizes, kept = partial.read(text) if resume else ({}, {}, "")
    if not resume:
        partial.start(text)
    kept = read_passes(kept)[0]
    planned = [name for c in parse(text).clusters for name in c.queries]
    left = {n for n in planned if (only is None or n in only) and n not in answers}
    batch = Batch(text, recorded, files, widths, file_types(files), copies, watch, left, log)

    def done(name, result):
        schema, frame = result.answer
        result.answer = None
        answers[name] = render_answers(dataset, {name: (schema, frame)})
        sizes[name] = query_sizes(name, recorded[name], result)
        partial.add(name, answers[name], sizes[name])

    passes, ran = list(kept), []

    def ended(one):
        """A pass that the stopped run ended keeps its figures."""
        ran.append(one)
        if len(ran) > len(kept):
            passes.append(PassFigures(one.cluster, one.number, one.table, one.chunks, one.seconds,
                                      one.peak_rss))
            partial.add_pass(len(ran), pass_line(passes[-1]))

    batch.run(done, ended)
    names = sorted(answers, key=trees.number)
    for path in out.values():
        path.parent.mkdir(parents=True, exist_ok=True)
    out["result"].write_text("".join(answers[n] for n in names))
    known = read_statuses(out["status"].read_text()) if out["status"].exists() else {}
    out["status"].write_text(statuses_text(names, known))
    # A resumed run also ran again the passes that it keeps from the stopped run.
    seconds = sum(p.seconds for p in passes) if resume else time.perf_counter() - started
    out["sizes"].write_text(sizes_head(dataset, sf, passes, host(seconds, base_rss, resume))
                            + "".join(sizes[n] for n in names))
    shutil.rmtree(partial.folder)


def merge(out, some, names):
    """The sections of `names` from the outputs `some` in place of theirs in the outputs `out`. The
    `pass` and `run` lines of `out` stay, and the statuses of `names` are `unverified`."""
    for key in ("result", "sizes"):
        head, _, _ = ("\n" + out[key].read_text()).partition("\n== ")
        sections = dict(trees.sections(out[key].read_text()))
        sections |= {n: b for n, b in trees.sections(some[key].read_text()) if n in names}
        body = "".join(f"== {n}\n{sections[n]}" for n in sorted(sections, key=trees.number))
        out[key].write_text((head[1:] + "\n" if head[1:] else "") + body)
    known = read_statuses(out["status"].read_text())
    out["status"].write_text(statuses_text(sorted(known, key=trees.number),
                                           {n: s for n, s in known.items() if n not in names}))


def merged(out, names, run):
    """`run(paths)` writes the outputs of the queries `names` to a folder of its own. Their sections
    then go into the outputs `out`, and the folder goes."""
    scratch = pathlib.Path(tempfile.mkdtemp(prefix="fused-exec-merge-"))
    try:
        some = {key: scratch / path.name for key, path in out.items()}
        run(some)
        merge(out, some, names)
    finally:
        shutil.rmtree(scratch)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0].split(". `")[0] + ".")
    parser.add_argument("dataset", choices=trees.DATASETS)
    parser.add_argument("--max-rss", type=float, help="GiB of resident memory that stop the run")
    parser.add_argument("--resume", action="store_true",
                        help="run the queries that a stopped run left in <ds>.partial/")
    parser.add_argument("--only", help="queries to run alone, by name, comma separated, with the "
                                       "chunks of the whole plan")
    parser.add_argument("--out", help="the folder, inside the tree, of the outputs of --only")
    parser.add_argument("--merge", action="store_true",
                        help="put the sections of the --only queries into the committed files")
    args = parser.parse_args(argv)
    if args.only and bool(args.out) == args.merge:
        parser.error("--only takes --out or --merge: a run of some queries writes no whole file")
    if not args.only and (args.out or args.merge):
        parser.error("--out and --merge take the queries of --only")
    if args.resume and args.merge:
        parser.error("--resume and --merge do not go together: a merge runs in a folder of its own")
    if args.max_rss is not None and args.max_rss <= 0:
        parser.error("--max-rss takes more than 0 GiB")
    dataset, sf = args.dataset, trees.SF[args.dataset]
    text = (PLANS / f"{dataset}.txt").read_text()
    only = set(args.only.split(",")) if args.only else None
    planned = {name for c in parse(text).clusters for name in c.queries}
    if only and only - planned:
        parser.error(f"the plan of {dataset} has no query {', '.join(sorted(only - planned))}")
    name_process()
    folder = trees.REPO / "testdata" / f"{dataset}.sf{sf}"
    verify(folder.name, folder.parent)
    tables = sorted({one.table for c in parse(text).clusters for one in c.passes})
    files = {t: folder / f"{t}.parquet" for t in tables}
    recorded = recorded_queries(dataset)
    widths = Widths([s for q in trees.recorded_queries(dataset).values() for s in q.scans],
                    GROUP_ROWS, trees.measured(dataset))
    copies = {name: sf1_match(dataset, name, r.root) for name, r in recorded.items()}
    watch = Watch(int(args.max_rss * 2**30) if args.max_rss else None)

    def run(out):
        execute(dataset, sf, text, recorded, files, widths, out, copies, watch, only, args.resume,
                lambda line: print(line, file=sys.stderr, flush=True))
    out = paths(dataset, args.out and pathlib.Path(args.out))
    if args.merge:
        merged(out, only, run)
    else:
        run(out)
    if not args.out:
        write_comparison(dataset)
    print(f"wrote {', '.join(str(p) for p in out.values() if p.exists())}")


if __name__ == "__main__":
    main()
