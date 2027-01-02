"""Local, unsigned virtual order recorder. Only a Live reader can place a probe."""

from __future__ import annotations

import json
import os
import sys
from bisect import bisect_right
from itertools import chain
from operator import index
from time import time_ns


class Journal:
    """One virtual probe per new private file. Call capture after each live update."""

    def __init__(
        self, live, path, *, coin, side, px, sz, latency=1, tif="alo", depth=5, delta=False
    ):
        if not live.health()["serving"] or not live.head():
            raise ValueError("unverified session")
        if isinstance(depth, bool):
            raise TypeError("depth must be an integer")
        depth = index(depth)
        if depth <= 0:
            raise ValueError("positive depth required")
        if depth > 2 * sys.maxsize + 1:
            raise OverflowError("depth exceeds the native unsigned integer range")
        self.intent = {
            "coin": coin,
            "side": side,
            "px": px,
            "sz": sz,
            "latency": latency,
            "tif": tif,
        }
        # A probe left behind by a failed capture can consume shared fills.
        # Check the journal inputs before creating the file or placing it.
        json.dumps(self.intent, allow_nan=False)
        self.depth = depth
        self.delta = delta
        self.offsets = (0, 0)
        self.sequence = 0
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
            "schema": 2 if self.delta else 1,
            "intent": self.intent,
            "depth": self.depth,
            "observed_ns": time_ns(),
            "head": head,
            "verified_at": h.get("verified_at"),
            "valid": not self.invalid,
        }
        if self.delta:
            row.update(sequence=self.sequence, offsets=self.offsets)
        if not self.invalid:
            kwargs = {}
            if self.delta:
                kwargs = dict(maker_start=self.offsets[0], taker_start=self.offsets[1])
            row.update(
                book=self.live.l2(self.intent["coin"], self.depth),
                outcome=self.live.virtual_order(self.id, **kwargs),
            )
            if self.live.head() != head:
                raise ValueError("concurrent poll")
        self.file.write(json.dumps(row, allow_nan=False) + "\n")
        self.file.flush()
        if self.delta and not self.invalid:
            self.sequence += 1
            self.offsets = (
                self.offsets[0] + len(row["outcome"]["fills"]),
                self.offsets[1] + len(row["outcome"]["taker_fills"]),
            )
        return row

    def close(self):
        self.file.close()

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()


def parity(replay, path):
    """Compare snapshots and cumulative fills. Inactive arrivals have no exact offline block."""
    # Retain outcomes for the fill pass, never an entire journal of depth snapshots.
    outcomes = []
    error = None
    with open(path) as f:
        first = f.readline()
        if not first:
            raise ValueError("empty journal")
        first = json.loads(first)
        order = first["intent"]
        schema = first["schema"]
        if order["coin"] != replay._coin:
            raise ValueError("different market")
        heights = replay._session._active_heights()
        if not heights:
            raise ValueError("node tape required")

        def observations():
            nonlocal error
            prev = -1
            makers = takers = 0
            for i, r in enumerate(chain((first,), map(json.loads, f))):
                if (
                    not isinstance(r, dict)
                    or type(r.get("schema")) is not int
                    or schema not in (1, 2)
                    or r["schema"] != schema
                    or r.get("valid") is not True
                    or r.get("intent") != order
                    or type(r.get("depth")) is not int
                    or r["depth"] <= 0
                    or not isinstance(r.get("head"), list)
                    or not r["head"]
                    or type(r["head"][0]) is not int
                    or r["head"][0] < prev
                ):
                    error = {"state": "invalid", "row": i}
                    return
                prev = r["head"][0]
                if prev < heights[0] or prev > heights[-1]:
                    error = {"state": "outside_active_window", "row": i}
                    return
                outcome = r.get("outcome")
                if schema == 2:
                    if (
                        type(r.get("sequence")) is not int
                        or r["sequence"] != i
                        or r.get("offsets") != [makers, takers]
                        or any(type(n) is not int for n in r["offsets"])
                        or not outcome
                        or (makers and outcome["taker_fills"])
                    ):
                        error = {"state": "invalid", "row": i}
                        return
                    makers += len(outcome["fills"])
                    takers += len(outcome["taker_fills"])
                outcomes.append((prev, outcome))
                yield prev, r["depth"], r["book"]

        mismatch = replay._session._first_book_mismatch(observations())
        if mismatch is not None:
            return {
                "state": "book_divergence",
                "row": mismatch,
                "height": outcomes[mismatch][0],
            }
        if error:
            return error

    start = outcomes[0][0]
    prev = outcomes[-1][0]
    pos = bisect_right(heights, start)
    arrival = start + order["latency"]
    active = pos + order["latency"] - 1
    info = {
        "chain_arrival": arrival,
        "active_arrival": heights[active] if active < len(heights) else None,
        "observations": len(outcomes),
    }
    if prev < arrival or arrival not in heights:
        # No exact simulation is possible, but the journal can already
        # contain a terminal rejection or a probe dropped on reset.
        for i, (_, outcome) in enumerate(outcomes):
            if outcome["state"] == "dropped":
                return dict(state="invalid", row=i, **info)
        state = "pending" if prev < arrival else "inactive_arrival"
        return dict(state=state, **info)

    class Probe:
        def on_start(self, ctx):
            pass

        def on_block(self, ctx):
            if ctx.block == pos - 1:
                ctx.submit(order["side"], order["px"], order["sz"], order["tif"])

    simulation = replay.simulate(Probe(), latency=heights.index(arrival) - pos + 1)
    fills = simulation.fills.to_dicts()
    # A maker leg has no price field. Use the one submitted order's
    # accepted tick, as the live reader does, even if a computed float
    # spelling differs from that price by a rounding bit.
    orders = getattr(simulation, "orders", None)
    maker_price = orders["px"][0] if orders is not None and len(orders) else order["px"]
    simulated, recorded = [], []
    cursor = 0
    simulated_takers = recorded_takers = 0
    for i, (height, outcome) in enumerate(outcomes):
        if outcome["state"] == "dropped":
            return dict(state="invalid", row=i, **info)
        start_fill = cursor
        while cursor < len(fills) and fills[cursor]["height"] <= height:
            x = fills[cursor]
            simulated.append([x["height"], x["px"], x["sz"]])
            cursor += 1
        batch = outcome["taker_fills"] + [
            [h, maker_price, q] for h, q in outcome["fills"]
        ]
        if schema == 2:
            recorded.extend(batch)
            mismatch = simulated[start_fill:] != batch
        else:
            # Legacy rows are cumulative. Check even the old prefix for edits.
            recorded = batch
            mismatch = simulated != recorded
        # An order takes on arrival and can only make afterwards.
        # Comparing the boundary between the two groups distinguishes
        # identical executions that would incur different fee rates.
        if cursor and "liquidity" in fills[0]:
            simulated_takers += sum(
                fills[j]["liquidity"] == "taker" for j in range(start_fill, cursor)
            )
            if schema == 1:
                recorded_takers = 0
            recorded_takers += len(outcome["taker_fills"])
            if not mismatch and recorded_takers != simulated_takers:
                return dict(
                    state="fill_divergence",
                    row=i,
                    simulated=simulated,
                    recorded=recorded,
                    simulated_takers=simulated_takers,
                    recorded_takers=recorded_takers,
                    **info,
                )
        if mismatch:
            return dict(
                state="fill_divergence",
                row=i,
                simulated=simulated,
                recorded=recorded,
                **info,
            )
    return dict(state="books_and_fills_match", **info)
