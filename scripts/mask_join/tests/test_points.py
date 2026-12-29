"""`points.py`: the CSV of a run read into blocks, the checks of the spec, and the selectivity where
the two variants take the same time."""

import support
from harness import main, raises
from points import Grid, blocks, problems, read_rows

GRID = support.SMALL


def test_a_run_of_the_whole_grid_breaks_no_check():
    assert problems(read_rows(support.csv_text()), GRID) == []


def test_the_rows_are_read_with_their_types():
    row = read_rows(support.csv_text())[1]
    assert (row.probe_rows, row.build_rows, row.strings, row.selectivity, row.variant) == \
        (1000, 100, "off", 0.1, "mask")
    assert (row.out_rows, row.median_ms, row.step_peak_bytes) == (100, 6.0, 1000)


def test_another_header_is_refused():
    text = support.csv_text().replace("median_ms", "mean_ms")
    with raises(ValueError, "header"):
        read_rows(text)


def test_a_line_of_another_length_is_refused_by_its_number():
    lines = support.csv_text().splitlines()
    lines[3] += ",7"
    with raises(ValueError, "line 4"):
        read_rows("\n".join(lines))


def test_a_point_without_its_mask_row_is_named():
    rows = read_rows(support.csv_text(skip={(10, "on", 0.5, "mask")}))
    assert problems(rows, GRID) == ["probe 1000 build 10 strings on selectivity 0.5: copy in place "
                                    "of one copy and one mask"]


def test_a_point_with_two_copy_rows_is_named():
    text = support.csv_text()
    line = next(x for x in text.splitlines() if x.startswith("1000,100,off,0.9,copy"))
    rows = read_rows(text + line + "\n")
    assert problems(rows, GRID) == ["probe 1000 build 100 strings off selectivity 0.9: copy, copy, "
                                    "mask in place of one copy and one mask"]


def test_variants_that_give_other_rows_are_named():
    rows = read_rows(support.csv_text(rows=lambda v, s: round(s * 1000) + (v == "mask")))
    found = problems(rows, GRID)
    assert len(found) == 12
    assert found[0] == ("probe 1000 build 100 strings off selectivity 0.1: copy gives 100 rows "
                        "and mask 101")


def test_rows_more_than_the_tolerance_from_the_selectivity_are_named():
    # The tolerance is 0.001 of 1000 probe rows: 1 row.
    near = read_rows(support.csv_text(rows=lambda v, s: round(s * 1000) + 1))
    assert problems(near, GRID) == []
    far = read_rows(support.csv_text(rows=lambda v, s: round(s * 1000) + (2 if s == 0.5 else 0)))
    found = problems(far, GRID)
    assert len(found) == 8
    assert found[0] == ("probe 1000 build 100 strings off selectivity 0.5: copy gives 502 rows, "
                        "more than 1 from 500")


def test_a_point_off_the_grid_and_a_missing_point_are_named():
    other = Grid(1000, (100, 10), ("off", "on"), (0.1, 0.5, 0.8))
    found = problems(read_rows(support.csv_text(other)), GRID)
    assert "probe 1000 build 100 strings off selectivity 0.9: no row, and the grid has it" in found
    assert "probe 1000 build 100 strings off selectivity 0.8: not a point of the grid" in found
    assert len(found) == 8


def test_another_probe_size_is_off_the_grid():
    other = Grid(2000, (100, 10), ("off", "on"), (0.1, 0.5, 0.9))
    found = problems(read_rows(support.csv_text(other)), GRID)
    assert "probe 2000 build 100 strings off selectivity 0.1: not a point of the grid" in found


def test_the_blocks_go_from_the_largest_build_and_strings_off_first():
    found = blocks(read_rows(support.csv_text()))
    assert [(b.build_rows, b.strings) for b in found] == [(100, "off"), (100, "on"), (10, "off"),
                                                          (10, "on")]
    assert [p.selectivity for p in found[0].points] == [0.1, 0.5, 0.9]
    assert found[0].points[0].ratio == 3.0


def test_the_blocks_of_a_run_with_a_missing_row_are_refused():
    with raises(ValueError, "problems"):
        blocks(read_rows(support.csv_text(skip={(10, "on", 0.5, "mask")})))


def test_the_variants_cross_where_the_interpolated_difference_is_zero():
    # copy 1 + 10 s, mask 6 + 4 s: equal at 5/6, between the points 0.5 and 0.9.
    def times(v, b, st, s):
        return 1 + 10 * s if v == "copy" else 6 + 4 * s
    block = blocks(read_rows(support.csv_text(times=times)))[0]
    (crossing,) = block.crossings()
    assert abs(crossing - 5 / 6) < 1e-9


def test_equal_medians_at_a_point_are_a_crossing_once():
    # copy 1 + 10 s and mask 6 are equal at 0.5.
    assert blocks(read_rows(support.csv_text()))[0].crossings() == [0.5]


def test_a_block_whose_mask_is_slower_everywhere_has_no_crossing():
    def times(v, b, st, s):
        return 1.0 if v == "copy" else 2.0
    block = blocks(read_rows(support.csv_text(times=times)))[0]
    assert block.crossings() == []


def test_every_crossing_of_a_block_is_listed():
    def times(v, b, st, s):
        return 5.0 if v == "copy" else {0.1: 6.0, 0.5: 4.0, 0.9: 6.0}[s]
    found = blocks(read_rows(support.csv_text(times=times)))[0].crossings()
    assert [round(s, 9) for s in found] == [0.3, 0.7]


def test_the_median_of_a_variant_at_a_selectivity_is_interpolated_and_held_beyond_the_ends():
    block = blocks(read_rows(support.csv_text()))[0]
    # copy 1 + 10 s at the points 0.1, 0.5 and 0.9; mask 6 everywhere.
    assert abs(block.median_at(0.3, "copy") - 4.0) < 1e-9
    assert block.median_at(0.05, "copy") == 2.0 and block.median_at(1.0, "copy") == 10.0
    assert block.median_at(0.3, "mask") == 6.0


if __name__ == "__main__":
    raise SystemExit(main(globals()))
