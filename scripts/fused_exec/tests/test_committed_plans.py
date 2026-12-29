"""Each committed plan meets every check of the executor that needs no rows. The types of the tables
come from the scans of the sf1 plans, so the trees that match no sf1 tree are built here too."""

import support  # noqa: F401  (the import paths first)
import trees
from engine import Batch
from harness import main
from recorded import recorded
from schemas import catalog, sf1_match
from widths import GROUP_ROWS, Widths

PLANS = trees.REPO / "llm-wiki" / "artifacts" / "fused-plan"


def test_every_committed_plan_meets_the_checks_of_the_executor():
    for dataset in trees.DATASETS:
        queries = recorded(dataset)
        widths = Widths([s for q in trees.recorded_queries(dataset).values() for s in q.scans],
                        GROUP_ROWS, trees.measured(dataset))
        copies = {name: sf1_match(dataset, name, r.root) for name, r in queries.items()}
        batch = Batch((PLANS / f"{dataset}.txt").read_text(), queries, {}, widths, catalog(dataset),
                      copies)
        batch.check()


if __name__ == "__main__":
    raise SystemExit(main(globals()))
