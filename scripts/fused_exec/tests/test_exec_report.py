"""`exec_report.py`: the report from the files of a run, and the sentences that need new words."""

import pathlib
import re
import tempfile

import small_batch
import trees
from exec_report import BenchmarkRun, Unfit, render_report
from harness import main, raises
from outputs import read_statuses, statuses_text
from test_execute import BUDGET, TREES, run


def benchmark(statuses=None, causes=None, node_causes=None, sizes=None, plan=None, bound=0):
    out, _ = run(pathlib.Path(tempfile.mkdtemp()))
    names = list(read_statuses(out["status"].read_text()))
    known = {n: ("ok", "-") for n in names} | (statuses or {})
    # The small trees give made-up bytes; the recording here is the run's own sizes.
    recorded = trees.sized_queries(out["sizes"])
    if sizes:
        out["sizes"].write_text(sizes(out["sizes"].read_text()))
    text, _, _ = small_batch.planned(TREES, 1, BUDGET)
    return BenchmarkRun("tpch", plan(text) if plan else text, out["sizes"],
                        statuses_text(names, known), recorded, small_batch.GROUP, None, causes,
                        node_causes, bound)


def test_a_run_whose_answers_meet_gives_its_figures():
    text = render_report([benchmark()])
    assert "| TPC-H | 3 | 3 | 0 |" in text
    assert "Every query meets DuckDB's answer." in text
    assert "| TPC-H | 26 | 0 | 0 | 1 | 0 |" in text
    # Above the union of q4, the Left join adds its 4 unmatched rows by the second line. So the
    # join gets 2 and 5 of its 7 rows from the two lines, in place of 2/3 and 1/3.
    assert "On TPC-H, 4 of 6 such shares differ from the plan, by 0.3810 at most." in \
        " ".join(text.split())
    assert "| TPC-H | 3 | lineitem |" in text
    assert "On TPC-H, 1 mask filter passes 0.2500 of the rows that it reads." in " ".join(text.split())
    assert "{" not in text


GIB = 1 << 30
#: The modelled peaks of the three passes of the small plan, and the peaks of a larger run.
SMALL = (240, 556, 1158)
LARGE = (2 * GIB, 3 * GIB, 4 * GIB)


def larger(text):
    for small, large in zip(SMALL, LARGE):
        text = text.replace(f"peak total={small} ", f"peak total={large} ", 1)
    return text


def host_of(text):
    """The run on a host of 8 cores and 32 GiB, with 1 GiB before the first pass. Each pass holds
    twice its modelled peak above that."""
    lines = []
    for line in text.splitlines():
        if line.startswith("pass "):
            number = int(re.search(r" number=(\d+)", line)[1])
            line = re.sub(r"peak_rss=\d+", f"peak_rss={GIB + 2 * LARGE[number - 1]}", line)
        elif line.startswith("run "):
            line = (f"run seconds=600.0 threads=8 cores=8 ram={32 * GIB} polars=2.2.0 "
                    f"pyarrow=19.0.0 base_rss={GIB}")
        lines.append(line)
    return "\n".join(lines) + "\n"


def test_the_memory_of_a_run_sizes_a_host_for_a_cluster_at_the_budget():
    text = render_report([benchmark(sizes=host_of, plan=larger)])
    assert "| TPC-H | 8 | 32 | 8 | 2.2.0 | 19.0.0 | 10 | 9.0 | 1.0 | 2.00 |" in text
    assert "| TPC-H | 3 | lineitem | 3 | 0 | 9.0 | 4.0 | 2.00 |" in text
    assert "about 125.2 GiB (modelled): 2.00 times the budget of 62.1 GiB, plus a base of 1.0 GiB." in \
        " ".join(text.split())


def test_the_minutes_of_a_resumed_run_are_those_of_its_passes():
    def resumed(text):
        return host_of(text).replace(f"base_rss={GIB}", f"base_rss={GIB} resumed=1")
    text = render_report([benchmark(sizes=resumed, plan=larger)])
    assert "| TPC-H | 8 | 32 | 8 | 2.2.0 | 19.0.0 | 10, resumed | 9.0 |" in text


