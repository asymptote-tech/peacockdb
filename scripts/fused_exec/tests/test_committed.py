"""The committed outputs against the plans. Each query of each plan has an answer and a status.
Its tree has the measured rows of every node. `<ds>.txt` and the report follow from the committed
files."""

import support  # noqa: F401
import trees
from exec_report import ARTIFACTS, REPORT, BenchmarkRun, comparison_of, render_report
from execute import PLANS, paths
from harness import main
from outputs import read_statuses
from recorded import recorded
from text import parse


def planned(dataset):
    return [n for c in parse((PLANS / f"{dataset}.txt").read_text()).clusters for n in c.queries]


def test_each_query_of_each_plan_has_an_answer_and_a_status():
    for dataset in trees.DATASETS:
        out, names = paths(dataset), planned(dataset)
        sections = dict(trees.sections(out["result"].read_text()))
        assert sorted(sections, key=trees.number) == sorted(names, key=trees.number), dataset
        failed = [n for n, body in sections.items() if body.startswith("failed:")]
        assert not failed, (dataset, failed)
        assert sorted(read_statuses(out["status"].read_text())) == sorted(names), dataset


def test_each_node_of_each_query_has_its_measured_rows():
    for dataset in trees.DATASETS:
        sized = trees.sized_queries(paths(dataset)["sizes"])
        trees_of = recorded(dataset)
        assert sorted(sized) == sorted(planned(dataset)), dataset
        for name, query in sized.items():
            was = trees_of[name].flow_query
            assert [(n.kind, n.params) for n in query.nodes] == [(n.kind, n.params) for n in was.nodes], \
                (dataset, name)
            text = paths(dataset)["sizes"].read_text().split(f"\n== {name}\n")[1].split("\n== ")[0]
            assert text.count("batch_rows=") == len(query.nodes), (dataset, name)


def test_the_comparison_follows_from_the_committed_files():
    for dataset in trees.DATASETS:
        assert (ARTIFACTS / f"{dataset}.txt").read_text() == comparison_of(dataset), dataset


def test_the_report_follows_from_the_committed_files():
    runs = [BenchmarkRun.committed(dataset) for dataset in trees.DATASETS]
    assert REPORT.read_text() == render_report(runs)


if __name__ == "__main__":
    raise SystemExit(main(globals()))
