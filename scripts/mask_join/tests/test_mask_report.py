"""`mask_report.py`: the report from the CSV of a run and the masks of the plans, and the runs that
do not fit its sentences."""

import support
from harness import main, raises
from mask_report import Unfit, render_report
from plan_masks import Mask
from points import read_rows

GRID = support.SMALL


def flat(text):
    return " ".join(text.split())


def report(text=None, masks=None):
    rows = read_rows(text or support.csv_text())
    return render_report(rows, masks if masks is not None else {"TPC-H": [], "TPC-DS": []}, GRID)


def test_a_small_run_gives_its_figures_and_leaves_no_slot_open():
    text = report()
    # copy 1 + 10 s, mask 6: ratios 3, 1 and 0.6.
    assert "| 0.1 | 3.00 | 3.00 | 3.00 | 3.00 |" in text
    assert "| 0.0001M | 0.50 | 0.50 |" in text
    assert "| 0.9 | 10.0 | 6.0 | 10.0 | 6.0 |" in text
    assert "| 0.0001M | off | 0.5 | 6.0 | 6.0 | 1.00 |" in text
    assert "{" not in text and "}" not in text


def test_the_verdict_gives_the_crossings_and_where_the_copy_is_faster():
    text = flat(report())
    assert "Without strings, the crossing was at 0.50, and with strings at 0.50 (interpolated from " \
        "measured)." in text
    assert "Up to 0.1, the copy was faster in every block, by up to 3.0 times at 0.1." in text


def test_crossings_that_differ_between_blocks_are_a_range():
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else (6 if b == 100 else 4) + 0 * s
    text = flat(report(support.csv_text(times=times)))
    assert "Without strings, the crossings were from 0.30 to 0.50." in text


def test_the_mask_s_lower_peak_is_counted_over_the_points():
    assert "The mask had the lower step peak at every point." in flat(report())

    def peaks(text):
        return text.replace(",0.5,1000,4096", ",0.5,3000,4096", 1)
    text = flat(report(peaks(support.csv_text())))
    assert "The mask had the lower step peak at 11 of 12 points." in text


def test_the_peaks_of_the_other_build_sizes_are_the_same_or_differ_by_their_largest_gap():
    assert "The other build sizes have the same peaks, to the byte." in flat(report())

    def wider(text):
        return text.replace("1000,10,off,0.5,copy,500,6.000,5.990,0.5,2000,",
                            f"1000,10,off,0.5,copy,500,6.000,5.990,0.5,{2000 + (3 << 29)},")
    text = flat(report(wider(support.csv_text())))
    assert "The peaks of the other build sizes differ from these by at most 1.50 GiB." in text


def test_the_stability_of_the_times_is_the_largest_gap_of_the_fastest_time_to_the_median():
    # The fastest is 0.01 below each median; the smallest median is 2.0 ms.
    assert "within 0.5% of the median" in flat(report())


def test_the_masks_that_a_join_reads_are_counted_by_the_variant_that_is_faster():
    masks = {"TPC-H": [Mask("q1", 1, "join", 0.05), Mask("q2", 1, "join", 0.95),
                       Mask("q3", 1, "aggregate", 0.95), Mask("q4", 1, "join", 0.3)],
             "TPC-DS": []}
    text = flat(report(masks=masks))
    # The margins: 40% at 0.95 (held at the 0.9 point), 200% at 0.05 and 50% at 0.3.
    assert "| TPC-H | 4 | 3 | 1 | 40.0% | 2 | 50.0% | 0 |" in text
    assert "| TPC-DS | 0 | 0 | 0 | - | 0 | - | 0 |" in text
    assert "The plans have 4 mask filters on TPC-H and 0 on TPC-DS." in text
    assert "An aggregate reads 1 and 0 of them, and a join the others." in text
    assert "No mask filter depends on the block." in text
    assert ("A join reads 3 mask filters of TPC-H. The mask was faster for 1 of them, and the copy "
            "for 2 (interpolated from measured).") in text


def test_a_mask_whose_blocks_disagree_depends_on_the_block():
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else (4 if st == "on" else 8) + 0 * s
    masks = {"TPC-H": [Mask("q1", 1, "join", 0.5), Mask("q2", 1, "join", 0.5)], "TPC-DS": []}
    text = flat(report(support.csv_text(times=times), masks))
    assert "| TPC-H | 2 | 2 | 0 | - | 0 | - | 2 |" in text
    assert "On TPC-H, the mask filters that depend on the block pass 0.5000 (2 filters) of their " \
        "rows." in text
    assert "At each, the mask is faster with strings on and the copy with strings off, by a margin " \
        "of 5% or more." in text


def at_the_top(mask_ms):
    """copy 1 + 10 s; mask 6, but `mask_ms` at 0.9, where the copy takes 10 ms."""
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else (mask_ms if s == 0.9 else 6.0)
    return support.csv_text(times=times)


def test_the_filters_that_depend_are_one_sentence_per_benchmark_by_selectivity():
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else (4 if st == "on" else 8) + 0 * s
    masks = {"TPC-H": [Mask("q1", 1, "join", 0.6), Mask("q2", 1, "join", 0.5),
                       Mask("q3", 1, "join", 0.5)],
             "TPC-DS": [Mask("q1", 1, "join", 0.55)]}
    text = flat(report(support.csv_text(times=times), masks))
    assert "On TPC-H, the mask filters that depend on the block pass 0.5000 (2 filters) and 0.6000 " \
        "(1 filter) of their rows. On TPC-DS, the mask filters that depend on the block pass " \
        "0.5500 (1 filter) of their rows." in text


def test_a_variant_is_faster_only_by_a_margin_of_5_percent_in_every_block():
    masks = {"TPC-H": [Mask("q1", 1, "join", 0.95)], "TPC-DS": []}
    assert "| TPC-H | 1 | 1 | 0 | - | 0 | - | 1 |" in report(at_the_top(9.7), masks)
    assert "| TPC-H | 1 | 1 | 1 | 6.0% | 0 | - | 0 |" in report(at_the_top(9.4), masks)


def test_the_copy_is_faster_up_to_the_last_selectivity_with_a_margin_of_5_percent():
    # At 0.5 the mask takes 3% longer than the copy, and at 0.9 less.
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else {0.1: 6.0, 0.5: 6.18, 0.9: 6.0}[s]
    text = flat(report(support.csv_text(times=times)))
    assert "Up to 0.1, the copy was faster in every block" in text


def test_a_run_with_problems_is_refused_naming_them():
    with raises(Unfit, "selectivity 0.5: copy in place of one copy and one mask"):
        report(support.csv_text(skip={(10, "on", 0.5, "mask")}))


def test_a_block_with_no_crossing_does_not_fit():
    def times(v, b, st, s):
        return 1.0 if v == "copy" else (2.0 if b == 10 else 2.0 - 2 * s)
    with raises(Unfit, "build 10 strings off has 0 crossings"):
        report(support.csv_text(times=times))


def test_a_run_whose_mask_is_faster_at_the_lowest_selectivity_does_not_fit():
    def times(v, b, st, s):
        return 1.0 if v == "copy" else (0.5 if s == 0.1 else 2.0 if s == 0.5 else 0.5)
    with raises(Unfit, "the copy is not faster in every block at 0.1"):
        report(support.csv_text(times=times))


if __name__ == "__main__":
    raise SystemExit(main(globals()))
