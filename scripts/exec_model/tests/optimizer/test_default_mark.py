"""The default mark: an estimate carries the predicates it holds at a default selectivity, up
through every node above, and a measured one carries none, a measured overlay standing in for the
node it covers; a `LIKE` read from a column's sample is no default; and a relation's defaults
scaled together, as q20's third condition asks."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

from dataclasses import replace

import pandas as pd
import pyarrow as pa

from ..harness import main
from .test_cardinality import dataset
from ...optimizer.cardinality import estimator, measured
from ...optimizer.estimator import DEFAULT
from ...optimizer.samples import Samples
from ...plans.engine_plan import parse_plans

TABLES = {
    "part": pa.table({"pk": list(range(100)), "name": [f"forest {i}" if i < 5 else f"green {i}" for i in range(100)],
                      "size": [i % 10 for i in range(100)]}),
    "supply": pa.table({"sk": [i % 100 for i in range(1000)]}),
}
PART = ("GpuLoadParquet: table=part, projections=[pk@0, name@1, size@2], partition_groups=[[[0]]], lanes=1, "
        "batches=multiple, schema=[pk:Int64, name:Utf8, size:Int64]")
SUPPLY = ("GpuLoadParquet: table=supply, projections=[sk@0], partition_groups=[[[0]]], lanes=1, "
          "batches=multiple, schema=[sk:Int64]")


def plan_of(predicate: str):
    return parse_plans(f"""== q
GpuUnload
  GpuHashJoin: join_type=Inner, on=[(pk@0, sk@0)], projection=[sk@1], lanes=1, batches=multiple, schema=[sk:Int64]
    GpuFilter: predicate={predicate}, projection=[pk@0], lanes=1, batches=multiple, schema=[pk:Int64]
      {PART}
    {SUPPLY}
""", "test")["q"]


def nodes(plan):
    """Unload, join, filter, part's scan, supply's scan."""
    join = plan.children[0]
    return plan, join, join.children[0], join.children[0].children[0], join.children[1]


def test_a_default_selectivity_marks_its_filter_and_every_node_above():
    plan = plan_of("name@1 LIKE forest%")
    found = estimator(plan, dataset(tables=TABLES)).estimates
    unload, join, filtered, part, supply = (found[id(node)] for node in nodes(plan))
    assert filtered.rows == 100 * DEFAULT
    assert filtered.defaults == join.defaults == unload.defaults == ("name LIKE 'forest%'",)
    assert part.defaults == supply.defaults == ()


def test_a_selectivity_the_statistics_speak_to_marks_nothing():
    plan = plan_of("size@2 = 3")
    found = estimator(plan, dataset(tables=TABLES)).estimates
    assert all(found[id(node)].defaults == () for node in nodes(plan))


def test_a_measured_estimate_carries_no_mark():
    plan = plan_of("name@1 LIKE forest%")
    filtered = estimator(plan, dataset(tables=TABLES)).estimates[id(plan.children[0].children[0])]
    assert measured(filtered, [pd.DataFrame({"pk": range(5)})], None).defaults == ()


def test_a_measured_estimate_skips_a_lane_that_got_nothing():
    plan = plan_of("name@1 LIKE forest%")
    filtered = estimator(plan, dataset(tables=TABLES)).estimates[id(nodes(plan)[2])]
    lanes = [None, pd.DataFrame({"pk": [1, 2, None]}), None, pd.DataFrame({"pk": [7]})]
    found = measured(filtered, lanes, None)
    assert found.rows == 4 and found.columns[0].null_share == 0.25 and found.columns[0].ndv == 3
    assert measured(filtered, [None, None], None).rows == 0


def test_a_measured_overlay_stands_in_for_its_node_and_clears_the_mark_above():
    plan = plan_of("name@1 LIKE forest%")
    unload, join, filtered, _, _ = nodes(plan)
    planned = estimator(plan, dataset(tables=TABLES)).estimates[id(filtered)]
    overlay = {id(filtered): replace(planned, rows=5.0, defaults=())}
    found = estimator(plan, dataset(tables=TABLES), overlay=overlay).estimates
    assert found[id(filtered)].rows == 5.0 and found[id(join)].rows == 50.0
    assert found[id(filtered)].defaults == found[id(join)].defaults == found[id(unload)].defaults == ()


def test_a_sampled_like_is_its_share_of_the_sample_and_no_default():
    samples = Samples.parse("== part.name null_ppm=250000\nforest 1\ngreen 2\ngreen 3\n\\N\n")
    plan = plan_of("name@1 LIKE forest%")
    found = estimator(plan, dataset(tables=TABLES), samples=samples).estimates
    filtered = found[id(plan.children[0].children[0])]
    assert abs(filtered.rows - 100 * (1 / 3) * 0.75) < 1e-9 and filtered.defaults == ()
    negated = plan_of("name@1 NOT LIKE forest%")
    found = estimator(negated, dataset(tables=TABLES), samples=samples).estimates
    assert abs(found[id(negated.children[0].children[0])].rows - 100 * (2 / 3) * 0.75) < 1e-9


def test_a_sample_no_value_matches_still_keeps_one_in_two_thousand_and_forty_eight():
    samples = Samples.parse("== part.name null_ppm=0\ngreen 2\n")
    plan = plan_of("name@1 LIKE forest%")
    found = estimator(plan, dataset(tables=TABLES), samples=samples).estimates
    assert found[id(plan.children[0].children[0])].rows == 100 / 2048


def test_scaled_defaults_scale_every_default_of_the_nodes_named_at_most_to_one():
    plan = plan_of("name@1 LIKE forest%")
    filtered = plan.children[0].children[0]
    for factor, rows in ((0.1, 100 * DEFAULT / 10), (10, 100.0)):
        found = estimator(plan, dataset(tables=TABLES), scaled=(frozenset({id(filtered)}), factor)).estimates
        assert abs(found[id(filtered)].rows - rows) < 1e-9, (factor, found[id(filtered)].rows)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
