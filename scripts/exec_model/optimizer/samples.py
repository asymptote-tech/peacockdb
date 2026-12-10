"""A sample of every string column of a dataset, `testdata/stats/<dataset>.samples`, written by
`testdata/gen_samples.py`: a `LIKE` on a base column is estimated as the share of the sample's
values it matches, in place of DuckDB's default 0.2 (q20's first condition, `optimizer.md`,
"Which selectivities enter it").

A section per column, `== <table>.<column> null_ppm=<n>`, its NULL share in parts per million,
then its sampled values one per line: value i of 1,024 is row `floor(i · rows / 1,024)` in file
order, every row of a table under 1,024; a backslash, a newline, a carriage return and a tab are
escaped, and a NULL is `\\N`.
"""

from __future__ import annotations

import hashlib
import json
import pathlib
import re
from dataclasses import dataclass

import pandas as pd

from ..operators.expressions import Col, Like

SIZE = 1024
#: the least share a `LIKE` keeps: half of one sampled value
FLOOR = 1 / (2 * SIZE)
_HEADING = re.compile(r"^== (\S+)\.(\S+) null_ppm=(\d+)$")
_ESCAPES = {"\\": "\\\\", "\n": "\\n", "\r": "\\r", "\t": "\\t"}
_UNESCAPES = {"\\": "\\", "n": "\n", "r": "\r", "t": "\t"}


@dataclass(frozen=True)
class ColumnSample:
    null_ppm: int
    #: the sampled values, None for a NULL
    values: tuple[str | None, ...]


class Samples:
    def __init__(self, columns: dict[tuple[str, str], ColumnSample]):
        self.columns = columns
        self._shares: dict[tuple[str, str, str], float] = {}

    @classmethod
    def load(cls, path: pathlib.Path) -> Samples:
        return cls.parse(path.read_text())

    @classmethod
    def parse(cls, text: str) -> Samples:
        columns, key, values, nulls = {}, None, [], 0
        for line in text.split("\n")[:-1] if text.endswith("\n") else text.split("\n"):
            heading = _HEADING.match(line)
            if heading:
                if key is not None:
                    columns[key] = ColumnSample(nulls, tuple(values))
                key, values, nulls = (heading[1], heading[2]), [], int(heading[3])
            elif key is None:
                raise ValueError(f"a sampled value before any section: {line!r}")
            else:
                values.append(None if line == "\\N" else unescaped(line))
        if key is not None:
            columns[key] = ColumnSample(nulls, tuple(values))
        return cls(columns)

    def share(self, table: str, column: str, pattern: str, negated: bool) -> float | None:
        """The share of a column's rows `LIKE pattern` keeps (`NOT LIKE`, where `negated`): of the
        sample's values, those it matches, at least `FLOOR`, times one less the NULL share. None
        where the column has no sample."""
        sample = self.columns.get((table, column))
        if sample is None:
            return None
        key = (table, column, pattern)
        if key not in self._shares:
            present = pd.DataFrame({"v": pd.Series([v for v in sample.values if v is not None], dtype=object)})
            matched = Like(Col("v"), pattern).evaluate(present).sum() / len(present) if len(present) else 0.0
            self._shares[key] = max(float(matched), FLOOR)
        share = self._shares[key]
        return (1 - share if negated else share) * (1 - sample.null_ppm / 1_000_000)

    def digest(self) -> str:
        """The samples' content, not the file's bytes."""
        content = sorted([*key, sample.null_ppm, list(sample.values)] for key, sample in self.columns.items())
        return hashlib.sha256(json.dumps(content, separators=(",", ":")).encode()).hexdigest()[:16]


def samples_path(directory: pathlib.Path) -> pathlib.Path:
    """Where a dataset directory's samples live, beside its statistics sidecar."""
    return directory.parent / "stats" / f"{directory.name}.samples"


def escaped(value: str) -> str:
    return "".join(_ESCAPES.get(char, char) for char in value)


def unescaped(line: str) -> str:
    return re.sub(r"\\(.)", lambda match: _UNESCAPES[match[1]], line)
