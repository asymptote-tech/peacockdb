"""`check.py`: the checker passes a plan of the planner, and names what is wrong in a broken one."""

import re

import small_trees  # noqa: F401
from check import problems
from harness import main
from small_trees import query, scan
from test_cluster import WIDER, counting, raw
from test_memory import UNION
from test_planner import big_state, self_join
from test_text import rendered

SEVERAL = {"q1": self_join(), "q2": raw("f", "ab", "d"), "q3": counting("f", "b"), "q4": WIDER,
           "q5": self_join(groups=3), "q6": big_state(500)}


def check(text, texts, widths):
    return problems(text, {n: query(n, t) for n, t in texts.items()}, widths)


def refused(texts, change, match, **options):
    """`change` breaks the text of a good plan. The checker must name a problem like `match`."""
    _, text, _, widths = rendered(texts, **options)
    assert check(text, texts, widths) == []
    broken = change(text)
    assert broken != text, "the change did nothing"
    found = check(broken, texts, widths)
    assert any(re.search(match, p) for p in found), found


def blocks(text):
    """The text cut before each pass."""
    return re.split(r"(?m)^(?= pass )", text)


def test_the_plans_of_the_planner_have_no_problem():
    for budget, chunk in ((10**9, 1600), (10**9, 10**9), (12000, 1600), (7000, 800)):
        _, text, _, widths = rendered(SEVERAL, budget=budget, chunk=chunk)
        assert check(text, SEVERAL, widths) == [], (budget, chunk)


def test_a_scan_fed_twice():
    def twice(text):
        head, *passes = blocks(text)
        return head + passes[0] + passes[0] + "".join(passes[1:])
    refused({"q3": counting("f", "b")}, twice, "q3/0 is fed twice")


def test_a_scan_that_no_pass_feeds():
    def drop(text):
        return re.sub(r"(?m)^  scan q3/0.*\n(   .*\n)*", "", text)
    refused(SEVERAL, drop, "q3/0 is not fed")


def test_a_query_in_no_cluster():
    refused(SEVERAL, lambda t: t.replace("[q1,q2,q3", "[q1,q2"), "q3 is in 0 clusters")


def test_a_probe_before_its_build():
    def swap(text):
        head, first, second = blocks(text)
        return head + second + first
    refused({"q2": raw("f", "ab", "d")}, swap, "q2/1 .* build .* not complete")


def test_a_hold_that_has_no_build_to_wait_for():
    def hold(text):
        return text.replace("to=1 as=state", "stops=2 kept_rows=400 kept_bytes=6400", 1).replace(
            "  scan q2/1", "  held q2/1")
    refused({"q2": raw("f", "ab", "d")}, hold, "q2/1 .* waits for no build")


def test_a_mask_on_a_build_side():
    """The build filter of q1 passes 40 of 400 rows."""
    def mask(text):
        return re.sub(r"(GpuFilter node=4) rows=40 bytes=320", r"\1 rows=400 bytes=50 mask=yes hides=360", text)
    refused({"q1": self_join()}, mask, "q1 node 4 .* mask")


def test_a_mask_on_a_probe_that_is_held():
    def mask(text):
        return re.sub(r"(GpuFilter node=6) rows=200 bytes=1600",
                      r"\1 rows=400 bytes=50 mask=yes hides=200", text)
    refused({"q1": self_join()}, mask, "q1 node 6 .* mask")


def test_a_peak_over_the_budget():
    refused(SEVERAL, lambda t: re.sub(r"budget=\d+", "budget=5000", t), "over the budget")


def test_a_peak_that_is_not_the_sum_of_its_parts():
    refused(SEVERAL, lambda t: re.sub(r"peak total=(\d+)", "peak total=7", t, count=1), "peak")


def test_held_rows_that_are_counted_too_small():
    def less(text):
        return re.sub(r"kept_bytes=\d+", "kept_bytes=8", text, count=1)
    refused(SEVERAL, less, "kept")


def test_a_pass_that_leaves_out_a_column():
    def drop(text):
        return text.replace("columns=[a,b]", "columns=[a]")
    refused({"q2": raw("f", "ab", "d")}, drop, "reads .* needed")


def test_loaded_bytes_that_are_not_those_of_the_columns():
    refused(SEVERAL, lambda t: re.sub(r"(table=f loaded=)\d+", r"\g<1>1", t, count=1), "loaded")


def test_a_node_with_other_bytes_than_recorded():
    refused(SEVERAL, lambda t: re.sub(r"(GpuHashJoin node=\d+ rows=\d+ bytes=)\d+", r"\g<1>1", t),
            "bytes")


def test_a_scan_below_a_union_counts_its_branch_alone():
    """With `d` complete, the pass over `u` is the peak. The build takes 2400, the state 8 and the
    chunk 2400. The projection makes 2400, and the join 480 of its 640 bytes."""
    texts = {"q1": UNION}
    plan, text, _, widths = rendered(texts, chunk=10**9)
    assert plan.clusters[0].peak == 2400 + 8 + 2400 + 2400 + 480
    assert check(text, texts, widths) == []


def test_held_rows_below_a_union_are_those_of_their_branch():
    """The build side reads `u` too, so the pass over `u` holds the 2400 bytes of its branch."""
    texts = {"q1": UNION.replace(scan("d", ["d"], depth=4), "        GpuFilter: predicate=x, lanes=1 "
                                 "| 100 800\n" + scan("u", ["a"], groups=3, depth=5))}
    _, text, _, widths = rendered(texts)
    assert re.search(r"held q1/2 .* stops=2 kept_rows=300 kept_bytes=2400\n", text)
    assert check(text, texts, widths) == []


def test_a_branch_of_a_union_with_another_share():
    refused({"q1": UNION}, lambda t: t.replace("share=0.2500", "share=1.0000"), "q1 node 2 .* share")


def test_a_left_join_passes_its_rows_on_and_a_mark_join_keeps_them_to_the_end():
    for kind in ("Left", "LeftMark", "LeftAnti", "Full"):
        texts = {"q1": raw("f", "ab", "d").replace("join_type=Inner", f"join_type={kind}")}
        _, text, _, widths = rendered(texts)
        assert check(text, texts, widths) == [], kind


if __name__ == "__main__":
    raise SystemExit(main(globals()))
