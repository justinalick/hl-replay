"""Independent reader for the v2 bid and v3 ask matching examples.

Run with Python 3.9+ to emit results for hyperghost matching (default v2, --suite v3 for asks).
Use --trace to include every block, optionally with --input FILE for exported seeded cases.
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


def snapshots(case):
    """Yield fresh rows after each block's decisions, before the next arrivals."""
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
        yield [order.result() for order in orders]


def simulate(case):
    return list(snapshots(case))[-1]


def results(suite, *, trace=False):
    schema = suite["schema"]
    if schema == 4 and trace:
        seed = suite["seed"]
        if type(seed) is not int or not 0 <= seed < 2**64:
            raise ValueError("seed must be an unsigned 64-bit integer")
        source = f"seed-{seed}"
    elif schema in (2, 3):
        source = f"v{schema}"
    else:
        raise ValueError("expected v2, v3 or a generated trace")
    if not suite["cases"]:
        raise ValueError("empty suite")
    rows = {}
    for case in suite["cases"]:
        if case["id"] in rows:
            raise ValueError("duplicate case ID")
        if schema == 3 and case.get("side") != "ask":
            raise ValueError("v3 requires explicit ask sides")
        if schema == 4 and case.get("side") not in ("bid", "ask"):
            raise ValueError("generated cases require explicit sides")
        blocks = list(snapshots(case))
        if not blocks:
            raise ValueError("empty case")
        actual = blocks[-1]
        if schema != 4:
            # JSON distinguishes false from zero, while Python equality does not.
            if json.dumps(actual, sort_keys=True) != json.dumps(case["expected"], sort_keys=True):
                raise ValueError(f"{case['id']}: got {actual}, expected {case['expected']}")
        rows[case["id"]] = blocks if trace else actual
    if trace:
        return {"schema": 1, "source": source, "traces": rows}
    return {"schema": schema, "results": rows}


def test_trace_captures_pending_orders_and_replacements():
    suite = load_suite("v3")
    report = results(suite, trace=True)
    assert report["schema"] == 1 and report["source"] == "v3"
    blocks = report["traces"]["modify-reset"]
    assert [row["status"] for row in blocks[0]] == ["Pending"]
    assert [row["status"] for row in blocks[2]] == ["Resting", "Pending"]
    assert blocks[2][0]["ahead"] == 0 and blocks[2][1]["ahead"] is None
    assert blocks[3][1]["ahead"] == 3
    for case in suite["cases"]:
        frames = report["traces"][case["id"]]
        assert len(frames) == len(case["blocks"])
        assert frames[-1] == case["expected"]


def test_fills_ahead_and_prints_through_move_the_queue():
    # A reader that never advances the queue on fills ahead, or that blocks
    # a print through the price while lots remain ahead, must fail these.
    for version, prefix in (("v2", ""), ("v3", "ask-")):
        traces = results(load_suite(version), trace=True)["traces"]
        advance = traces[prefix + "fill-ahead-advances-queue"]
        assert [rows[0]["ahead"] for rows in advance] == [None, 5, 2]
        assert advance[-1][0]["filled"] == 0
        through = traces[prefix + "print-through-queue-ahead"]
        assert through[1][0]["ahead"] == 5
        assert through[-1][0]["status"] == "Filled"


def test_generated_traces_need_no_expected_rows():
    import pytest

    case = load_suite("v2")["cases"][0]
    expected = case.pop("expected")
    case["side"] = "bid"
    suite = {"schema": 4, "seed": 42, "cases": [case]}
    report = results(suite, trace=True)
    assert report["source"] == "seed-42"
    assert report["traces"][case["id"]][-1] == expected
    for seed in (-1, True, 2**64):
        suite["seed"] = seed
        with pytest.raises(ValueError, match="seed"):
            results(suite, trace=True)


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
    source = parser.add_mutually_exclusive_group()
    source.add_argument("--suite", choices=("v2", "v3"), default="v2")
    source.add_argument("--input", type=Path)
    parser.add_argument("--trace", action="store_true")
    args = parser.parse_args()
    try:
        if args.input is None:
            suite = load_suite(args.suite)
        else:
            if not args.trace:
                parser.error("--input requires --trace")
            suite = json.loads(args.input.read_text(encoding="utf-8"))
            if suite["schema"] != 4:
                parser.error("--input expects a generated schema 4 suite")
        print(json.dumps(results(suite, trace=args.trace)))
    except (OSError, ValueError, TypeError, KeyError, IndexError) as exc:
        parser.error(str(exc))
