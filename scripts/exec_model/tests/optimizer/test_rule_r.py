"""Rule R (`rule_r.py`) over toy tables: when a cluster is ordered and when it keeps the plan's
order, the first lack it names and the sets asked and not counted; a measured overlay read by the
order and by both plans the guard prices. The guard and q20's conditions are held on the corpus,
`test_rule_r_corpus.py`."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

import json
from dataclasses import replace
import pathlib
import tempfile

import pyarrow as pa
import pyarrow.parquet as pq

from ..harness import main
from ...optimizer.cardinality import estimator
from ...optimizer.cost import plan_cost
from ...optimizer.multijoin import named, numbered
from ...optimizer.rule_r import Condition, RuledStatistics, ordering
from ...optimizer.stages import render_ordered
from ...optimizer.stats import FORMAT, Statistics, fingerprint
from ...plans.engine_plan import parse_plans

N = 1000
TABLES = {
    # c and d: 97 × 89 combinations over 1,000 rows, more than the rows, so the set is unknown
    "fact": pa.table({"c": [i % 97 for i in range(N)], "d": [i % 89 for i in range(N)],
                      "k": [i % 10 for i in range(N)]}),
    "dim": pa.table({"c": [i % 97 for i in range(N)], "d": [i % 89 for i in range(N)]}),
    "small": pa.table({"k": list(range(10)), "v": [f"v{i}" for i in range(10)]}),
    "sets": pa.table({
        "a": [i % 10 for i in range(N)], "b": [i % 20 for i in range(N)],
        # 990 values of 1,000 rows: a key within the slack
        "g": [i if i < 990 else 0 for i in range(N)],
        # a key of the rows it does not leave NULL
        "h": [None if i < 100 else i for i in range(N)],
        "c": [i % 97 for i in range(N)], "f": [i // 97 for i in range(N)], "d": [i % 89 for i in range(N)]}),
}


def dataset(composite: dict[str, list[list[str]]] | None = None, dropped: tuple[tuple[str, str], ...] = ()):
    """`TABLES` with a sidecar that counts `composite` and leaves out the `dropped` columns."""
    root = pathlib.Path(tempfile.mkdtemp())
    directory = root / "toy.sf1"
    directory.mkdir()
    sidecar = {}
    for name, table in TABLES.items():
        pq.write_table(table, directory / f"{name}.parquet")
        frame = table.to_pandas()
        sidecar[name] = {
            "fingerprint": fingerprint(pq.read_metadata(directory / f"{name}.parquet")),
            "columns": {c: {"ndv": int(frame[c].nunique()), "method": "exact"} for c in frame
                        if (name, c) not in dropped},
            "composite": [{"columns": k, "ndv": len(frame[k].dropna().drop_duplicates()), "method": "exact"}
                          for k in (composite or {}).get(name, [])]}
    (root / "stats").mkdir()
    (root / "stats" / "toy.sf1.json").write_text(json.dumps({"format": FORMAT, "tables": sidecar}))
    return Statistics(directory)


def scan(table, columns, types=None):
    projections = ", ".join(f"{c}@{i}" for i, c in enumerate(columns))
    schema = ", ".join(f"{c}:{(types or {}).get(c, 'Int64')}" for c in columns)
    return (f"GpuLoadParquet: table={table}, projections=[{projections}], partition_groups=[[[0]]], "
            f"lanes=1, batches=multiple, schema=[{schema}]")


def plan(small_filter: str | None = None, outer_keys: str = "(c@0, c@0), (d@1, d@1)", k: str = "k@4",
         fact_c: str | None = None):
    """dim ⋈ (small ⋈ fact), the outer join on `outer_keys`, small filtered by `small_filter`; the
    inner join passes on fact's c and d and `k`, fact's or small's; fact's c computed as `fact_c`."""
    fact = scan("fact", ["c", "d", "k"])
    if fact_c is not None:
        fact = (f"GpuProject: exprs=[{fact_c} as c, d@1, k@2], lanes=1, batches=multiple, "
                f"schema=[c:Int64, d:Int64, k:Int64]\n        {fact}")
    small = scan("small", ["k", "v"], {"v": "Utf8"})
    if small_filter is not None:
        small = (f"GpuFilter: predicate={small_filter}, projection=[k@0, v@1], lanes=1, batches=multiple, "
                 f"schema=[k:Int64, v:Utf8]\n        {small}")
    return parse_plans(f"""== q
GpuUnload
  GpuHashJoin: join_type=Inner, on=[{outer_keys}], projection=[k@4], lanes=1, batches=multiple, schema=[k:Int64]
    {scan("dim", ["c", "d"])}
    GpuHashJoin: join_type=Inner, on=[(k@0, k@2)], projection=[c@2, d@3, {k}], lanes=1, batches=multiple, schema=[c:Int64, d:Int64, k:Int64]
      {small}
      {fact}
