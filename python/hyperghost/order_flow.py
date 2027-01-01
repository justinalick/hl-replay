"""Streaming L4 flow features, one output per coin-active block.

Pass (bids, asks) best first, in common price/size units. For cancel and
replenishment flow pass true order adds and owner cancel counts over the interval.
Unknown removals stay separate. OFI is a rank-by-rank change in pressure.
Start a new instance across gaps. from_replay streams bounded chunks.
"""

from itertools import groupby, chain
from math import isfinite


class Flow:
    def __init__(self, depth=5):
        if type(depth) is not int or depth <= 0:
            raise ValueError("invalid depth")
        self.depth = depth
        self.prev = None
        self.last = None

    def update(self, ts_ns, bids, asks, *, adds=None, cancels=None, unknown=None):
        if (
            type(ts_ns) is not int
            or ts_ns < 0
            or (self.last is not None and ts_ns < self.last)
        ):
            raise ValueError("clock reversed")
        sides = tuple(
            tuple((p, q) for p, q in rows[: self.depth]) for rows in (bids, asks)
        )
        for sign, rows in zip((1, -1), sides):
            if any(
                not isfinite(p) or not isfinite(q) or q <= 0 for p, q in rows
            ) or any(sign * (p[0] - q[0]) <= 0 for p, q in zip(rows, rows[1:])):
                raise ValueError("invalid ladder")
        b, a = sides
        micro = None
        if b and a:
            (bp, bq), (ap, aq) = b[0], a[0]
            if bp >= ap:
                raise ValueError("crossed ladder")
            micro = (bp * aq + ap * bq) / (aq + bq)
        ofi = []
        for i in range(self.depth):
            value = 0
            if not self.prev or any(len(r) <= i for r in self.prev + sides):
                ofi.append(None)
                continue
            for sign, old, new in zip((1, -1), self.prev, sides):
                p, q = old[i]
                x, y = new[i]
                if sign * (x - p) >= 0:
                    value += sign * y
                if sign * (x - p) <= 0:
                    value -= sign * q
            ofi.append(value)
        dt = ts_ns - self.last if self.last is not None else 0
        result = dict(
            ts_ns=ts_ns,
            ofi=tuple(ofi),
            microprice=micro,
            replenishment_per_s=sum(adds) * 1e9 / dt
            if adds is not None and dt
            else None,
            cancel_pressure=cancels[1] - cancels[0] if cancels is not None else None,
            unknown_removals=unknown,
        )
        # Only a complete observation advances the next comparison.
        self.last, self.prev = ts_ns, sides
        return result


def from_replay(replay, depth=5):
    flow = Flow(depth)
    events = chain.from_iterable(
        chunk.iter_rows(named=True) for chunk in replay.event_chunks()
    )
    groups = groupby(events, lambda e: (e["ts_ns"], e["height"]))
    for chunk in replay.blocks(depth=depth):
        for b in chunk.iter_rows(named=True):
            group = next(groups, None)
            if group is None:
                raise ValueError("misaligned block: missing events")
            key, rows = group
            if key[0] != b["ts_ns"]:
                raise ValueError("misaligned block")
            adds, cancels = [0, 0], [0, 0]
            unknown = 0
            for e in rows:
                side = int(e["side"] == "ask")
                if e["kind"] == "add":
                    adds[side] += e["size_after"]
                elif e["kind"] == "remove":
                    if e["remove_reason"] == "cancel":
                        cancels[side] += 1
                    elif e["remove_reason"] == "unknown":
                        unknown += 1

            def ladder(side):
                return [
                    (b[f"{side}_px_{i}"], b[f"{side}_sz_{i}"])
                    for i in range(depth)
                    if b[f"{side}_px_{i}"] is not None
                ]

            yield flow.update(
                key[0],
                ladder("bid"),
                ladder("ask"),
                adds=adds,
                cancels=cancels,
                unknown=unknown,
            )
    if next(groups, None) is not None:
        raise ValueError("misaligned block: extra events")
