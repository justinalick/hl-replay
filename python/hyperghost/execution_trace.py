"""Machine-readable evidence for Portfolio decisions.

Install Trace() as a hook and call trace.write(stream) after replay.
Each changed order records signed execution legs, queue movement,
priority jumps and observation times. Include all decision-side levels
you need with depth=. Observations are block boundaries. Queue reductions
can include trades and cancellations and are not attributed to an invented
historical order. Rejections on arrival and at submission are distinguished.
"""

import json
from dataclasses import asdict


class Trace:
    def __init__(self, depth=5):
        self.rows = []
        self.seen = {}
        self.depth = depth
        self.sent = {}

    def record(self, d, k, event, fills=()):
        s = d.states[k]
        old = self.seen.get(k)
        req = d.orders[k]
        reason = s.status
        if s.status == "rejected":
            reason = (
                "grid_or_minimum"
                if event == "submit"
                else "post_only_cross"
                if req.tif == "alo"
                else "arrival_rejection"
            )
        elif s.status == "expired":
            reason = "ioc_residual"
        elif s.cancel_missed and (old is None or not old.cancel_missed):
            reason = "cancel_missed"
        elif fills:
            reason = "execution"
        elif event == "cancel":
            reason = "cancel_requested"
        elif old and old.ahead != s.ahead and s.status == "resting":
            reason = "queue_moved"
        self.rows.append(
            dict(
                event=event,
                market=k.market,
                order=k.id,
                ts_ns=d.ts_ns,
                elapsed_ns=d.ts_ns - self.sent[k],
                observed=d.observed[k.market],
                request=dict(req._asdict()),
                before=old._asdict() if old else None,
                after=s._asdict(),
                reason=reason,
                depth=d.depth(k.market, self.depth),
                fills=[asdict(f) for f in fills],
                priority_totals=d.priority(k.market),
            )
        )
        self.seen[k] = s

    def on_submit(self, d, k):
        if k not in self.sent:
            self.sent[k] = d.ts_ns
            self.record(d, k, "submit")

    def on_cancel(self, d, k):
        # An earlier on_submit hook can cancel this order before our own
        # submission callback runs. Record both at the current cut.
        if k not in self.sent:
            self.on_submit(d, k)
        self.record(d, k, "cancel")

    def on_block(self, d):
        fills = {}
        for f in d.new_fills:
            fills.setdefault(f.key, []).append(f)
        for k, old in list(self.seen.items()):
            if old != d.states[k] or k in fills:
                self.record(d, k, "transition", fills.get(k, ()))
            if k not in d.open and k not in d._pending_cancels:
                del self.seen[k]

    def write(self, stream):
        for row in self.rows:
            stream.write(json.dumps(row, sort_keys=True, allow_nan=False) + "\n")
