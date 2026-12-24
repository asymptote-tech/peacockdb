"""`page.py`: the page names each pass, query, side and hold, and asks the network for nothing."""

import re
from html.parser import HTMLParser

import small_trees  # noqa: F401
from harness import main
from page import count, render_page, size
from sizes import Column, MeasuredTable
from small_trees import scan
from test_cluster import counting, raw
from test_drop import SEVERAL, sifted
from test_figures import benchmark
from test_memory import UNION
from test_planner import big_state, self_join

VOID = {"meta", "br", "col"}


class Balance(HTMLParser):
    def __init__(self, text):
        super().__init__()
        self.open, self.tags = [], set()
        self.feed(text)

    def handle_starttag(self, tag, attrs):
        self.tags.add(tag)
        if tag not in VOID:
            self.open.append(tag)

    def handle_endtag(self, tag):
        assert self.open.pop() == tag, tag


def page():
    return render_page([benchmark({"q1": self_join(), "q2": raw("f", "ab", "d"), "q3": counting("f", "b")})])


def test_sizes_and_counts_are_short():
    assert [size(n) for n in (12, 4_200, 32_561_901_348)] == ["12 B", "4.2 KB", "32.6 GB"]
    assert [count(n) for n in (7, 12_345, 240_012_290)] == ["7", "12.3K", "240.0M"]


def test_the_page_is_whole_and_asks_for_no_outside_resource():
    text = page()
    whole = Balance(text)
    assert whole.open == []
    assert not whole.tags & {"script", "link", "img", "iframe"}
    assert not re.search(r"https?://|@import|url\(", text)


def test_the_page_has_light_and_dark_colours():
    assert "prefers-color-scheme: dark" in page()


def test_each_pass_names_its_queries_by_side_and_its_holds():
    text = re.sub(r"<[^>]+>", " ", page())
    text = re.sub(r"\s+", " ", text)
    assert "Aggregate q3" in text and "Probe q2" in text and "Build q1" in text
    assert "Held q1" in text
    assert "aggregate: 1 row," in text and not re.search(r"\b1 rows", text)


def test_passes_over_small_tables_fold_into_one_line():
    """`d` takes 800 bytes and `f` 6400. Two small passes in a row fold, and one does not."""
    texts = {"q2": raw("f", "ab", "d"), "q4": raw("f", "ab", "e")}
    assert "Passes 1 to 2 read small tables: d, e" in render_page([benchmark(texts)], small=1000)
    del texts["q4"]
    assert "small tables" not in render_page([benchmark(texts)], small=1000)


def test_a_query_that_does_not_run_is_named_on_the_page():
    b = benchmark({"q1": self_join(), "q2": counting("g", "a", groups=1)}, budget=5000)
    assert "q1 does not fit alone" in re.sub(r"<[^>]+>", "", render_page([b]))


def words(b):
    return re.sub(r"\s+", " ", re.sub(r"<[^>]+>", " ", render_page([b])))


#: A probe of `f` that waits first for a build from `f`, and then for one from `g`.
TWO_WAITS = ("GpuUnload | 1 8\n"
             "  GpuAggregate: group_by=[], aggs=[], lanes=1 | 1 8\n"
             "    GpuHashJoin: join_type=Inner, on=[(a@0, a@0)], lanes=1 | 10 80\n"
             "      GpuCoalesceAllBatches: lanes=1 | 100 800\n"
             "        GpuHashJoin: join_type=Inner, on=[(a@0, a@0)], lanes=1 | 100 800\n"
             "          GpuCoalesceAllBatches: lanes=1 | 40 320\n"
             "            GpuFilter: predicate=x, lanes=1 | 40 320\n"
             + scan("f", "a", 4, depth=7) + "\n" + scan("g", "a", 1, depth=5) + "\n"
             "      GpuHashJoin: join_type=Inner, on=[(a@0, a@0)], lanes=1 | 50 400\n"
             "        GpuCoalesceAllBatches: lanes=1 | 40 320\n"
             "          GpuFilter: predicate=x, lanes=1 | 40 320\n"
             + scan("f", "a", 4, depth=6) + "\n" + scan("f", "a", 4, depth=4))


def test_a_held_scan_names_its_build_and_the_pass_where_it_goes_on():
    """The build from `f` completes with pass 1, and the scan goes on after pass 2."""
    text = words(benchmark({"q1": TWO_WAITS}))
    assert "it waits for the build of f , and goes on in pass 2" in text.replace("f,", "f ,")
    assert "complete in pass" not in text


def test_what_is_kept_names_the_three_queries_with_the_most():
    texts = {f"q{i}": big_state(i * 10**8) for i in (1, 2, 3, 4)}
    assert "of builds and states (q4 0.4, q3 0.3, q2 0.2)" in words(benchmark(texts))


