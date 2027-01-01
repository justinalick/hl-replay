"""Streaming L4 flow features, one output per coin-active block.

Pass (bids, asks) best first, in common price/size units. For cancel and
replenishment flow pass true order adds and owner cancel counts over the interval.
Unknown removals stay separate. OFI is a rank-by-rank change in pressure.
Start a new instance across gaps. from_replay streams bounded chunks.
"""

from itertools import groupby, chain
from math import isfinite
from decimal import Context, Decimal, MAX_PREC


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
            tuple((_widen(p), _widen(q)) for p, q in rows[: self.depth]) for rows in (bids, asks)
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
        exact = Context(prec=MAX_PREC)
        for i in range(self.depth):
            terms = []
            if not self.prev or any(len(r) <= i for r in self.prev + sides):
                ofi.append(None)
                continue
            for sign, old, new in zip((1, -1), self.prev, sides):
                p, q = old[i]
                x, y = new[i]
                move = sign * (x - p)
                if not move and y == q:
                    continue
                if move >= 0:
                    terms.append(sign * y)
                if move <= 0:
                    terms.append(-sign * q)
            # A large opposite quote must not erase a smaller pressure
            # change. Combine displayed decimal sizes before rounding once.
            if (len(terms) > 1 and any(type(t) is float for t in terms)
                    and all(type(t) in (int, float) for t in terms)):
                value = Decimal(0)
                for term in terms:
                    value = exact.add(value, Decimal(str(term)))
                ofi.append(float(value))
            else:
                ofi.append(sum(terms) if terms else 0 * b[i][1] + 0 * a[i][1])
        dt = ts_ns - self.last if self.last is not None else 0
        result = dict(
            ts_ns=ts_ns,
            ofi=tuple(ofi),
            microprice=micro,
            replenishment_per_s=sum(map(_widen, adds)) * 1e9 / dt
            if adds is not None and dt
            else None,
            cancel_pressure=_widen(cancels[1]) - _widen(cancels[0]) if cancels is not None else None,
            unknown_removals=unknown,
        )
        # Only a complete observation advances the next comparison.
        self.last, self.prev = ts_ns, sides
        return result


def _widen(value):
    # Array scalars can wrap a price move or overflow a weighted quote.
    # Keep integer ticks exact even above the precision of a float.
    if type(value) is float or type(value) is int:
        return value
    dtype = getattr(value, "dtype", None)
    kind = getattr(dtype, "kind", None)
    if kind in ("u", "i"):
        return int(value)
    if kind == "f" and dtype.itemsize <= 8:
        return float(value)
    return value


def from_replay(replay, depth=5):
    flow = Flow(depth)
    from polars import DataFrame

    # Avoid converting unused L4 fields and constructing a Python
    # dictionary for each event. Group across chunk boundaries.
    fields = ["ts_ns", "height", "side", "kind", "size_after", "remove_reason"]

    def projected(chunk):
        # Named-row adapters may provide only the fields each event uses.
        columns = chunk.columns if isinstance(chunk, DataFrame) else ()
        if all(k in columns for k in fields):
            return chunk[fields].iter_rows()
        return (
            (e["ts_ns"], e["height"], e["side"], e["kind"],
             e["size_after"] if e["kind"] == "add" else None,
             e["remove_reason"] if e["kind"] == "remove" else None)
            for e in chunk.iter_rows(named=True)
        )

    events = chain.from_iterable(projected(chunk) for chunk in replay.event_chunks())
    groups = groupby(events, lambda e: (e[0], e[1]))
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
            for _, _, book_side, kind, size_after, reason in rows:
                side = int(book_side == "ask")
                if kind == "add":
                    adds[side] += _widen(size_after)
                elif kind == "remove":
                    if reason == "cancel":
                        cancels[side] += 1
                    elif reason == "unknown":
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
