"""Today's policy, simulated from the unfused trees.

One shared read per file over the union of its scans' columns and row groups, FIFO admission
under the cap rule, and the hold rule (a buffer or a re-read) for each reader that must wait. It
follows `prototypes/fuser` (`fuse.rs`, `cap.rs`, `holds.rs`) and leaves out the validation order
of held readers and `without_gained_nulls`. `run.py` checks it against the measured batches.
"""

import chunks
import inputs

STATELESS = {"GpuFilter", "GpuProject", "GpuCoalesceBatches"}
JOINS = {"GpuHashJoin", "GpuNestedLoopJoin", "GpuCrossJoin"}
RESOLVE_ROUNDS = 6


def ancestors(node):
    out = []
    while node.parent is not None:
        node = node.parent
        out.append(node)
    return out


def inside(node, top):
    while node is not None:
        if node is top:
            return True
        node = node.parent
    return False


class Scan:
    def __init__(self, ordinal, query, node):
        self.ordinal, self.query, self.node = ordinal, query, node
        self.table, self.columns = node.table, node.column_names
        self.row_groups, self.bytes = node.row_groups, node.bytes
        self.above = ancestors(node)
        self.limit_cut = any(a.op == "GpuLimit" for a in self.above)


def simulate(dataset, queries, budget):
    """The reads of the fused plan that today's rules would build, and the cap."""
    timed = inputs.unfused(dataset)
    shape = chunks.geometry(dataset)
    scans = [Scan(i, q, n) for i, q in enumerate(queries) for n in timed[q].nodes if n.is_read]
    by_table = {}
    for scan in scans:
        if not scan.limit_cut:
            by_table.setdefault(scan.table, []).append(scan)
    peak = {q: int(timed[q].run["peak_bytes"]) for q in queries}
    groups = {t: list(ms) for t, ms in by_table.items() if len(ms) >= 2}
    rereads, buffers = [], {}  # buffers: id(scan) -> (bytes, sits above state)

    def union(members):
        return (sorted({c for m in members for c in m.columns}),
                sorted({g for m in members for g in m.row_groups}))

    def shared_bytes():
        return sum(shape.bytes(t, *union(ms)) for t, ms in groups.items() if len(ms) >= 2)

    def roots():
        own = {}
        for members in groups.values():
            if len(members) >= 2:
                for m in members:
                    own[m.query] = own.get(m.query, 0) + m.bytes
        return sorted((peak[q] - own.get(q, 0) for q in queries), reverse=True)

    def join_hold(scan):
        """The join whose probe side holds `scan` while another reader of its file is outside."""
        others = [o for o in groups[scan.table] if o is not scan]
        for a in scan.above:
            if a.op in JOINS and len(a.children) > 1:
                probe = a.children[1]
                if inside(scan.node, probe) and any(not inside(o.node, probe) for o in others):
                    return a
        return None

    def edges(scan, stop, waits, union_columns):
        """The allowed buffer edges below `stop`: `(bytes, sits above state)`."""
        out = []
        if tuple(sorted(scan.columns)) != tuple(union_columns):
            out.append((scan.bytes, False))
        build, child, state = 0, scan.node, False
        for a in scan.above:
            if a is stop:
                break
            state = state or a.op not in STATELESS
            if waits and state:
                break
            if a.op in JOINS:
                if a.rows > child.rows:
                    break
                other = a.children[0] if a.children and a.children[0] is not child else None
                build += other.bytes if other else 0
            out.append((a.bytes + build, state))
            child = a
        return out

    def resolve(pending):
        shared = shared_bytes()
        for scan, waits in pending:
            members = groups.get(scan.table, [])
            if scan not in members or len(members) < 2:
                continue
            hold = join_hold(scan)
            if hold is None and not waits:
                continue
            stop = hold if hold is not None else scan.above[-1]
            allowed = edges(scan, stop, waits, union(members)[0])
            held = sum(b for b, _ in buffers.values())
            largest = roots()[0]
            over = shared + held + largest > budget
            if allowed:
                size, above_state = min(allowed, key=lambda e: e[0])
                if (over and size < scan.bytes) or (not over and
                                                    size <= budget - (shared + held + largest)):
                    buffers[id(scan)] = (size, above_state)
                    continue
            members.remove(scan)
            rereads.append(scan)

    def cap_for():
        held, ordered = shared_bytes() + sum(b for b, _ in buffers.values()), roots()
        k, total = 0, held
        for r in ordered:
            if total + r > budget:
                break
            total += r
            k += 1
        return max(1, k)

    order = sorted((m for ms in groups.values() for m in ms), key=lambda m: m.ordinal)
    resolve([(m, False) for m in order])
    cap = cap_for()
    for _ in range(RESOLVE_ROUNDS):
        pending = []
        for m in order:
            if m.ordinal >= cap:
                if id(m) in buffers and buffers[id(m)][1]:
                    del buffers[id(m)]
                if id(m) not in buffers:
                    pending.append((m, True))
        resolve(pending)
        lower = cap_for()
        if lower >= cap:
            break
        cap = lower
    return {"reads": _reads(by_table, groups, rereads, scans, shape), "rereads": len(rereads),
            "cap": cap}


def _reads(by_table, groups, rereads, scans, shape):
    """`(table, columns, row groups, bytes)` per read of the plan."""
    out = []
    for table, members in by_table.items():
        live = groups.get(table, members) if len(members) >= 2 else members
        if len(members) >= 2 and live:
            columns = sorted({c for m in live for c in m.columns})
            row_groups = sorted({g for m in live for g in m.row_groups})
            out.append((table, columns, row_groups, shape.bytes(table, columns, row_groups)))
        elif len(members) == 1:
            m = members[0]
            out.append((table, m.columns, m.row_groups, m.bytes))
    out += [(m.table, m.columns, m.row_groups, m.bytes) for m in rereads]
    out += [(s.table, s.columns, s.row_groups, s.bytes) for s in scans if s.limit_cut]
    return out
