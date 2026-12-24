"""What one query keeps on the device between, during and after the passes.

A query's state is the scans that have ended and the scans whose rows are held. `step` feeds a
pass to the query. It gives the bytes that the query keeps, the events after the pass, and the next
state. The held rows are not in these bytes: scans of several queries can hold one shared copy, so
`cluster.py` counts them. A stored result counts whole from its first rows on.
"""

from dataclasses import dataclass
from functools import cached_property

from flow import Stored, Stream


#: In place of the joins passed: the scan's own columns are held, and no node of its path has run.
COLUMNS = -1


@dataclass(frozen=True)
class State:
    """`ended` is a set of scan numbers. `held` has, per scan whose rows are held, the number of
    joins that they have passed, or `COLUMNS`."""
    ended: frozenset
    held: tuple = ()


@dataclass(frozen=True)
class HoldPoint:
    """Where the rows of a waiting scan stop. `filtered` is true when a filter is before it."""
    passed: int
    bytes: int
    rows: int
    filtered: bool


@dataclass(frozen=True)
class Event:
    """Work after a pass. `kind` is `replay` for held rows that go on, and `drain` for a stored
    result that does. It is `finish` for the rows that a finish-only join gives at its end. The query
    keeps `kept` bytes during the event, and the nodes of the stream make `made` bytes."""
    kind: str
    stream: Stream | None
    stored: Stored | None
    kept: int
    made: int
    nodes: tuple = ()

    @property
    def bytes(self):
        return self.kept + self.made


@dataclass(frozen=True)
class Step:
    """The bytes kept while the pass runs, when it has ended, and after the events. `outputs` has,
    per scan fed, the bytes that its nodes make over the whole pass."""
    state: State
    during: int
    ended: int
    outputs: dict
    events: tuple
    released: tuple
    after: int


def until(scan, passed):
    """The nodes of a scan's path before the join number `passed`."""
    if passed == COLUMNS:
        return []
    join = scan.builds[passed].node.parent
    return scan.nodes[:scan.nodes.index(join)] if join in scan.nodes else scan.nodes


class QueryMemory:
    def __init__(self, flow, chunk_bytes):
        self.flow, self.chunk_bytes = flow, chunk_bytes
        self.start = State(frozenset())
        self._steps, self._split = {}, {}

    def ready(self, state):
        return self._unfed(state)[0]

    def waiting(self, state):
        return self._unfed(state)[1]

    def _unfed(self, state):
        """The scans that no pass fed yet, as `(ready, waiting)`."""
        if state not in self._split:
            held = {n for n, _ in state.held}
            left = [s for s in self.flow.scans if s.number not in state.ended | held]
            ready = {s.number for s in left if s.needs <= state.ended}
            self._split[state] = ready, {s.number for s in left} - ready
        return self._split[state]

    def is_done(self, state):
        return len(state.ended) == len(self.flow.scans)

    def hold_point(self, state, number):
        scan = self.flow.scans[number]
        passed = next(i for i, b in enumerate(scan.builds) if not b.scans <= state.ended)
        before = until(scan, passed)
        rows, size = scan.last_copy(before)
        return HoldPoint(passed, size, rows, any(n.kind == "GpuFilter" for n in before))

    def columns_point(self, number):
        """The hold of a scan's own columns, before any node of its path."""
        source = self.flow.scans[number].source
        return HoldPoint(COLUMNS, source.bytes, source.rows, False)

    def step(self, state, fed, held):
        """The step of a pass that ends the scans `fed`, and holds the rows of `held`, which has
        `(scan number, joins passed)`."""
        key = (state, fed, held)
        if key not in self._steps:
            self._steps[key] = _Walk(self, state).run(fed, held)
        return self._steps[key]

    def stored(self, state):
        """The stored results that the query keeps in `state`, between two passes."""
        return _Walk(self, state).live()


