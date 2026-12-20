"""Independent reader for the v2 bid and v3 ask matching examples.

Run with Python 3.9+ to emit results for hl-replay matching (default v2, --suite v3 for asks).
"""

import argparse
import json
from collections import Counter, defaultdict
from pathlib import Path

DATA = Path(__file__).resolve().parents[2] / "src/public_data"


def load_suite(version):
    path = DATA / f"matching-{version}.json"
    suite = json.loads(path.read_text(encoding="utf-8"))
    if version != f"v{suite['schema']}":
        raise ValueError("wrong matching schema")
    return suite


class Order:
    def __init__(self, tif, px, size, replaces=None):
        self.replaces = replaces
        if tif not in ("Alo", "Gtc", "Ioc"):
            raise ValueError("unsupported time in force")
        self.tif, self.px, self.size = tif, px, size
        self.left = size
        self.status = "Pending"
        self.missed = False
        self.ahead = {}

    def place(self, same, opposite, impact):
        if self.replaces is not None:
            # The old order is canceled even if the new ALO crosses.
            resting = self.replaces.status == "Resting"
            self.replaces.cancel()
            if not resting:
                self.status = "NotModified"
                return
        for price in sorted(p for p in opposite if p <= self.px and opposite[p]):
            if self.tif == "Alo":
                self.status = "Rejected"
                return
            take = min(self.left, opposite[price])
            self.left -= take
            if impact:
                opposite[price] -= take
        if not self.left:
            self.status = "Filled"
        elif self.tif == "Ioc":
            self.status = "Expired"
        else:
            self.status = "Resting"
            self.ahead = same[self.px].copy()

    def cancel(self):
        if self.status == "Resting":
            self.status = "Canceled"
        else:
            self.missed = True

    def on_trade(self, oid, px, size_left, flow, owed):
        """Return the number of lots consumed or reserved by this order."""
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
    # Sign prices so better orders always have higher prices, including asks.
    side = case.get("side", "bid")
    sign = {"bid": 1, "ask": -1}[side]
    other = "ask" if side == "bid" else "bid"
    same, opposite = defaultdict(dict), Counter()
    orders, arrivals, cancels, placed = [], [], [], []
    for block in case["blocks"]:
        trades = []
        for kind, oid, event_side, px, *sizes in block["events"]:
            px *= sign
            if kind == "add" and event_side == other:
                opposite[px] += sizes[0]
            elif kind == "add" and event_side == side:
                same[px][oid] = sizes[0]
            elif kind in ("fill", "system_cancel") and event_side == side:
                trades.append((kind, oid, px, sizes))
            else:
                raise ValueError("unsupported historical event")

        # ALO arrives before cancels. A same-block GTC can still be pending.
        for post_only in (True, False):
            for order in arrivals:
                if (order.tif == "Alo") == post_only:
                    order.place(same, opposite, case["impact"])
                    placed.append(order)
            if post_only and case["cancel_timing"] == "before":
                for order in cancels:
                    order.cancel()

        # A print behind a blocked order reserves flow until the engine
        # removes the skipped orders. No reservation survives the block.
        owed = Counter()
        for kind, oid, px, sizes in trades:
            old = same[px].pop(oid)
            flow = 0
            if kind == "fill":
                before, after = sizes
                if old != before:
                    raise ValueError("unexpected pre-fill size")
                same[px][oid] = after
                flow = before - after
            for order in sorted(placed, key=lambda o: -o.px):
                taken = order.on_trade(oid, px, same[px].get(oid, 0), flow, owed)
                if case["impact"]:
                    flow -= taken
        if case["cancel_timing"] == "after":
            for order in cancels:
                order.cancel()

        arrivals, cancels = [], []
        for action, *args in block["after"]:
            if action == "submit":
                tif, px, size = args
                orders.append(Order(tif, sign * px, size))
                arrivals.append(orders[-1])
            elif action == "modify":
                index, px, size = args
                orders.append(Order("Alo", sign * px, size, replaces=orders[index]))
                arrivals.append(orders[-1])
            elif action == "cancel":
                cancels.append(orders[args[0]])
            else:
                raise ValueError("unsupported action")
    return [order.result() for order in orders]


def results(suite):
    if suite["schema"] not in (2, 3) or not suite["cases"]:
        raise ValueError("expected a nonempty v2 or v3 suite")
    rows = {}
    for case in suite["cases"]:
        if case["id"] in rows:
            raise ValueError("duplicate case ID")
        if suite["schema"] == 3 and case.get("side") != "ask":
            raise ValueError("v3 requires explicit ask sides")
        actual = simulate(case)
        # JSON distinguishes false from zero, while Python equality does not.
        if json.dumps(actual, sort_keys=True) != json.dumps(case["expected"], sort_keys=True):
            raise ValueError(f"{case['id']}: got {actual}, expected {case['expected']}")
        rows[case["id"]] = actual
    return {"schema": suite["schema"], "results": rows}


def test_multi_order_vectors():
    import pytest

    for version in ("v2", "v3"):
        suite = load_suite(version)
        results(suite)
        suite["cases"][0]["expected"][0]["filled"] += 1
        with pytest.raises(ValueError, match="expected"):
            results(suite)


def test_ask_mirrors_and_modifies():
    import pytest

    bids, asks = load_suite("v2"), load_suite("v3")
    by_id = {case["id"]: case for case in asks["cases"]}
    assert set(by_id) == {"ask-" + case["id"] for case in bids["cases"]} | {
        "modify-reset", "modify-cross", "modify-filled",
    }
    for case in bids["cases"]:
        mirror = by_id["ask-" + case["id"]]
        assert simulate(mirror) == simulate(case)
        # Verify that equivalent outcomes came from truly mirrored inputs.
        for block in case["blocks"]:
            for event in block["events"]:
                event[2] = {"bid": "ask", "ask": "bid"}[event[2]]
                event[3] = 200 - event[3]
            for action in block["after"]:
                if action[0] == "submit":
                    action[2] = 200 - action[2]
        assert mirror == dict(case, id="ask-" + case["id"], side="ask")

    by_id["modify-reset"]["expected"][-1]["ahead"] = 0
    with pytest.raises(ValueError, match="modify-reset"):
        results(asks)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--suite", choices=("v2", "v3"), default="v2")
    print(json.dumps(results(load_suite(parser.parse_args().suite))))
