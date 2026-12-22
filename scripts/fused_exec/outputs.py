"""The files that a run writes, and their readers. Each header says what its file holds.

`<ds>.sizes.txt` holds each tree as recorded, with the measured rows and bytes of each node.

`fused-exec-status.tsv` has a row per query: its status against DuckDB's answer, and a note. The
Rust check sets the statuses (`ok`, `wrong`, `unverified`), and a new query starts `unverified`.

`<ds>.txt` holds each node beside its recording, and beside the plan where it has a mask or a share.
"""

import re
from dataclasses import dataclass, field

import trees
from engine import SHARE_ROUNDING

STATUS_COLUMNS = "query\tstatus\tnote"

SIZES_HEADER = """\
# The rows and bytes of each node of {dataset} at sf{sf}, as the executor of the fused plan measured
# them. `hidden` is the rows that a mask hides. `by` has the rows that each line of the plan brings.
# `state_rows` and `state_bytes` are the partial states that an aggregate keeps until its merge.
# A `pass` line has a pass of the run: its chunks, its seconds and the peak of resident bytes. The
# `run` line has the whole run, the host's cores and RAM bytes, the versions, and the resident bytes
# before the first pass (`base_rss`).
"""
COMPARISON_HEADER = """\
# Each query of {dataset} at sf{sf}: its answer against DuckDB's (`ok`, `wrong` or `unverified`).
# Then each node of its tree: the measured rows and bytes, then the recorded ones.
# A node under a mask: the rows that it reads (`read`) and hides, then the plan's. A mask filter
# gives the part of its rows read that it passes (`passed`).
# `share`: the part of a node's rows that a line of the plan brings, planned and measured.
# Above a union, the plan's share is modelled, and only a union's own share must match.
# A `*` marks a node that differs from the recording or from the plan.
"""


@dataclass(frozen=True)
class PassFigures:
    cluster: int
    number: int
    table: str
    chunks: int
    seconds: float
    peak_rss: int


def pass_line(p):
    return (f"pass cluster={p.cluster} number={p.number} table={p.table} chunks={p.chunks} "
            f"seconds={p.seconds:.1f} peak_rss={p.peak_rss}")


def query_sizes(name, recorded, result):
    """The section of one query: its `Recorded` tree and its `QueryResult`."""
    lines = [f"== {name}"]
    for at, (line, tally) in enumerate(zip(recorded.lines, result.tallies)):
        indent = " " * (len(line) - len(line.lstrip()) + 2)
        hidden = f" hidden={tally.hidden}" if tally.hidden else ""
        by = ",".join(f"{line_of}:{rows}" for (line_of, node), rows in result.brought.items()
                      if node == at and rows)
        state = result.states.get(at)
        kept = f" state_rows={state.rows} state_bytes={state.bytes}" if state else ""
        lines += [line, f"{indent}batch_rows=[[{tally.rows}]] batch_bytes=[[{tally.bytes}]]"
                        f"{hidden}{f' by={by}' if by else ''}{kept}"]
    return "\n".join(lines) + "\n"


def sizes_head(dataset, sf, passes, run):
    """The header, the `pass` lines and the `run` line, whose values `run` has by name."""
    lines = [SIZES_HEADER.format(dataset=dataset, sf=sf).rstrip("\n"), *map(pass_line, passes),
             "run " + " ".join(f"{key}={value}" for key, value in run.items())]
    return "\n".join(lines) + "\n"


def sizes_text(dataset, sf, queries, passes, run):
    """`queries` has, per query, its `Recorded` tree and its `QueryResult`, in plan order."""
    return sizes_head(dataset, sf, passes, run) + "".join(
        query_sizes(name, recorded, result) for name, (recorded, result) in queries.items())


def read_passes(text):
    """The `pass` lines of a sizes text, and the `run` line's values."""
    passes, run = [], {}
    for line in text.partition("\n== ")[0].splitlines():
        word, _, rest = line.partition(" ")
        values = dict(item.split("=", 1) for item in rest.split()) if word in ("pass", "run") else {}
        if word == "pass":
            passes.append(PassFigures(int(values["cluster"]), int(values["number"]), values["table"],
                                      int(values["chunks"]), float(values["seconds"]),
                                      int(values["peak_rss"])))
        elif word == "run":
            run = values
    return passes, run


@dataclass(frozen=True)
class Extras:
    """Of one node in a sizes file: the rows that a mask hides, and the rows by line of the plan.
    An aggregate has its partial states too."""
    hidden: int = 0
    by: dict = field(default_factory=dict)
    state_rows: int | None = None
    state_bytes: int | None = None


def node_extras(text):
    """Per query, the `Extras` of each node, in pre-order."""
    out = {}
    for name, body in trees.sections(text):
        sized = [line for line in body.splitlines() if "batch_rows=" in line]
        out[name] = [Extras(_number(line, "hidden") or 0,
                            {at: int(rows) for at, _, rows in (item.rpartition(":") for item in
                                                                b[1].split(","))}
                            if (b := re.search(r" by=(\S+)", line)) else {},
                            _number(line, "state_rows"), _number(line, "state_bytes"))
                     for line in sized]
    return out


