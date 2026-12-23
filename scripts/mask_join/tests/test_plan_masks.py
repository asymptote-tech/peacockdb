"""`plan_masks.py`: the node that reads each mask of a fused plan, and the part of its rows that the
mask passed in the executor's run."""

import support  # noqa: F401
from harness import main, raises
from plan_masks import Mask, masks, readers, selectivities

PLAN = """\
batch dataset=tpch budget=1 chunk=1 clusters=1 loaded=1 unfit=[]
cluster 1 passes=1 loaded=1 peak=1 queries=[q1,q2,q3,q4]
 pass 1 table=lineitem loaded=1 groups=1 chunks=1 feeds=4 holds=1
  read groups=[0] columns=[l_orderkey]
  scan q1/0 node=8 side=aggregate rows=100 bytes=800 to=5 as=state
   GpuFilter node=7 rows=100 bytes=13 mask=yes hides=20
   GpuProject node=6 rows=100 bytes=900
  scan q2/1 node=15 side=probe rows=100 bytes=800 to=5 as=state
   GpuFilter node=14 rows=100 bytes=13 mask=yes hides=90
   GpuProject node=13 rows=100 bytes=900
   GpuHashJoin node=6 rows=10 bytes=80 build=7
  held q3/2 node=11 side=probe rows=100 bytes=800 stops=6 kept_rows=10 kept_bytes=80
   GpuFilter node=10 rows=100 bytes=13 mask=yes hides=50
  scan q4/1 node=11 side=build rows=100 bytes=800 to=9 as=build
   GpuFilter node=10 rows=4 bytes=32
  peak total=1 stored=1 held=1 chunk=1 outputs=1 query=q1 at=pass
  replay q3/2 node=11 to=5 as=finish
   GpuHashJoin node=6 rows=10 bytes=80 build=7
  drain q2 node=20 to=8 as=build
   GpuProject node=19 rows=10 bytes=80
   GpuFilter node=18 rows=10 bytes=2 mask=yes hides=1
   GpuHashJoin node=9 rows=9 bytes=72 build=10
"""

EXEC = """\
# A comment line.
== q1 answer=ok
  7 GpuFilter rows=80 recorded=80 bytes=1 recorded=1 read=100 plan=100 hidden=20 hides=20 passed=0.8000
  8 GpuLoadParquet rows=100 recorded=100 bytes=800 recorded=800
== q2 answer=ok
  14 GpuFilter rows=10 recorded=10 bytes=1 recorded=1 read=100 plan=100 hidden=90 hides=90 passed=0.1000
  18 GpuFilter rows=9 recorded=9 bytes=1 recorded=1 read=10 plan=10 hidden=1 hides=1 passed=0.9000
== q3 answer=ok
  10 GpuFilter rows=50 recorded=50 bytes=1 recorded=1 read=100 plan=100 hidden=50 hides=50 passed=0.5000
== q4 answer=ok
  10 GpuFilter rows=4 recorded=4 bytes=32 recorded=32
"""


def test_the_reader_of_a_mask_is_the_next_node_past_its_projections_or_the_sink():
    assert readers(PLAN) == {("q1", 7): "aggregate", ("q2", 14): "join", ("q3", 10): "join",
                             ("q2", 18): "join"}


def test_a_mask_at_the_end_of_a_finish_line_is_read_by_a_join():
    plan = PLAN.replace("  held q3/2 node=11 side=probe rows=100 bytes=800 stops=6 kept_rows=10 "
                        "kept_bytes=80", "  scan q3/2 node=11 side=probe rows=100 bytes=800 to=6 "
                                         "as=finish")
    assert readers(plan)[("q3", 10)] == "join"


def test_a_mask_whose_reader_the_text_does_not_give_is_refused():
    plan = PLAN.replace("   GpuHashJoin node=9 rows=9", "   GpuUnion node=9 rows=9")
    with raises(ValueError, "q2 node 18: a mask read by GpuUnion"):
        readers(plan)
    plan = PLAN.replace("as=state\n   GpuFilter node=7", "as=answer\n   GpuFilter node=7")
    with raises(ValueError, "q1 node 7: a mask at the end of a line to `answer`"):
        readers(plan)


def test_a_node_line_outside_a_line_of_the_plan_is_refused():
    plan = PLAN.replace("  read groups=[0] columns=[l_orderkey]\n",
                        "  read groups=[0] columns=[l_orderkey]\n   GpuFilter node=1 rows=1 "
                        "bytes=1 mask=yes hides=0\n")
    with raises(ValueError, "outside a line"):
        readers(plan)


def test_a_mask_on_two_lines_of_the_plan_is_refused():
    plan = PLAN.replace("  replay q3/2 node=11 to=5 as=finish\n",
                        "  replay q3/2 node=11 to=5 as=finish\n   GpuFilter node=10 rows=100 bytes=13 "
                        "mask=yes hides=50\n")
    with raises(ValueError, "q3 node 10: a mask on two lines of the plan"):
        readers(plan)


def test_a_filter_in_two_sections_of_the_run_is_refused():
    run = EXEC + "== q1 answer=ok\n" + EXEC.splitlines()[2] + "\n"
    with raises(ValueError, "q1 node 7: a mask filter twice in the run"):
        selectivities(run)


def test_the_selectivity_of_a_mask_is_its_rows_read_less_hidden_over_read():
    assert selectivities(EXEC) == {("q1", 7): 0.8, ("q2", 14): 0.1, ("q2", 18): 0.9,
                                   ("q3", 10): 0.5}


def test_the_masks_join_the_plan_and_the_run_in_query_order():
    assert masks(PLAN, EXEC) == [Mask("q1", 7, "aggregate", 0.8), Mask("q2", 14, "join", 0.1),
                                 Mask("q2", 18, "join", 0.9), Mask("q3", 10, "join", 0.5)]


def test_a_mask_that_the_run_lacks_is_refused():
    run = EXEC.replace(" read=100 plan=100 hidden=50 hides=50 passed=0.5000", "")
    with raises(ValueError, "q3 node 10"):
        masks(PLAN, run)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
