"""Local, unsigned virtual order recorder. Only a Live reader can place a probe."""

from __future__ import annotations

import json
import os
from bisect import bisect_right
from time import time_ns


class Journal:
    """One virtual probe per new private file. Call capture after each live update."""

    def __init__(
        self, live, path, *, coin, side, px, sz, latency=1, tif="alo", depth=5
    ):
        if not live.health()["serving"] or not live.head():
            raise ValueError("unverified session")
        if depth <= 0:
            raise ValueError("positive depth required")
        self.intent = {
            "coin": coin,
            "side": side,
            "px": px,
            "sz": sz,
            "latency": latency,
            "tif": tif,
        }
        self.depth = depth
        self.live = live
        self.invalid = False
        self.file = os.fdopen(
            os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "w"
        )
        try:
            self.id = live.place(**self.intent)
            self.capture()
        except BaseException:
            self.close()
            raise

    def capture(self):
        h = self.live.health()
        head = self.live.head()
        self.invalid |= not h["serving"] or not head
        row = {
            "schema": 1,
            "intent": self.intent,
            "depth": self.depth,
            "observed_ns": time_ns(),
            "head": head,
            "verified_at": h.get("verified_at"),
            "valid": not self.invalid,
        }
        if not self.invalid:
            row.update(
                book=self.live.l2(self.intent["coin"], self.depth),
                outcome=self.live.virtual_order(self.id),
            )
            if self.live.head() != head:
                raise ValueError("concurrent poll")
        self.file.write(json.dumps(row, allow_nan=False) + "\n")
        self.file.flush()
        return row

    def close(self):
        self.file.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()


def parity(replay, path):
    """Compare snapshots and cumulative fills. Inactive arrivals have no exact offline block."""
    with open(path) as f:
        rows = [json.loads(line) for line in f]
    if not rows:
        raise ValueError("empty journal")
    order = rows[0]["intent"]
    if order["coin"] != replay._coin:
        raise ValueError("different market")
    heights = replay.events()["height"].unique().sort().to_list()
    if not heights or heights[0] is None:
        raise ValueError("node tape required")
    prev = -1
    for i, r in enumerate(rows):
        if (
            r["schema"] != 1
            or not r["valid"]
            or r["intent"] != order
            or not r["head"]
            or r["head"][0] < prev
        ):
            return {"state": "invalid", "row": i}
        prev = r["head"][0]
        if prev < heights[0] or prev > heights[-1]:
            return {"state": "outside_active_window", "row": i}
        book = [list(x) for x in replay.l2_at(block=prev, depth=r["depth"]).iter_rows()]
        if book != r["book"]:
            return {"state": "book_divergence", "row": i, "height": prev}
    start = rows[0]["head"][0]
    pos = bisect_right(heights, start)
    arrival = start + order["latency"]
    active = pos + order["latency"] - 1
    info = {
        "chain_arrival": arrival,
        "active_arrival": heights[active] if active < len(heights) else None,
        "observations": len(rows),
    }
    if prev < arrival:
        return dict(state="pending", **info)
    if arrival not in heights:
        return dict(state="inactive_arrival", **info)

    class Probe:
        def on_start(self, ctx):
            pass

        def on_block(self, ctx):
            if ctx.block == pos - 1:
                ctx.submit(order["side"], order["px"], order["sz"], order["tif"])

    fills = replay.simulate(
        Probe(), latency=heights.index(arrival) - pos + 1
    ).fills.to_dicts()
    for i, r in enumerate(rows):
        outcome = r["outcome"]
        if outcome["state"] == "dropped":
            return dict(state="invalid", row=i, **info)
        simulated = [
            [x["height"], x["px"], x["sz"]]
            for x in fills
            if x["height"] <= r["head"][0]
        ]
        recorded = outcome["taker_fills"] + [
            [h, order["px"], q] for h, q in outcome["fills"]
        ]
        if simulated != recorded:
            return dict(
                state="fill_divergence",
                row=i,
                simulated=simulated,
                recorded=recorded,
                **info,
            )
    return dict(state="books_and_fills_match", **info)
