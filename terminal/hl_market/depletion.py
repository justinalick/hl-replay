"""One-sided shadow consumption. Historical events themselves are immutable."""

import json
from collections import defaultdict
from decimal import Decimal

from . import l4

MODELS = ("conservative", "replenishment", "optimistic")


def dec(x):
    return Decimal(str(x))


class Inventory:
    def __init__(self, db, side, source, *, _pinned=False):
        self.db = db
        self.side = "ask" if side == "buy" else "bid"
        self.source = source
        self.levels = defaultdict(dict)
        self.debt = {}
        self.replenished = {}
        self.visible = []
        self.residual = False
        self.last = 0
        self.queues = (
            l4.QueueReader(db, _pinned=_pinned) if source == "node-live" else None
        )

    def archive(self, seq):
        # Old archives store changes, not checkpoint queues. Replay only the prefix.
        for i, payload in self.db.execute(
            "SELECT seq,payload FROM orders WHERE seq>? AND seq<=? ORDER BY seq",
            (self.last, seq),
        ):
            # Archive rows contain independent JSON changes. Decode them
            # from the cursor instead of fetching each row a second time.
            changes = json.loads(payload) if isinstance(payload, str) else l4.unpack(self.db, i)
            for e in changes:
                if e["side"] != self.side:
                    continue
                p, oid = dec(e["px"]), e["oid"]
                key = (p, oid)
                if e["kind"] in ("remove", "add"):
                    self.levels[p].pop(oid, None)
                    self.debt.pop(key, None)
                    self.replenished.pop(key, None)
                if e["kind"] != "remove" and e["size_after"] is not None:
                    q = dec(e["size_after"])
                    for ledger in (self.debt, self.replenished):
                        # A previously anonymous checkpoint order becomes identifiable
                        # on its first resize/fill. Transfer existing depletion first.
                        if (
                            oid not in self.levels[p]
                            and e["kind"] != "add"
                            and ledger.get((p, None))
                        ):
                            overlap = min(ledger[p, None], dec(e["size_before"]))
                            ledger[p, None] -= overlap
                            ledger[key] = overlap
                        if key in ledger:
                            ledger[key] = min(ledger[key], q)
                    self.levels[p][oid] = q
                if not self.levels[p]:
                    del self.levels[p]
        self.last = seq

    def observe(self, row):
        source = self.source
        if source == "node-live":
            self.levels.clear()
            for e in self.queues.read(row["seq"]):
                if e["side"] == self.side:
                    self.levels[dec(e["px"])][e["oid"]] = dec(e["sz"])
        elif source in ("node", "oxford"):
            self.archive(row["seq"])
        self.visible = []
        for price, size in row["data"][self.side + "s"]:
            p, q = dec(price), dec(size)
            known = self.levels.get(p, {})
            missing = q - sum(known.values())
            if missing < 0:
                raise ValueError("order sizes exceed displayed depth")
            if source and missing:
                self.residual = True
            # Unidentified checkpoint volume is presumed ahead of subsequent adds.
            orders = [(None, missing)] if missing else []
            orders.extend(known.items())
            for oid, amount in orders:
                k = (p, oid)
                if k in self.debt and (oid is not None or source):
                    self.debt[k] = min(amount, self.debt[k])
            self.visible.append((p, q, orders))
        if source == "node-live" and self.visible:
            # A missing ID inside the recorded depth has left the queue.
            # A later order with the same ID starts with fresh capacity.
            edge = self.visible[-1][0]
            for price, oid in list(self.debt):
                in_view = price <= edge if self.side == "ask" else price >= edge
                if in_view and oid is not None and oid not in self.levels.get(price, {}):
                    del self.debt[price, oid]

    def sweep(self, qty, limit, model, spent):
        for p, q, orders in self.visible:
            if limit is not None and (p > limit if self.side == "ask" else p < limit):
                break
            for oid, size in orders:
                key = (p, oid)
                available = max(Decimal(0), size - spent.get(key, 0))
                take = min(available, qty)
                if take:
                    if model != "optimistic":
                        spent[key] = spent.get(key, 0) + take
                    yield p, take
                    qty -= take
                if not qty:
                    return


class Scenario:
    def __init__(self, name, inventory, limit):
        self.name = name
        self.inventory = inventory
        self.limit = limit
        self.spent = (
            inventory.debt
            if name == "conservative"
            else inventory.replenished
            if name == "replenishment"
            else {}
        )
        self.amount = self.cost = Decimal(0)

    def reconcile(self):
        if self.name != "replenishment":
            return
        # A reduction eats the available balance first. Only observed growth
        # or replacement can restore it. Never infer a removal beyond depth.
        seen = {
            (p, oid): q for p, _, orders in self.inventory.visible for oid, q in orders
        }
        if not seen:
            return
        edge = self.inventory.visible[-1][0]
        for key in list(self.spent):
            px, _ = key
            if key in seen:
                self.spent[key] = min(self.spent[key], seen[key])
            elif px <= edge if self.inventory.side == "ask" else px >= edge:
                del self.spent[key]

    def submit(self, qty):
        fills = list(self.inventory.sweep(qty, self.limit, self.name, self.spent))
        amount = sum((q for _, q in fills), Decimal(0))
        cost = sum((p * q for p, q in fills), Decimal(0))
        self.amount += amount
        self.cost += cost
        return {
            "filled": float(amount),
            "unfilled": float(qty - amount),
            "vwap": float(cost / amount) if amount else None,
            "levels": len({p for p, _ in fills}),
            "worst_px": float(fills[-1][0]) if fills else None,
        }

    def summary(self, target, mid, fee):
        amount = self.amount
        sign = 1 if self.inventory.side == "ask" else -1
        fees = self.cost * dec(fee) / 10000
        reference = amount * mid
        slippage = sign * (self.cost - reference)
        return {
            "filled": float(amount),
            "unfilled": float(max(0, target - amount)),
            "vwap": float(self.cost / amount) if amount else None,
            "slippage_bps": float(slippage * 10000 / reference) if amount else None,
            "fee_usd": float(fees),
            "cost_bps": float((slippage + fees) * 10000 / reference)
            if amount
            else None,
        }
