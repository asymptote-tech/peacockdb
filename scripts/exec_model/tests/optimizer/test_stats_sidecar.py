"""The committed exact statistics sidecars against the generated sf1 datasets: the reader serves
every column each lists. The recount, byte for byte, is the engine's (`peacockdb-core`,
`stats::tests::recount`); this holds the prototype's reader to the same files. Needs
`testdata/{tpch,tpcds}.sf1`; pbench's tables are committed.
"""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

import json

from ..harness import main
from ..plans.test_engine_answers import ROOT
from ...optimizer.stats import Statistics


def _served_test(bench: str):
    def test():
        directory = ROOT / f"{bench}.sf1"
        stats = Statistics(directory)
        tables = json.loads((ROOT / "stats" / f"{bench}.sf1.json").read_text())["tables"]
        assert sorted(tables) == sorted(p.stem for p in directory.glob("*.parquet"))
        for table, entry in tables.items():
            assert stats.rows(table) == entry["fingerprint"]["rows"]
            for column in entry["columns"]:
                served = stats.column(table, column)
                assert served.low is None or served.low <= served.high, (table, column)
            for key in entry.get("composite", []):
                assert stats.composite_ndv(table, reversed(key["columns"])) == key["ndv"]

    test.__name__ = f"test_every_column_of_the_{bench}_sidecar_is_served"
    return test


for _bench in ("tpch", "tpcds", "pbench"):
    _test = _served_test(_bench)
    globals()[_test.__name__] = _test

if __name__ == "__main__":
    raise SystemExit(main(globals()))
