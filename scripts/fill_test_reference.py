"""Two answers to a fill test (docs/fill-test.md), in plain Python.

`queue` is price-time priority as Hyperliquid runs it, and should score
perfectly. `touch` ignores the queue: an order fills on any trade at its price,
as many backtests assume, and should not. Neither uses hyperghost, so this is
also a worked example of reading the files.

    python3 scripts/fill_test_reference.py queue TEST_DIR > fills.jsonl
    hyperghost fill-test score TEST_DIR fills.jsonl

Standard library only.
"""

import argparse
import json
import sys
from collections import defaultdict
from decimal import Decimal
from pathlib import Path


def read(folder):
    with open(folder / "market.jsonl", encoding="utf-8") as f:
        book = json.loads(next(f))
        blocks = [json.loads(line)["events"] for line in f]
    with open(folder / "orders.jsonl", encoding="utf-8") as f:
        orders = [json.loads(line) for line in f]
    return book, blocks, orders


class Book:
    """Each price level is a list of order ids, first in the queue first."""

    def __init__(self, opening):
        self.level = defaultdict(list)
        self.order = {}  # id: [(side, price), size left]
        for name, side in (("bids", "bid"), ("asks", "ask")):
            for oid, px, size in opening[name]:
                self.add(oid, side, px, size)

    def add(self, oid, side, px, size, in_front_of=None):
        queue = self.level[side, Decimal(px)]
        queue.insert(len(queue) if in_front_of is None else queue.index(in_front_of), oid)
        self.order[oid] = [(side, Decimal(px)), Decimal(size)]

    def remove(self, oid):
        place, _ = self.order.pop(oid)
        self.level[place].remove(oid)

    def trade(self, side, px, size):
        """Fill from the front of the queue; yield (id, size)."""
        left, queue = Decimal(size), self.level[side, Decimal(px)]
        while left:
            oid = queue[0]
            got = min(left, self.order[oid][1])
            left -= got
            self.order[oid][1] -= got
            if not self.order[oid][1]:
                self.remove(oid)
            yield oid, got


def by_block(blocks, orders):
    arriving, leaving = defaultdict(list), defaultdict(list)
    for o in orders:
        block, events_before = o["place"]
        if block >= len(blocks) or events_before > len(blocks[block]):
            sys.exit(f"order {o['id']}: the market has no place {o['place']}")
        arriving[block].append(o)
        if o["cancel"] is not None:
            leaving[o["cancel"]].append(o["id"])
    for new in arriving.values():
        # By place in the block, whatever the order of the list.
        new.sort(key=lambda o: o["place"][1])
    return arriving, leaving


def queue(opening, blocks, orders):
    book = Book(opening)
    arriving, leaving = by_block(blocks, orders)
    for i, events in enumerate(blocks):
        new, canceled = arriving[i], leaving[i]
        for k, event in enumerate([*events, ["end"]]):
            while new and new[0]["place"][1] <= k:
                o = new.pop(0)
                book.add(("mine", o["id"]), o["side"], o["px"], o["sz"])
            kind, *args = event
            # Cancels run before the block's trades, except scheduled ones.
            if kind == "end" or (kind == "take" and args[-1] != "scheduled"):
                for n in canceled:
                    if ("mine", n) in book.order:
                        book.remove(("mine", n))
                canceled = []
            if kind == "add":
                book.add(*args)
            elif kind == "cancel":
                book.remove(args[0])
            elif kind == "resize":
                book.order[args[0]][1] = Decimal(args[1])
            elif kind == "take":
                for oid, size in book.trade(*args[:3]):
                    if isinstance(oid, tuple):
                        yield oid[1], i, size


def touch(_opening, blocks, orders):
    arriving, leaving = by_block(blocks, orders)
    resting = {}
    for i, events in enumerate(blocks):
        for n in leaving[i]:
            resting.pop(n, None)
        for o in arriving[i]:
            resting[o["id"]] = [o["side"], Decimal(o["px"]), Decimal(o["sz"])]
        for event in events:
            if event[0] != "take":
                continue
            side, px, size = event[1], Decimal(event[2]), Decimal(event[3])
            for n, order in list(resting.items()):
                if order[0] == side and order[1] == px:
                    got = min(size, order[2])
                    order[2] -= got
                    if not order[2]:
                        del resting[n]
                    yield n, i, got


def main():
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("rule", choices=["queue", "touch"])
    p.add_argument("test_dir", type=Path)
    a = p.parse_args()
    opening, blocks, orders = read(a.test_dir)
    fills = {o["id"]: {} for o in orders}
    for n, block, size in (queue if a.rule == "queue" else touch)(opening, blocks, orders):
        fills[n][block] = fills[n].get(block, 0) + size
    for n, by in fills.items():
        json.dump({"id": n, "fills": [[b, f"{s:f}"] for b, s in by.items()]}, sys.stdout)
        print()


if __name__ == "__main__":
    main()
