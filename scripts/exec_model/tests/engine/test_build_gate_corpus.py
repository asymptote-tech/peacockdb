"""The build gate on the corpus: tpcds q66 at `tp4-single` run by `AdaptiveDriver` under
`Fidelity.ENGINE` to its end has one `BuildDone` per join. Half its joins have a build lane that
never emits a batch; an event waiting for every lane's batch misses them. Needs the sf1 tables,
so it runs in dataset-matrix."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/engine/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.engine"

from ..harness import main
from ...engine.adaptive import AdaptiveDriver, BuildDone
from ...engine.node import CpuBackendSelector
from ...fidelity import Fidelity
from ...plans.engine_nodes import build
from ...plans.engine_plan import read_plans
from ...plans.engine_run import CORPUS_BUDGET
from ...plans.goldens import ROOT
from ...plans.tables import ParquetTables


def test_tpcds_q66_at_tp4_single_has_a_build_done_per_join():
    plan = read_plans(ROOT / "goldens" / "tpcds.sf1" / "tp4-single.plans.txt")["q66"]
    driver = AdaptiveDriver(plan, build(plan, ParquetTables(ROOT / "tpcds.sf1"), fidelity=Fidelity.ENGINE),
                            CpuBackendSelector(), CORPUS_BUDGET, fidelity=Fidelity.ENGINE)
    driver.run()
    done = [id(event.join) for event in driver.events if isinstance(event, BuildDone)]
    assert sorted(done) == sorted(id(join) for join in driver.joins.values()) and len(done) > 1, done


if __name__ == "__main__":
    raise SystemExit(main(globals()))