""", "test")["q"]


# -- rule 3, a set of one table's keys -------------------------------------------------------

def test_a_counted_set_is_its_count():
    stats = RuledStatistics(dataset({"sets": [["c", "d"]]}))
    assert stats.resolved("sets", ["d", "c"]) == ("counted", N)


def test_a_set_holding_a_key_within_the_slack_is_a_key_of_the_rows():
    assert RuledStatistics(dataset()).resolved("sets", ["g", "c"]) == ("key", N)


def test_a_set_holding_a_counted_key_set_is_a_key():
    stats = RuledStatistics(dataset({"sets": [["c", "f"]]}))
    assert stats.resolved("sets", ["c", "f", "d"]) == ("key", N)


def test_a_key_set_s_rows_are_those_less_the_most_nulls():
    assert RuledStatistics(dataset()).resolved("sets", ["h", "a"]) == ("key", N - 100)


def test_a_product_within_the_rows_is_the_estimator_s_and_no_lack():
    assert RuledStatistics(dataset()).resolved("sets", ["a", "b"]) == ("bounded", None)


def test_a_product_over_the_rows_with_no_key_is_unknown():
    assert RuledStatistics(dataset()).resolved("sets", ["c", "d"]) == ("unknown", None)


def test_an_asked_set_names_its_columns_in_schema_order():
    stats = RuledStatistics(dataset())
    stats.asked = {}
    stats.composite_ndv("sets", ["d", "f"])
    assert list(stats.asked) == ["sets(f, d)"]


def test_an_unknown_set_walls_its_cluster_and_is_recorded_as_asked():
    found = ordering(plan(), dataset(), 1)
    outer = found.clusters[0]
    assert outer.lack in ("dim(c, d)", "fact(c, d)"), outer.lack
    assert set(outer.asked) == {"dim(c, d)", "fact(c, d)"}
    assert outer.tree == outer.written


def test_counted_sets_leave_the_cluster_ordered_with_nothing_asked():
    found = ordering(plan(), dataset({"dim": [["c", "d"]], "fact": [["c", "d"]]}), 1)
    assert [cluster.lack for cluster in found.clusters] == [None] and found.clusters[0].asked == ()


# -- rules 1, 2, 4, 5, 6 ---------------------------------------------------------------------

def test_a_key_column_the_sidecar_lacks_walls_naming_it():
    found = ordering(plan(), dataset({"dim": [["c", "d"]], "fact": [["c", "d"]]}, dropped=(("fact", "k"),)), 1)
    assert found.clusters[0].lack == "fact.k"


def test_a_filter_column_the_sidecar_lacks_walls_naming_it_and_a_like_is_no_lack():
    counted = {"dim": [["c", "d"]], "fact": [["c", "d"]]}
    found = ordering(plan("v@1 = v3"), dataset(counted, dropped=(("small", "v"),)), 1)
    assert found.clusters[0].lack == "small.v"
    found = ordering(plan("v@1 LIKE v%"), dataset(counted), 1)
    assert found.clusters[0].lack is None


def test_a_key_of_no_base_column_needs_nothing():
    found = ordering(plan(fact_c="c@0 + 1"), dataset({"dim": [["c", "d"]]}), 1)
    assert found.clusters[0].lack is None and found.clusters[0].asked == ()


def test_keys_of_several_tables_need_nothing_and_no_mean_length_is_no_lack():
    # The sidecar has no mean length of `small.v` (rule 5); the probe's keys are fact's and small's.
    # fact's c and k meet dim's keys through k's class: a set within fact's rows, asked and bounded.
    found = ordering(plan(outer_keys="(c@0, c@0), (d@1, k@2)", k="k@0"), dataset({"dim": [["c", "d"]]}), 1)
    assert found.clusters[0].lack is None and found.clusters[0].asked == ("fact(c, k)",)


def test_a_measured_overlay_orders_the_cluster_and_prices_both_plans_of_the_guard():
    # small measured at 10,000 rows, where its scan counts 10: fact now builds under it.
    stats = dataset({"dim": [["c", "d"]], "fact": [["c", "d"]]})
    written = numbered(named(plan()))
    small = written.children[0].children[1].children[0]
    bare = ordering(written, stats, 1)
    planned = estimator(written, stats).estimates[id(small)]
    overlay = {id(small): replace(planned, rows=10_000.0)}
    found = ordering(written, stats, 1, overlay=overlay)
    assert found.clusters[0].tree != bare.clusters[0].tree, (found.clusters[0].tree, bare.clusters[0].tree)
    assert found.guard.written == plan_cost(found.written, stats, rounded=True, overlay=overlay)
    assert found.guard.ordered == plan_cost(found.plan, stats, rounded=True, overlay=overlay)
    assert found.guard.written != bare.guard.written


# -- stage F: the clusters as written -------------------------------------------------------

def test_without_reordering_each_cluster_is_written_as_the_plan_has_it_and_nothing_is_asked():
    stats = dataset()
    found = ordering(plan(), stats, 1, reorder=False)
    [cluster] = found.clusters
    assert cluster.lack is None and cluster.asked == () and cluster.tree == cluster.written
    assert found.guard is None and found.plan is found.written
    text = render_ordered(found, estimator(found.plan, stats).estimates, Condition.NONE)
    assert text.startswith("cluster MJ1 written\n") and "\nguard " not in text and "\nplan\n" not in text, text


if __name__ == "__main__":
    raise SystemExit(main(globals()))
