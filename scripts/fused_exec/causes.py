"""The causes that the report gives for a node or an answer that differs from the recording or from
DuckDB. A cause holds a check, and `exec_report.py` stops on a difference whose cause does not
explain it. The texts are the report's, so they use its terms (`report.md.in`).
"""

from dataclasses import dataclass

from measure import price

#: The status note of a wrong answer whose rows are DuckDB's, with rows that tie on every sort key
#: in another order (#306). The Rust check holds such an answer to DuckDB's in any order
#: (`TIES_NOTE` in `peacockdb-core/tests/test_cpu_corpus/fused_exec.rs`).
TIES_NOTE = "#306"


@dataclass(frozen=True)
class NodePlace:
    """A node of a query by its number `index`. `checks` has the `NodeCheck` of each node of the
    query. `tree` is the query's `Recorded` tree, and `schema` the node's output schema."""
    index: int
    checks: list
    tree: object
    schema: list

    @property
    def check(self):
        return self.checks[self.index]

    def number(self, node):
        return next(at for at, n in enumerate(self.tree.nodes) if n is node)


@dataclass(frozen=True)
class AnswerPlace:
    """The status and the note of a query's answer."""
    status: str
    note: str


@dataclass(frozen=True, eq=False)
class Cause:
    """`text` goes in the report, and `explains(place)` is true where the cause accounts for every
    difference at the place."""
    name: str
    text: str
    explains: object


def _priced_per_batch(place):
    """The rows meet the recording, and the recorded bytes are the measured ones priced per
    recorded batch in place of all rows at once."""
    c, batches = place.check, place.tree.batches[place.index]
    per_batch = c.bytes - price(place.schema, c.rows) + sum(price(place.schema, n) for n in batches)
    return (c.rows == c.recorded_rows and not c.plan_differs and len(batches) > 1
            and c.recorded_bytes == per_batch)


def _merges_in_lanes(node):
    return node.kind == "GpuMergePartitions" or (node.kind == "GpuAggregateBatches"
                                                 and "final" not in node.fields)


def _lanes(place):
    """The node is between a partial aggregate on lanes and the final aggregate above it, with no
    other node between. The partial aggregate has its recorded rows, and the node has the final
    aggregate's recorded rows, fewer than its own."""
    node, c = place.tree.nodes[place.index], place.check
    if not _merges_in_lanes(node) or c.plan_differs:
        return False
    below = node.children[0]
    while _merges_in_lanes(below):
        below = below.children[0]
    parents = {id(child): n for n in place.tree.nodes for child in n.children}
    above = parents.get(id(node))
    while above is not None and _merges_in_lanes(above):
        above = parents.get(id(above))
    if below.kind != "GpuAggregate" or "final" in below.fields or int(below.fields["lanes"]) < 2:
        return False
    if above is None or above.kind != "GpuAggregateBatches" or "final" not in above.fields:
        return False
    partial, final = place.checks[place.number(below)], place.checks[place.number(above)]
    return partial.rows == partial.recorded_rows and final.recorded_rows == c.rows < c.recorded_rows


def _sort_per_batch(place):
    """A sort with a limit: each recorded batch keeps at most the limit, and the node keeps the
    limit of all its input."""
    node, c = place.tree.nodes[place.index], place.check
    batches = place.tree.batches[place.index]
    if node.kind != "GpuSort" or "fetch" not in node.fields or c.plan_differs or len(batches) < 2:
        return False
    fetch = int(node.fields["fetch"])
    below = place.checks[place.number(node.children[0])]
    return max(batches) <= fetch and c.rows == min(fetch, below.rows)


PRICED_PER_BATCH = Cause(
    "PRICED_PER_BATCH",
    "The rows meet the recording. The H100 counts the bytes of each of its batches alone. In cuDF's "
    "layout, each batch rounds the null bits of each column up to a whole byte. A text column takes "
    "4 more bytes per batch. The executor counts the bytes of all the node's rows at once.",
    _priced_per_batch)
LANES = Cause(
    "LANES",
    "The node is above a partial aggregate on lanes, and below the final aggregate. On the H100, "
    "each lane sends up its own groups, so a group counts once per lane. The executor merges the "
    "lanes at the output of the partial aggregate. So the node has the rows of the final "
    "aggregate, and the partial aggregate has its recorded rows.",
    _lanes)
SORT_PER_BATCH = Cause(
    "SORT_PER_BATCH",
    "The H100 cut the input of this sort with a limit into several batches. The sort keeps at "
    "most its limit of rows in each batch. The executor keeps the limit once, over all the input.",
    _sort_per_batch)
TIES = Cause(
    "TIES",
    "The answer has DuckDB's rows, and rows that tie on every sort key come in another order. The "
    "check of the answers pairs the rows of such a query by position (#306). The Rust check holds "
    "the answer to DuckDB's with the rows in any order. The H100's answer is wrong by #306 too.",
    lambda place: place.status == "wrong" and place.note == TIES_NOTE)
