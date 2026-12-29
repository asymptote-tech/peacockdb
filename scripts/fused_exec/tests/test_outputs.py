"""`outputs.py`: the sizes file read back by `trees.py`, the status rows, and the comparison."""

import pathlib
import tempfile
from types import SimpleNamespace

import support  # noqa: F401
import trees
from harness import main, raises
from outputs import (PassFigures, PlanLine, comparison_text, node_checks, node_extras, read_passes,
                     read_statuses, sizes_text, statuses_text)

LINES = ["GpuUnload", "  GpuFilter: predicate=a@0 > 1, lanes=1, batches=multiple",
         "    GpuLoadParquet: table=t, projections=[a@0], partition_groups=[[[0]]], lanes=1, "
         "batches=multiple"]


def tally(rows, size, hidden=0):
    return SimpleNamespace(rows=rows, bytes=size, hidden=hidden)


def written():
    recorded = SimpleNamespace(lines=LINES)
    brought = {("q1/0", 0): 2, ("q1/0", 1): 2, ("q1/0", 2): 4, ("q1/1", 2): 1}
    result = SimpleNamespace(tallies=[tally(2, 18), tally(2, 18, hidden=3), tally(5, 41)],
                             brought=brought, states={0: tally(7, 60)})
    passes = [PassFigures(1, 1, "t", 2, 0.5, 1 << 30)]
    return sizes_text("small", 1, {"q1": (recorded, result)}, passes, RUN)


RUN = {"seconds": "1.5", "threads": "4", "cores": "8", "ram": str(32 << 30), "polars": "2.2.0",
       "pyarrow": "19.0.0", "base_rss": str(300 << 20)}


def test_the_sizes_read_back_as_a_tree_with_the_passes_of_the_run():
    path = pathlib.Path(tempfile.mkdtemp()) / "small.sizes.txt"
    path.write_text(written())
    q = trees.sized_queries(path)["q1"]
    assert [(n.kind, n.rows, n.bytes) for n in q.nodes] == [
        ("GpuUnload", 2, 18), ("GpuFilter", 2, 18), ("GpuLoadParquet", 5, 41)]
    assert q.nodes[2].parent is q.nodes[1]
    passes, run = read_passes(written())
    assert passes == [PassFigures(1, 1, "t", 2, 0.5, 1 << 30)]
    assert run == RUN
    assert f"\nrun seconds=1.5 threads=4 cores=8 ram={32 << 30} polars=2.2.0 pyarrow=19.0.0 " \
           f"base_rss={300 << 20}\n" in written()
    extras = node_extras(written())["q1"]
    assert [(e.hidden, e.by) for e in extras] == [(0, {"q1/0": 2}), (3, {"q1/0": 2}),
                                                    (0, {"q1/0": 4, "q1/1": 1})]
    assert [(e.state_rows, e.state_bytes) for e in extras] == [(7, 60), (None, None), (None, None)]
    assert "  batch_rows=[[2]] batch_bytes=[[18]] by=q1/0:2 state_rows=7 state_bytes=60\n" in written()


def test_a_new_query_starts_unverified_and_a_known_one_keeps_its_row():
    text = statuses_text(["q1", "q2"], {"q2": ("wrong", "#401"), "q9": ("ok", "-")})
    assert text == "query\tstatus\tnote\nq1\tunverified\t-\nq2\twrong\t#401\n"
    assert read_statuses(text) == {"q1": ("unverified", "-"), "q2": ("wrong", "#401")}
    with raises(ValueError, "starts with"):
        read_statuses("q1\tok\t-\n")


def compared(recorded_rows, lines):
    path = pathlib.Path(tempfile.mkdtemp()) / "small.sizes.txt"
    path.write_text(written())
    measured = trees.sized_queries(path)
    recorded = {"q1": SimpleNamespace(nodes=[SimpleNamespace(rows=r, bytes=b)
                                             for r, b in zip(recorded_rows, (18, 18, 41))])}
    extras = node_extras(written())
    text = comparison_text("small", 1, recorded, measured, {"q1": ("ok", "-")}, extras,
                           {"q1": lines})
    checks = node_checks(recorded["q1"], measured["q1"], extras["q1"], lines)
    return text.split("\n== ")[1].splitlines(), [c.index for c in checks if c.differs]


def test_the_comparison_marks_a_node_whose_rows_differ():
    body, differing = compared((2, 3, 5), [])
    assert body == ["q1 answer=ok", "  0 GpuUnload rows=2 recorded=2 bytes=18 recorded=18",
                    "  1 GpuFilter rows=2 recorded=3 bytes=18 recorded=18 *",
                    "  2 GpuLoadParquet rows=5 recorded=5 bytes=41 recorded=41"]
    assert differing == [1]


def test_a_mask_gives_its_read_and_hidden_rows_beside_the_plan():
    mask = PlanLine("q1/0", 1, "GpuFilter", 5, 3, "1.0000")
    body, differing = compared((2, 2, 5), [mask])
    assert body[2] == ("  1 GpuFilter rows=2 recorded=2 bytes=18 recorded=18 read=5 plan=5 hidden=3 "
                       "hides=3 passed=0.4000")
    assert differing == []
    body, differing = compared((2, 2, 5), [PlanLine("q1/0", 1, "GpuFilter", 6, 4, "1.0000")])
    assert body[2].endswith("read=5 plan=6 hidden=3 hides=4 passed=0.4000 *") and differing == [1]


def test_a_share_is_compared_at_its_union_and_shown_above_it():
    # The scan stands in for a union here: kind comes from the plan line.
    lines = [PlanLine("q1/0", 2, "GpuUnion", 5, None, "0.8000"),
             PlanLine("q1/1", 2, "GpuUnion", 5, None, "0.2000"),
             PlanLine("q1/0", 0, "GpuUnload", 2, None, "0.5000")]
    body, differing = compared((2, 2, 5), lines)
    assert "    share q1/0 plan=0.5000 measured=1.0000" in body
    assert "    share q1/0 plan=0.8000 measured=0.8000" in body and differing == []
    lines[0] = PlanLine("q1/0", 2, "GpuUnion", 5, None, "0.6000")
    body, differing = compared((2, 2, 5), lines)
    assert "    share q1/0 plan=0.6000 measured=0.8000 *" in body and differing == [2]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