def test_a_path_above_a_union_has_the_rows_of_the_branch():
    text = words(benchmark({"q1": UNION}))
    assert "Inner join with d: 10 rows, 160 B" in text and "Inner join with d: 30 rows, 480 B" in text


def test_a_pass_that_drops_rows_is_marked():
    assert "Early drop: at most 100 of 400 rows stay" in words(benchmark(SEVERAL))
    many = {"q1": sifted("a", 300), "q2": sifted("b", 200)}
    assert "No early drop: up to 400 of 400 rows could stay" in words(benchmark(many))


def two():
    """The page of two benchmarks. The second has another data set name and one query."""
    first, second = benchmark({"q1": self_join(), "q2": raw("f", "ab", "d")}), benchmark(SEVERAL)
    second.dataset, second.title = "other", "Other"
    return first, second, render_page([first, second])


def test_one_page_has_a_section_per_benchmark_and_a_link_to_each():
    """The links change the hash, so one link can open one benchmark. Each section marks its own."""
    *_, text = two()
    assert re.findall(r'<section id="(\w+)"', text) == ["small", "other"]
    menus = re.findall(r"<nav.*?</nav>", text, re.S)
    assert [re.findall(r'href="#(\w+)"', m) for m in menus] == [["small", "other"]] * 2
    assert [re.findall(r'href="#(\w+)" aria-current="true"', m) for m in menus] == [["small"], ["other"]]
    assert Balance(text).open == [] and text.count("<h1>") == 1


def test_the_first_benchmark_shows_when_the_hash_names_none():
    """A browser that does not know `:has` shows every section."""
    *_, text = two()
    rule = re.search(r"@supports selector\(:has\(a\)\) \{(.*?)\n\}", text, re.S)[1]
    assert "section { display: none; }" in rule and "section:target" in rule
    assert "main:not(:has(> section:target)) > section:first-of-type" in rule


SORTED = ("GpuUnload | 400 3200\n  GpuAccumulateBatchesAndSort: lanes=1 | 400 3200\n"
          + scan("f", "a", 4, depth=2))


def test_a_benchmark_with_no_fused_run_and_no_masks():
    b = benchmark({"q2": raw("f", "ab", "d")})
    b.today = None
    text = words(b)
    assert "1 query with 2 scans of 2 tables run in 1 cluster" in text
    assert "1 scan of 1 table run" in words(benchmark({"q3": counting("f", "b")}))
    assert "no fused run is recorded" in text and "Loaded, today's fused run Loaded, new plan" in text
    assert "None" not in text and "largest savings" not in text


def test_the_page_names_the_sizes_that_come_from_a_file_and_the_runs_of_another_mode():
    texts = {"q2": raw("f", "ab", "d"), "q3": counting("f", "b")}
    assert "All sizes are from the recorded runs at sf40." in words(benchmark(texts))
    file = MeasuredTable([100] * 6, {c: Column(8, False) for c in "ab"})
    text = words(benchmark(texts, sizes={"f": file}, other_mode={"q3": "tp4_sized"}))
    assert ("The loads of f are sized from its file, and all else from the recorded runs at sf40. "
            "The recorded run of q3 is in the mode tp4_sized .") in text
    assert "All sizes" not in text


def test_the_sides_of_a_table_add_up_to_its_scans():
    """The scan of `sorted` feeds a sort, and the others a build, a probe and an aggregate."""
    b = benchmark({"q1": self_join(), "q3": counting("f", "b"), "sorted": SORTED})
    table = render_page([b]).partition("Passes and scans per table")[2].partition("</table>")[0]
    heads, *rows = [re.findall(r"<t[hd][^>]*>(.*?)</t[hd]>", r) for r in re.findall(r"<tr>(.*?)</tr>", table)]
    cells = dict(zip(heads, next(r for r in rows if r[0] == "f")))
    assert [cells[s] for s in ("Scans", "Probe", "Aggregate", "Build", "Other")] == ["4", "1", "1", "1", "1"]


def test_the_summary_has_the_benchmarks_side_by_side_above_the_links():
    first, second, text = two()
    head = text[:text.index("<nav")]
    rows = [re.findall(r"<t[hd][^>]*>(.*?)</t[hd]>", r) for r in re.findall(r"<tr>(.*?)</tr>", head)]
    assert rows[0][1:] == ["small, sf40", "Other, sf40"]
    cells = {r[0]: r[1:] for r in rows[1:]}
    assert cells["Passes / scans"] == [f"{len(b.passes)} / {len(b.scans)}" for b in (first, second)]
    assert cells["Loaded, new plan"] == [size(first.loaded), size(second.loaded)]
    assert [name.split(",")[0] for name in cells] == [
        "Passes / scans", "Loaded", "Loaded", "Peak", "Processing", "Rows to joins and aggregates"]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
