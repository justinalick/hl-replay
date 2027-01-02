"""Machine-readable evidence for Portfolio decisions.

Install Trace() as a hook and call trace.write(stream) after replay.
Each changed order records signed execution legs, queue movement,
priority jumps and observation times. Include all decision-side levels
you need with depth=. Observations are block boundaries. Queue reductions
can include trades and cancellations and are not attributed to an invented
historical order. Rejections on arrival and at submission are distinguished.
"""

import json
from copy import deepcopy
from weakref import WeakKeyDictionary


class _ActiveOrders(WeakKeyDictionary):
    def __deepcopy__(self, memo):
        # Portfolio.fork has already registered the new desk in memo.
        # A plain WeakKeyDictionary would keep the parent's identity.
        result = type(self)()
        memo[id(self)] = result
        for desk, orders in self.items():
            result[memo.get(id(desk), desk)] = deepcopy(orders, memo)
        return result


class _Orders(dict):
    # Matching happens once per portfolio timestamp. Remember an early
    # flush so a burst of cancels does not rescan all orders each time.
    matched_ns = None


class Trace:
    def __init__(self, depth=5):
        self.rows = []
        self.depth = depth
        # Keys restart in each Portfolio. Keep only its active orders
        # and allow completed portfolios to be collected.
        self._active = _ActiveOrders()

    def record(self, d, k, event, fills=()):
        s = d.states[k]
        active = self._active.setdefault(d, _Orders())
        sent, old = active.get(k, (d.ts_ns, None))
        req = d.orders[k]
        reason = s.status
        if s.cancel_missed and old and not old.cancel_missed and old.status == s.status:
            # A later cancel response can change just this bit while
            # the terminal order status stays rejected or expired.
            reason = "cancel_missed"
        elif s.status == "rejected":
            reason = (
                "grid_or_minimum"
                if event == "submit"
                else "post_only_cross"
                if req.tif == "alo"
                else "arrival_rejection"
            )
        elif s.status == "expired":
            reason = "ioc_residual"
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
                elapsed_ns=d.ts_ns - sent,
                observed=d.observed[k.market],
                request=dict(req._asdict()),
                before=old._asdict() if old else None,
                after=s._asdict(),
                reason=reason,
                depth=d.depth(k.market, self.depth),
                # Portfolio.Fill contains only immutable scalars and a
                # named-tuple key. Copy the fields into a separate mapping
                # without recursively rebuilding the key for every leg.
                fills=[vars(f).copy() for f in fills],
                priority_totals=d.priority(k.market),
            )
        )
        active[k] = sent, s

    def on_submit(self, d, k):
        if k not in self._active.get(d, {}):
            self.record(d, k, "submit")

    def on_cancel(self, d, k):
        # An earlier on_submit hook can cancel this order before our own
        # submission callback runs. Record both at the current cut.
        self.on_submit(d, k)
        # An earlier on_block hook may cancel a newly resting order.
        # Flush the just-matched cut before recording the cancel request.
        if self._active[d].matched_ns != d.ts_ns:
            self._transitions(d, retire=False)
        self.record(d, k, "cancel")

    def _before_withdrawal(self, d, market):
        # Earlier hooks can withdraw before our submit or block callback.
        self._transitions(d, retire=False)
        for key in d.open:
            if key.market == market:
                self.on_submit(d, key)

    def _after_withdrawal(self, d):
        # Keep submission clocks for any enclosing cancel callbacks.
        self._transitions(d, retire=False)

    def on_block(self, d):
        self._transitions(d, retire=True)

    def _transitions(self, d, *, retire):
        active = self._active.get(d)
        if not active:
            return
        active.matched_ns = d.ts_ns
        fills = {}
        for f in d.new_fills:
            fills.setdefault(f.key, []).append(f)
        for k, (_, old) in list(active.items()):
            state = d.states[k]
            if old != state:
                # A later withdrawal can change status on the same cut.
                # Attach executions only when cumulative fills advance.
                legs = fills.get(k, ()) if old.filled != state.filled else ()
                self.record(d, k, "transition", legs)
            # A nested withdrawal can close an order before its cancel
            # callback runs. Keep its original clock until on_block.
            if retire and k not in d.open and k not in d._pending_cancels:
                del active[k]

    def write(self, stream):
        for row in self.rows:
            stream.write(json.dumps(row, sort_keys=True, allow_nan=False) + "\n")
