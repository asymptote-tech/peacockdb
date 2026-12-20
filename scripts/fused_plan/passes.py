"""What one pass over a table reads: the union of its scans' columns and row groups, in chunks."""

from dataclasses import dataclass
from itertools import groupby

CHUNK_BYTES = 4 << 30


@dataclass(frozen=True)
class Chunk:
    """One read call. `scan_rows` is, per scan of the pass, how many of these rows it needs."""
    rows: int
    bytes: int
    scan_rows: tuple


@dataclass(frozen=True)
class Read:
    """A pass's reading. `runs` has each stretch of row groups with one set of columns."""
    bytes: int
    runs: tuple
    chunks: tuple

    @property
    def groups(self):
        return sum(len(groups) for _, groups in self.runs)


class Tables:
    """The reads of a set of scans, under one chunk limit."""

    def __init__(self, widths, chunk_bytes=CHUNK_BYTES):
        self.widths, self.chunk_bytes = widths, chunk_bytes
        self._known = {}

    def read(self, scans):
        key = tuple(id(s) for s in scans)
        if key not in self._known:
            # The scans are kept so that no later object takes the id of one of them.
            self._known[key] = (self._read(scans), scans)
        return self._known[key][0]

    def _read(self, scans):
        table = scans[0].table
        pieces = self._segments(scans)
        runs = [(columns, list(run)) for columns, run in groupby(pieces, key=lambda p: p[0])]
        chunks = [c for columns, run in runs for c in self._chunks(table, columns, run, scans)]
        total = sum(c[1] for c in chunks)
        if len(scans) == 1:
            scale, total = scans[0].bytes / total, scans[0].bytes
            chunks = [(rows, size * scale, each) for rows, size, each in chunks]
        whole = tuple((columns, tuple(g for p in run for g in p[2])) for columns, run in runs)
        return Read(round(total), whole,
                    tuple(Chunk(rows, round(size), each) for rows, size, each in chunks))

    @staticmethod
    def _segments(scans):
        """`(columns, needing scans, row groups)` of each stretch of needed row groups that the
        same scans need."""
        alike, member, out = {}, {}, []
        for at, scan in enumerate(scans):
            alike.setdefault(scan.row_groups, []).append(at)
        if len(alike) == 1:
            columns = frozenset().union(*(s.columns for s in scans))
            return [(columns, tuple(range(len(scans))), list(scans[0].row_groups))]
        for groups, needing in alike.items():
            for group in groups:
                member[group] = member.get(group, ()) + tuple(needing)
        for needing, stretch in groupby(sorted(member), key=member.get):
            columns = frozenset().union(*(scans[at].columns for at in needing))
            out.append((columns, needing, list(stretch)))
        return out

    def _chunks(self, table, columns, run, scans):
        (sizes, factor), out = self.widths.measure(table, columns), []
        group_rows = self.widths.group_rows(table)
        rows, size, each = 0, 0, [0] * len(run)

        def end_chunk():
            needed = [0] * len(scans)
            for (_, needing, _), n in zip(run, each):
                for at in needing if n else ():
                    needed[at] += n
            out.append((rows, size * factor, tuple(needed)))

        for at, (_, _, groups) in enumerate(run):
            for group in groups:
                n, more = group_rows[group], sizes[group]
                if rows and (size + more) * factor > self.chunk_bytes:
                    end_chunk()
                    rows, size, each = 0, 0, [0] * len(run)
                rows += n
                size += more
                each[at] += n
        end_chunk()
        return out