class _Walk:
    """The streams of one query that have ended, from one state to the next."""

    def __init__(self, memory, state):
        self.memory, self.flow = memory, memory.flow
        self.ended = set(state.ended)
        self.held = dict(state.held)
        self.done = {id(s) for s in self.flow.streams if self._has_ended(s)}
        #: The finish-only joins that have given their rows.
        self.given = {id(k) for k in self.flow.stored
                      if k.kind == "finish" and self._is_complete(k)}

    def _has_ended(self, stream):
        if stream.number is not None:
            return stream.number in self.ended
        return (stream.start.scans | stream.needs) <= self.ended

    def _is_complete(self, kept):
        return all(id(s) in self.done for s in kept.feeders)

    def _is_released(self, kept):
        if kept.kind == "build":
            if any(s.sink.kind == "finish" and s.builds[-1] is kept and id(s.sink) not in self.given
                   for s in kept.probes):
                return False
            return all(id(s) in self.done or
                       self.held.get(s.number, 0) > s.builds.index(kept) for s in kept.probes)
        return kept.reader is None or id(kept.reader) in self.done

    def live(self):
        out = []
        for kept in self.flow.stored:
            if kept.kind == "finish":
                started = id(kept) in self.given
            else:
                started = any(id(s) in self.done for s in kept.feeders)
            if started and not self._is_released(kept):
                out.append(kept)
        return out

    def _bytes(self, sink=None):
        """What the query keeps, and `sink` if its first rows are only now on their way."""
        return sum({id(k): k.bytes for k in (*self.live(), *([sink] if sink else []))}.values())

    def run(self, fed, held):
        scans, outputs = self.flow.scans, {}
        for n in fed:
            if not scans[n].needs <= self.ended:
                raise ValueError(f"{self.flow.query.name}: scan {n} waits for a build side")
            outputs[n] = scans[n].made(scans[n].nodes)
        for n, passed in held:
            outputs[n] = scans[n].made(until(scans[n], passed))
        sinks = {id(scans[n].sink): scans[n].sink for n in fed if scans[n].sink.kind != "finish"}
        during = sum(({id(k): k.bytes for k in self.live()}
                      | {at: k.bytes for at, k in sinks.items()}).values())
        self._feed(fed, held)
        ended = self._bytes()
        events, released = self._events()
        state = State(frozenset(self.ended), tuple(sorted(self.held.items())))
        return Step(state, during, ended, outputs, tuple(events), tuple(released), self._bytes())

    def _feed(self, fed, held):
        self.ended |= set(fed)
        self.done |= {id(self.flow.scans[n]) for n in fed}
        self.held |= dict(held)

    def _events(self):
        """The work that the pass made possible, one stream at a time, in the order of the tree."""
        events, released = [], []
        while True:
            events += self._finishes()
            stream = next(filter(self._can_run, self.flow.streams), None)
            if stream is None:
                return events, released
            share, kind, nodes = 1.0, "drain", stream.nodes
            if stream.number is not None:
                kind = "replay"
                size = self._held_bytes(stream)
                share = min(1.0, self.memory.chunk_bytes / size) if size else 1.0
                nodes = nodes[len(until(stream, self.held[stream.number])):]
            sink = stream.sink if stream.sink.kind != "finish" else None
            made = round(stream.made(nodes) * share)
            events.append(Event(kind, stream, None, self._bytes(sink), made, tuple(nodes)))
            if stream.number is not None:
                released.append(stream.number)
                self.ended.add(stream.number)
                del self.held[stream.number]
            self.done.add(id(stream))

    def _finishes(self):
        for kept in self.flow.stored:
            if kept.kind == "finish" and id(kept) not in self.given and self._is_complete(kept):
                yield Event("finish", None, kept, self._bytes(kept), 0)
                self.given.add(id(kept))

    def _held_bytes(self, stream):
        return stream.last_copy(until(stream, self.held[stream.number]))[1]

    def _can_run(self, stream):
        """True for a stream whose rows are all in memory, and whose builds are all complete. The
        scans under a build can have ended while a state between them and the build has not gone on."""
        if id(stream) in self.done or not all(map(self._is_complete, stream.builds)):
            return False
        if stream.number is not None:
            return stream.number in self.held
        if stream.start.kind == "finish":
            return id(stream.start) in self.given
        return self._is_complete(stream.start)
