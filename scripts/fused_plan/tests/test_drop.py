"""`drop.py`: which passes drop the rows that no query needs, the bounds, and what follows from it.

Table `f` has 400 rows here, of 8 bytes a column."""

import small_trees  # noqa: F401
from drop import DROP_BELOW
from harness import main
from small_trees import scan
from test_check import check, refused
from test_cluster import cluster
from test_figures import benchmark
from test_planner import self_join
from test_text import rendered


def sifted(columns, kept, groups=4):
    """A query that filters the rows of `f` to `kept`, and counts them."""
    return ("GpuUnload | 1 8\n"
            "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
            f"    GpuFilter: predicate=x, lanes=1 | {kept} {8 * kept * len(columns)}\n"
            + scan("f", columns, groups, depth=3))


PLAIN = "GpuUnload | 1 8\n  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n" + scan("f", "a", 4, depth=2)
SEVERAL = {"q1": sifted("a", 40), "q2": sifted("b", 60)}
#: The drop is legal. 250 of 400 rows can stay, so it is not applied.
IDLE = {"q1": sifted("a", 150), "q2": sifted("b", 100)}
#: The scans read 200 and 400 rows.
UNEVEN = {"q1": sifted("a", 90, 2), "q2": sifted("a", 90)}
#: The first of six row groups has five columns, and the others have one.
WIDE = {"q1": sifted("abcde", 90, 1), "q2": sifted("a", 190, 6)}


def run(texts, hold=(), **options):
    c = cluster(texts, **options)
    return c.run(c.start, "f", frozenset(hold))


def bounds(texts, hold=()):
    d = run(texts, hold).drop
    return d and (d.rows, d.least, d.most, d.applied)


def test_a_pass_whose_scans_all_have_a_filter_drops_rows():
    """At least the 60 rows of the larger filter stay, and at most the 100 of both."""
    assert bounds(SEVERAL) == (400, 60, 100, True)


def test_one_scan_with_no_filter_needs_every_row():
    assert bounds(SEVERAL | {"q3": PLAIN}) is None


def test_a_held_scan_with_no_filter_needs_every_row():
    """The second scan of q3 waits for its build side. With its filter the pass may drop rows."""
    own = self_join(kept=10)
    bare = own.replace("GpuFilter: predicate=y, lanes=1 | 200 1600", "GpuProject: exprs=[a@0], lanes=1 | 400 3200")
    assert bounds(SEVERAL | {"q3": bare}, [("q3", 1)]) is None
    assert bounds(SEVERAL | {"q3": own}, [("q3", 1)]) == (400, 200, 310, False)


def test_the_bound_is_not_over_the_rows_read():
    assert bounds({"q1": sifted("a", 300), "q2": sifted("b", 200)}) == (400, 300, 400, False)


def test_the_drop_is_applied_only_below_a_share_of_the_rows():
    edge = int(400 * DROP_BELOW)
    assert bounds({"q1": sifted("a", 60), "q2": sifted("b", edge - 60)})[2:] == (edge, False)
    assert bounds({"q1": sifted("a", 60), "q2": sifted("b", edge - 61)})[2:] == (edge - 1, True)


def test_one_scan_alone_has_its_filter_for_that():
    assert bounds({"q1": sifted("a", 40)}) is None


def test_the_copy_of_the_kept_rows_is_beside_the_chunk_in_the_peak():
    """100 rows of two columns beside the chunk of 6400. The larger output is 480, and two states
    take 16."""
    p = run(SEVERAL)
    assert (p.drop.bytes, p.parts.chunk, p.peak) == (1600, 6400 + 1600, 6400 + 1600 + 480 + 16)


def test_masks_cover_the_kept_rows_and_processing_has_the_copy():
    """Each mask covers 100 rows in 13 bytes, where it covered 400. Each aggregate and answer gives 16
    bytes in all. With masks and no drop the aggregates would get 800 rows."""
    b = benchmark(SEVERAL)
    masks = [m for of in b.masks.values() for m in of.values()]
    assert [(m.bytes, m.hidden_rows) for m in masks] == [(13, 60), (13, 40)]
    assert (b.rows.without, b.rows.masked) == (100, 200)
    assert (b.processing.without, b.processing.masked) == (320 + 480 + 32, 13 + 13 + 32 + 1600)


