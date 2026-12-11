"""The engine's numbering over the corpus's clusters (`multijoin.numbered`, `join_order.numbering`):
each loader numbered in the order its plan golden prints it, and each cluster's relations told
apart by their loaders' ordinals, so DPhyp's numbering of them is the engine's whatever order
the optimizer discovered them in. Reads the plan goldens only."""

from __future__ import annotations

if __package__ in (None, ""):  # allow `python scripts/exec_model/tests/optimizer/<file>.py`
    import pathlib as _pathlib, sys as _sys

    _sys.path.insert(0, str(_pathlib.Path(__file__).resolve().parents[4]))
    __package__ = "scripts.exec_model.tests.optimizer"

from ..harness import main
from ...optimizer.join_order import numbering
from ...optimizer.multijoin import clusters, loader_ordinal, numbered
from ...plans.engine_plan import EngineNode, read_plans
from ...plans.goldens import BENCHES, MODES, ROOT, sections


def corpus():
    for bench in BENCHES:
        for mode in MODES:
            path = ROOT / "goldens" / f"{bench}.sf1" / f"{mode}.plans.txt"
            texts = dict(sections(path.read_text()))
            for query, plan in read_plans(path).items():
                if isinstance(plan, EngineNode):
                    yield f"{bench} {mode} {query}", texts[query], numbered(plan)


def test_each_loader_s_ordinal_is_its_line_s_place_among_the_loaders_its_golden_prints():
    for label, text, plan in corpus():
        printed = [line.split("table=")[1].split(",")[0] for line in text.splitlines()
                   if line.lstrip().startswith("GpuLoadParquet: table=")]
        stack, found = [plan], []
        while stack:
            node = stack.pop()
            if node.kind == "GpuLoadParquet":
                found.append((node.ordinal, node.fields["table"]))
            stack.extend(reversed(node.children))
        assert found == list(enumerate(printed)), label


def test_every_cluster_s_relations_hold_distinct_ordinals_and_are_numbered_ascending():
    seen = 0
    for label, _, plan in corpus():
        for cluster in clusters(plan):
            seen += 1
            ordinals = [loader_ordinal(relation.root) for relation in cluster.relations]
            read = [o for o in ordinals if o is not None]
            assert len(set(read)) == len(read), (label, ordinals)
            index = numbering(cluster)
            assert sorted(index) == list(range(len(ordinals))), label
            ranked = [ordinals[r] for r in index]
            assert ranked[:len(read)] == sorted(read) and all(o is None for o in ranked[len(read):]), label
    assert seen > 1000, seen


if __name__ == "__main__":
    raise SystemExit(main(globals()))
