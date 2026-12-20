"""Independent reader for the bid-only, single-batch v2 matching examples.

Run directly with Python 3.9+ to emit a results file for hl-replay matching.
"""

import json
from collections import Counter, defaultdict
from pathlib import Path

VECTORS = Path(__file__).resolve().parents[2] / "src/public_data/matching-v2.json"


class Bid:
    def __init__(self, tif, px, size):
        if tif not in ("Alo", "Gtc", "Ioc"):
            raise ValueError("unsupported time in force")
        self.tif, self.px, self.size = tif, px, size
        self.left = size
        self.status = "Pending"
        self.missed = False
        self.ahead = {}

    def place(self, bids, asks, impact):
        for price in sorted(p for p in asks if p <= self.px and asks[p]):
            if self.tif == "Alo":
                self.status = "Rejected"
                return
            take = min(self.left, asks[price])
            self.left -= take
            if impact:
                asks[price] -= take
        if not self.left:
            self.status = "Filled"
        elif self.tif == "Ioc":
            self.status = "Expired"
        else:
            self.status = "Resting"
            self.ahead = bids[self.px].copy()

    def cancel(self):
        if self.status == "Resting":
            self.status = "Canceled"
        else:
            self.missed = True

    def on_trade(self, oid, px, size_left, flow, owed):
        """Return the number of lots consumed or reserved by this bid."""
        if self.status != "Resting" or px > self.px:
            return 0
        take = 0
        if px < self.px:
            take = min(flow, self.left)
            self.left -= take
        elif oid in self.ahead:
            self.ahead[oid] = size_left
        else:
            take = min(flow, max(0, self.left - owed[self]))
            owed[self] += take
        if not sum(self.ahead.values()):
            self.left -= min(self.left, owed.pop(self, 0))
        if not self.left:
            self.status = "Filled"
        return take

    def result(self):
        return dict(
            status=self.status,
            filled=self.size - self.left,
            remaining=self.left,
            ahead=sum(self.ahead.values()) if self.status == "Resting" else None,
            cancel_missed=self.missed,
        )


def simulate(case):
    if case["cancel_timing"] not in ("before", "after"):
        raise ValueError("unsupported cancel timing")
    bids, asks = defaultdict(dict), Counter()
    orders, arrivals, cancels, placed = [], [], [], []
    for block in case["blocks"]:
        trades = []
        for kind, oid, side, px, *sizes in block["events"]:
            if kind == "add" and side == "ask":
                asks[px] += sizes[0]
            elif kind == "add" and side == "bid":
                bids[px][oid] = sizes[0]
            elif kind in ("fill", "system_cancel") and side == "bid":
                trades.append((kind, oid, px, sizes))
            else:
                raise ValueError("unsupported historical event")

        # ALO arrives before cancels. A same-block GTC can still be pending.
        for post_only in (True, False):
            for order in arrivals:
                if (order.tif == "Alo") == post_only:
                    order.place(bids, asks, case["impact"])
                    placed.append(order)
            if post_only and case["cancel_timing"] == "before":
                for order in cancels:
                    order.cancel()

        # A print behind a blocked bid reserves flow until the engine
        # removes the skipped orders. No reservation survives the block.
        owed = Counter()
        for kind, oid, px, sizes in trades:
            old = bids[px].pop(oid)
            flow = 0
            if kind == "fill":
                before, after = sizes
                if old != before:
                    raise ValueError("unexpected pre-fill size")
                bids[px][oid] = after
                flow = before - after
            for order in sorted(placed, key=lambda o: -o.px):
                taken = order.on_trade(oid, px, bids[px].get(oid, 0), flow, owed)
                if case["impact"]:
                    flow -= taken
        if case["cancel_timing"] == "after":
            for order in cancels:
                order.cancel()

        arrivals, cancels = [], []
        for action, *args in block["after"]:
            if action == "submit":
                orders.append(Bid(*args))
                arrivals.append(orders[-1])
            elif action == "cancel":
                cancels.append(orders[args[0]])
            else:
                raise ValueError("unsupported action")
    return [order.result() for order in orders]


def results(suite):
    if suite["schema"] != 2 or not suite["cases"]:
        raise ValueError("expected a nonempty v2 suite")
    rows = {}
    for case in suite["cases"]:
        if case["id"] in rows:
            raise ValueError("duplicate case ID")
        actual = simulate(case)
        # JSON distinguishes false from zero, while Python equality does not.
        if json.dumps(actual, sort_keys=True) != json.dumps(case["expected"], sort_keys=True):
            raise ValueError(f"{case['id']}: got {actual}, expected {case['expected']}")
        rows[case["id"]] = actual
    return {"schema": 2, "results": rows}


def test_multi_order_vectors():
    import pytest

    suite = json.loads(VECTORS.read_text(encoding="utf-8"))
    results(suite)
    suite["cases"][0]["expected"][0]["filled"] += 1
    with pytest.raises(ValueError, match="expected"):
        results(suite)


if __name__ == "__main__":
    print(json.dumps(results(json.loads(VECTORS.read_text(encoding="utf-8")))))