def test_a_chunk_copies_what_the_scans_of_its_own_row_groups_keep():
    """The first chunk has all rows of q1 and half of those of q2, so 90 + 45 stay. The second has the
    other 45. The larger output of the first is 720."""
    p = run(UNEVEN, chunk=1600)
    assert [c.scan_rows for c in p.read.chunks] == [(200, 200), (0, 200)]
    assert (p.parts.chunk, p.parts.outputs) == (1600 + 135 * 8, 720)


def test_a_chunk_copies_no_more_than_its_rows():
    """In the first group, 90 rows of q1 and 190 / 6 of q2 can stay, and it has 100 rows of 40 bytes.
    """
    p = run(WIDE)
    assert (p.parts.chunk, p.parts.outputs) == (4000 + 4000, 3600)


def test_the_copy_has_the_widest_rows_and_at_most_the_loaded_bytes():
    """280 rows of 40 bytes are more than the 4000 + 5 * 800 loaded. 130 rows are not."""
    assert (run(WIDE).drop.most, run(WIDE).drop.bytes) == (280, 8000)
    fewer = WIDE | {"q2": sifted("a", 40, 6)}
    assert (run(fewer).drop.most, run(fewer).drop.bytes) == (130, 130 * 40)


def test_a_scan_gets_no_more_rows_than_it_reads():
    """150 rows can stay, and the only row group of q1 has 100."""
    b = benchmark({"q1": sifted("a", 40, 1), "q2": sifted("b", 110, 6)})
    assert {n: [m.hidden_rows for m in of.values()] for n, of in b.masks.items()} == {
        "q1": [100 - 40], "q2": [150 - 110]}


def test_a_drop_that_is_not_applied_changes_nothing():
    b = benchmark(IDLE)
    assert [d.applied for _, d in b.drops] == [False]
    assert [m.hidden_rows for of in b.masks.values() for m in of.values()] == [250, 300]
    assert b.processing.masked == 50 + 50 + 32
    assert run(IDLE).parts.chunk == 6400


def test_the_checker_agrees_on_uneven_row_groups_and_on_an_idle_drop():
    for texts, chunk in ((UNEVEN, 1600), (WIDE, 10**9), (WIDE, 1600), (IDLE, 1600)):
        _, text, _, widths = rendered(texts, chunk=chunk)
        assert " drop applied=" in text and check(text, texts, widths) == []
    refused(UNEVEN, lambda t: t.replace("chunk=2680", "chunk=2320").replace("total=3416", "total=3056")
            .replace("peak=3416", "peak=3056"), "the peak is 3416", chunk=1600)


def test_the_checker_works_out_the_drop_again():
    _, text, _, widths = rendered(SEVERAL)
    assert "drop applied=yes rows=400 most=100 least=60 bytes=1600" in text
    assert check(text, SEVERAL, widths) == []
    refused(SEVERAL, lambda t: t.replace("most=100", "most=90"), "drop")
    refused(SEVERAL, lambda t: t.replace("bytes=1600", "bytes=800"), "drop")
    refused(SEVERAL, lambda t: t.replace("applied=yes", "applied=no"), "drop")
    refused(SEVERAL, lambda t: "".join(l for l in t.splitlines(True) if " drop " not in l), "drop")


def test_the_checker_refuses_a_drop_beside_a_scan_with_no_filter():
    line = "  drop applied=yes rows=400 most=100 least=60 bytes=1600\n  scan q1/0"
    refused(SEVERAL | {"q3": PLAIN}, lambda t: t.replace("  scan q1/0", line, 1), "q3/0 .* no filter")


if __name__ == "__main__":
    raise SystemExit(main(globals()))