def _number(line, key):
    found = re.search(rf" {key}=(\d+)", line)
    return int(found[1]) if found else None


@dataclass(frozen=True)
class PlanLine:
    """A node line of the plan: the line it is on (`q/n` for a scan, `q@node` for a stored
    result), and the node's figures there."""
    line: str
    node: int
    kind: str
    rows: int
    hides: int | None
    share: str


def plan_lines(plan):
    """Per query, the node lines of a parsed plan."""
    out = {}
    for cluster in plan.clusters:
        for one in cluster.passes:
            for owner in (*one.scans, *one.events):
                at = (f"{owner.query}/{owner.scan}" if owner.scan is not None
                      else f"{owner.query}@{owner.values['node']}")
                out.setdefault(owner.query, []).extend(
                    PlanLine(at, n.node, n.kind, n.rows, n.hides, n.share) for n in owner.nodes)
    return out


@dataclass(frozen=True)
class NodeCheck:
    """One node measured against its recording, and against the plan where a mask or a share
    gives it a figure. `mask` is `(read, plan rows, hidden, hides)`; `shares` has per line
    `(line, plan share, measured share, compared)`. `plan_differs` is true where the mask or a
    union's share differs from the plan, and `differs` where that or the rows or bytes differ."""
    index: int
    kind: str
    rows: int
    recorded_rows: int
    bytes: int
    recorded_bytes: int
    mask: tuple | None
    shares: list
    plan_differs: bool
    differs: bool


def node_checks(recorded, measured, extras, lines):
    """A `NodeCheck` per node of one query. `lines` has the query's `PlanLine`s."""
    of_node = {}
    for line in lines:
        of_node.setdefault(line.node, []).append(line)
    out = []
    for got, was, extra in zip(measured.nodes, recorded.nodes, extras):
        mine = of_node.get(got.index, [])
        masked = next((x for x in mine if x.hides is not None or x.rows != was.rows), None)
        mask = None
        plan_differs = False
        if masked is not None:
            mask = (got.rows + extra.hidden, masked.rows, extra.hidden, masked.hides)
            plan_differs = mask[0] != mask[1] or (masked.hides is not None and mask[2] != mask[3])
        shares = []
        whole = sum(extra.by.values())
        for line in mine:
            if line.share == "1.0000":
                continue
            share = extra.by.get(line.line, 0) / whole if whole else 0.0
            compared = line.kind == "GpuUnion"
            shares.append((line.line, line.share, share, compared))
            plan_differs |= compared and abs(share - float(line.share)) > SHARE_ROUNDING
        differs = plan_differs or (got.rows, got.bytes) != (was.rows, was.bytes)
        out.append(NodeCheck(got.index, got.kind, got.rows, was.rows, got.bytes, was.bytes, mask,
                             shares, plan_differs, differs))
    return out


def passed_share(read, hidden):
    """The part of the rows read that a mask passes."""
    return (read - hidden) / read if read else 1.0


def read_statuses(text):
    """`{query: (status, note)}` of a status file."""
    lines = text.splitlines()
    if not lines or lines[0] != STATUS_COLUMNS:
        raise ValueError(f"a status file starts with the line {STATUS_COLUMNS!r}")
    out = {}
    for line in lines[1:]:
        query, status, note = line.split("\t")
        out[query] = (status, note)
    return out


def statuses_text(names, known):
    """A row per query of `names`. A query of `known` keeps its status and note."""
    rows = [STATUS_COLUMNS]
    for name in names:
        status, note = known.get(name, ("unverified", "-"))
        rows.append(f"{name}\t{status}\t{note}")
    return "\n".join(rows) + "\n"


def comparison_text(dataset, sf, recorded, measured, statuses, extras, lines):
    """`recorded` and `measured` have a `trees.Query` per query; `statuses` the status rows;
    `extras` and `lines` the `node_extras` and `plan_lines` of each query."""
    out = [COMPARISON_HEADER.format(dataset=dataset, sf=sf).rstrip("\n")]
    for name, query in measured.items():
        status, note = statuses.get(name, ("unverified", "-"))
        out.append(f"== {name} answer={status}" + (f" note={note}" if note != "-" else ""))
        for c in node_checks(recorded[name], query, extras[name], lines.get(name, [])):
            text = (f"  {c.index} {c.kind} rows={c.rows} recorded={c.recorded_rows} "
                    f"bytes={c.bytes} recorded={c.recorded_bytes}")
            if c.mask is not None:
                read, planned, hidden, hides = c.mask
                text += f" read={read} plan={planned}"
                if hides is not None:
                    text += f" hidden={hidden} hides={hides} passed={passed_share(read, hidden):.4f}"
            out.append(text + (" *" if c.differs else ""))
            for line, planned, share, compared in c.shares:
                mark = " *" if compared and abs(share - float(planned)) > SHARE_ROUNDING else ""
                out.append(f"    share {line} plan={planned} measured={share:.4f}{mark}")
    return "\n".join(out) + "\n"