def test_a_pass_of_a_small_modelled_peak_gives_no_ratio():
    text = render_report([benchmark()])
    assert "| TPC-H | 3 | lineitem | 3 | 0 |" in text and " | 0.0 | - |" in text
    assert "No pass has a modelled peak of 1 GiB or more, so these runs size no host." in \
        " ".join(text.split())


def test_the_states_that_repeat_in_the_pass_with_the_modelled_peak_stand_beside_the_bound():
    def peak_first(text):
        # The first pass, where q1's partial aggregate takes the rows, has the modelled peak.
        return text.replace("peak total=240 ", "peak total=99999 ", 1)

    def repeated(text):
        # The partial aggregate of q1 keeps 1 GiB more in its states than it gives.
        head, _, rest = text.partition("== q1\n")
        lines = rest.splitlines()
        at = next(i for i, line in enumerate(lines) if line.startswith("      GpuAggregate:")) + 1
        kept = int(re.search(r"batch_bytes=\[\[(\d+)\]\]", lines[at])[1]) + GIB
        lines[at] = re.sub(r"state_bytes=\d+", f"state_bytes={kept}", lines[at])
        return head + "== q1\n" + "\n".join(lines) + "\n"
    text = render_report([benchmark(sizes=repeated, plan=peak_first, bound=3 * GIB)])
    assert "| TPC-H | 1 | 1.0 | 3.0 |" in text


def test_a_status_that_the_check_has_not_set_needs_the_check():
    with raises(Unfit, "the Rust check"):
        render_report([benchmark({"q3": ("unverified", "-")})])


def test_a_wrong_answer_needs_its_cause():
    with raises(Unfit, "the cause of TPC-H q3"):
        render_report([benchmark({"q3": ("wrong", "#401")})])
    text = render_report([benchmark({"q3": ("wrong", "#401")},
                                    causes={"q3": "Its recorded tree drops a null key (#401)."})])
    assert "- TPC-H q3: Its recorded tree drops a null key (#401)." in text


def test_a_node_whose_rows_differ_needs_its_cause():
    def one_less(text):
        return text.replace("batch_rows=[[6]]", "batch_rows=[[5]]", 1)
    with raises(Unfit, "differs from the recording"):
        render_report([benchmark(sizes=one_less)])
    text = render_report([benchmark(sizes=one_less, node_causes={("q1", 0): "A partial aggregate."})])
    assert "- TPC-H q1, node 0: A partial aggregate." in text


def test_the_cause_of_one_node_explains_no_other_node_of_its_query():
    def one_less(text):
        return text.replace("batch_rows=[[6]]", "batch_rows=[[5]]", 1)
    with raises(Unfit, "node 0 of q1 differs from the recording"):
        render_report([benchmark(sizes=one_less, node_causes={("q1", 1): "Another node."})])



def test_a_mask_that_hides_other_rows_than_the_plan_needs_its_cause():
    def one_more(text):
        assert " hidden=9" in text
        return text.replace(" hidden=9", " hidden=10", 1)
    with raises(Unfit, "differs from the recording"):
        render_report([benchmark(sizes=one_more)])


def test_a_union_that_gets_another_share_than_the_plan_needs_its_cause():
    def moved(text):
        # Of the 3 rows of the union in q4, the first branch brings 2 and the second 1.
        assert text.count("by=q4/1:2,q4/2:1") == 2
        return text.replace("by=q4/1:2,q4/2:1", "by=q4/1:1,q4/2:2")
    with raises(Unfit, "differs from the recording"):
        render_report([benchmark(sizes=moved)])


def test_a_run_that_lacks_a_query_of_the_plan_is_refused():
    with raises(Unfit, "the run lacks a query of the plan"):
        render_report([benchmark(sizes=lambda text: text.split("\n== q4\n")[0] + "\n")])


def test_a_run_with_other_passes_than_the_plan_is_refused():
    def one_pass_less(text):
        first = next(line for line in text.splitlines() if line.startswith("pass "))
        return text.replace(first + "\n", "", 1)
    with raises(Unfit, "other passes than the plan"):
        render_report([benchmark(sizes=one_pass_less)])


if __name__ == "__main__":
    raise SystemExit(main(globals()))
