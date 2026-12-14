"""`ladder.py`: with chain Q, every rung gives its load time with `a_file` cut by the byte ratio
and with `a_file` left uncut, by one rule. The lines below the table come from the same rungs.
"""

import contextlib
import functools
import io
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))

import inputs  # noqa: E402
import ladder  # noqa: E402

sys.path.insert(0, str(inputs.REPO / "scripts" / "calibration" / "tests"))
from harness import main  # noqa: E402


@functools.cache
def printed():
    text = io.StringIO()
    with contextlib.redirect_stdout(text):
        ladder.main()
    return text.getvalue()


def test_the_uncut_form_keeps_the_fixed_share_of_each_load():
    # 100 ms with a fixed share of 0.4, under a byte ratio of 0.5: cut 50 ms, uncut 40 + 30 ms.
    assert ladder.with_chain_q([100.0], [0.4], 0.5) == [50.0, 70.0]
    assert ladder.with_chain_q([0.0, 0.0], [0.4, 0.5], 0.5) == [0.0, 0.0, 0.0, 0.0]


def test_every_tpcds_rung_with_a_load_has_a_fixed_share():
    for name, loads, shares, _, _ in ladder.rungs("tpcds"):
        assert len(loads) == len(shares), name
        for load, share in zip(loads, shares):
            assert load == 0 or 0 < share < 1, (name, load, share)


def test_the_halved_bar_lines_come_from_the_ladder():
    assert "with half the bar: full-cache rung with chain Q, bar / total = 5.83x" in printed()
    assert ("with half the bar and no load time, 10x needs execution faster by, with chain Q = "
            "5.18x") in printed()


def test_a_group_read_that_no_filter_cuts_keeps_its_whole_load_time():
    assert ("with chain Q and no filter cut on a group's reads: + grouping and order = "
            "[3.16-3.39]x; + the cache = [3.25-3.39]x") in printed()


if __name__ == "__main__":
    raise SystemExit(main(globals()))
