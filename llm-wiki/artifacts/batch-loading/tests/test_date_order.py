"""`date_order.py`: a query that the planner refuses has no scans to count, so it is left out."""

import os
import pathlib
import sys
import tempfile

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import date_order  # noqa: E402
import inputs  # noqa: E402

sys.path.insert(0, str(inputs.REPO))
sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402
from scripts.exec_model.plans.engine_plan import parse_plans  # noqa: E402

PLANS = """== q1
GpuLoadParquet: table=t, projections=[a@0], partition_groups=[[[0]]]
== q2
refused: not supported
"""


def test_planned_keeps_the_batch_set_order_and_leaves_out_refused_queries():
    plans = parse_plans(PLANS, "test")
    assert date_order.planned(plans, ["q2", "q1", "q3"]) == (["q1"], ["q2"], ["q3"])


def test_the_test_binary_must_be_the_only_candidate():
    with tempfile.TemporaryDirectory() as folder:
        deps = pathlib.Path(folder)
        for name in ("peacockdb_core-aaa", "peacockdb_core-aaa.d"):
            (deps / name).write_text("")
        os.chmod(deps / "peacockdb_core-aaa", 0o755)
        assert date_order.test_binary(deps) == deps / "peacockdb_core-aaa"
        (deps / "peacockdb_core-bbb").write_text("")
        os.chmod(deps / "peacockdb_core-bbb", 0o755)
        try:
            date_order.test_binary(deps)
        except SystemExit as refusal:
            assert "peacockdb_core-bbb" in str(refusal)
        else:
            raise AssertionError("two test binaries were accepted")


def test_duckdb_takes_the_image_extension_directory_when_it_is_set():
    old = os.environ.pop("PEACOCK_DUCKDB_EXTENSION_DIR", None)
    try:
        assert inputs.duckdb_extension_sql() == ""
        os.environ["PEACOCK_DUCKDB_EXTENSION_DIR"] = "/opt/duckdb-ext"
        assert inputs.duckdb_extension_sql() == "SET extension_directory='/opt/duckdb-ext'"
    finally:
        os.environ.pop("PEACOCK_DUCKDB_EXTENSION_DIR", None)
        if old is not None:
            os.environ["PEACOCK_DUCKDB_EXTENSION_DIR"] = old


if __name__ == "__main__":
    raise SystemExit(main(globals()))
