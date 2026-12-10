"""One statistics sidecar whatever the embeddings: tpch sf1 generated with `--embeddings
external`, counted by `peacockdb analyze --exact`, gives the committed
`testdata/stats/tpch.sf1.json` byte for byte. The synthetic default is the engine's own recount
(`stats::tests::recount`).

Generates the dataset in a temp dir — a minute or two, and about 1.5 GB while it runs — so it is
run by hand, on a host with the embeddings cache (`testdata/fetch_embeddings.sh`), the pinned
DuckDB the generator uses (`DUCKDB`, or `duckdb` on the PATH) and the CLI, named by
`PEACOCK_CLI`. Where the cache or the CLI is absent it fails saying so. `PEACOCK_EMBEDDINGS_CACHE`
names a cache kept outside the tree.
"""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

import os
import pathlib
import subprocess
import sys
import tempfile

from ..harness import main
from ..plans.test_engine_answers import ROOT

CACHE = pathlib.Path(os.environ.get("PEACOCK_EMBEDDINGS_CACHE", ROOT / "embeddings-cache"))
#: what `generate_testdata.sh --embeddings external` reads at sf1
SOURCES = ("deep_base.sf1.fbin", "glove.6B.100d.txt")


def run(command: list) -> None:
    done = subprocess.run([str(c) for c in command], capture_output=True, text=True,
                          env=os.environ | {"PYTHON": sys.executable})
    assert done.returncode == 0, f"{' '.join(map(str, command))} failed:\n{done.stdout[-2000:]}{done.stderr[-2000:]}"


def test_tpch_with_external_embeddings_gives_the_committed_sidecar():
    missing = [s for s in SOURCES if not (CACHE / s).exists()]
    assert not missing, (f"no {missing} in {CACHE}: run testdata/fetch_embeddings.sh, "
                         f"or name the cache with PEACOCK_EMBEDDINGS_CACHE")
    cli = os.environ.get("PEACOCK_CLI")
    assert cli and pathlib.Path(cli).is_file(), "name the built `peacockdb` binary with PEACOCK_CLI"
    with tempfile.TemporaryDirectory() as scratch:
        # The generator writes beside itself and reads the cache from there, so a linked copy
        # of it in `scratch` keeps the tree's own testdata/tpch.sf1 untouched.
        testdata = pathlib.Path(scratch) / "testdata"
        testdata.mkdir()
        (testdata / "generate_testdata.sh").symlink_to(ROOT / "generate_testdata.sh")
        (testdata / "embeddings-cache").symlink_to(CACHE.resolve(), target_is_directory=True)
        run([testdata / "generate_testdata.sh", "--bench", "tpch", "--embeddings", "external"])
        counted = pathlib.Path(scratch) / "tpch.sf1.json"
        run([cli, "analyze", testdata / "tpch.sf1", "--exact", "--composites",
             ROOT / "stats" / "tpch.composites", "--out", counted])
        assert counted.read_bytes() == (ROOT / "stats" / "tpch.sf1.json").read_bytes()


if __name__ == "__main__":
    raise SystemExit(main(globals()))
