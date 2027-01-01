"""Seeded accounting oracles. Check every prefix, including cancel races."""

from collections import Counter
from dataclasses import replace
from random import Random
from types import SimpleNamespace

import pytest

from hyperghost.account import DropCopy, Fill, Order, Snapshot
from hyperghost.exposure import ShadowLimits
from hyperghost.portfolio import Fill as Execution, Key
from hyperghost.portfolio_margin import Margin
from hyperghost.rolling_fees import DAY, RollingFees
from hyperghost.withdrawal import InhibitAudit


@pytest.mark.parametrize("seed", range(16))
def test_partial_fills_cancels_and_overlapping_backfill(seed):
    rng = Random(seed)
    scope = ("desk", "SOL")
    cash = (("USD", 1000),)
    journal = DropCopy(*scope, 0)
    limits = ShadowLimits(*scope, 1000, 1000)
    base = Snapshot(*scope, 0, 0, cash, (), ())
    initial = journal.reconcile(0, cash, base, base)
    limits.refresh(initial)
    audit = InhibitAudit(0, initial)
    submitted, executed, canceled = {}, Counter(), Counter()
    orders, trades = {}, []

    for cut in range(1, 65):
        active = [o for o in orders.values() if o.remaining]
        if not active or rng.randrange(4) == 0:
            client = str(cut)
            size = rng.choice([-1, 1]) * rng.randint(1, 12)
            assert limits.reserve(client, "maker", size, cut=cut - 1)
            submitted[client] = size
            order = Order(client, None, "maker", size, "pending")
        else:
            order = rng.choice(active)
            client = order.client
            if order.state == "pending":
                order = replace(order, oid="v" + client, state="open")
            elif rng.randrange(3) == 0:
                if order.state == "cancel_pending":
                    canceled[client] = order.remaining
                    order = replace(order, state="canceled", remaining=0)
                else:
                    order = replace(order, state="cancel_pending")
            else:
                # Trade first, then send the absolute acknowledgment including it.
                lots = rng.randint(1, abs(order.remaining))
                signed = lots if order.remaining > 0 else -lots
                hit = Fill(str(cut), order.oid, signed)
                journal.ingest(*scope, hit)
                trades.append(hit)
                executed[client] += signed
                left = submitted[client] - executed[client]
                order = replace(order, remaining=left, state=order.state if left else "filled")
        orders[client] = order
        journal.ingest(*scope, order)
        if trades:
            journal.ingest(*scope, rng.choice(trades))
        journal.ingest(*scope, order)

        # Rebuild possible position extremes from original instructions.
        position = sum(executed.values())
        leaves = [q - executed[c] - canceled[c] for c, q in submitted.items()]
        low = position + sum(q for q in leaves if q < 0)
        high = position + sum(q for q in leaves if q > 0)
        snap = Snapshot(*scope, cut, position, cash, tuple(orders.values()), tuple(trades))
        report = journal.reconcile(cut, cash, snap, snap)
        assert report.ready and report.observed == snap, (seed, cut, report.issues)
        limits.refresh(report)
        risk = limits.exposure()
        assert (risk.confirmed, risk.minimum, risk.maximum) == (position, low, high), (seed, cut)
        proof = audit.observe(cut, report)
        assert proof.position == position, (seed, cut, proof.issues)
        assert proof.working_lots == risk.gross_working == high - low, (seed, cut)
        assert (proof.cleared_ns is not None) == (high == low), (seed, cut)


@pytest.mark.parametrize("seed", range(16))
def test_shared_pool_cash_marks_and_daily_fee_tiers(seed):
    rng = Random(seed)
    markets = ("A", "B")
    marks = dict.fromkeys(markets, 100_000)
    cash = 10**9
    margin = Margin({"pool": cash}, dict.fromkeys(markets, "pool"),
                    {m: [(0, 10)] for m in markets}, marks)
    fees = RollingFees([(0, 100, 250), (5_000_000, -25, 150)], days=2, weights={"B": 2})
    counters = dict.fromkeys(markets, 0)
    desk = SimpleNamespace(
        positions=dict.fromkeys(markets, 0), open={}, updated=markets,
        priority=lambda m: (counters[m], 0), decimals=lambda m: (4, 2),
    )
    trades, volume = [], Counter()
    fee_atoms = priority_atoms = 0
    for cut in range(64):
        day = cut // 4
        desk.ts_ns = day * DAY + cut
        market = rng.choice(markets)
        marks[market] = rng.randint(90_000, 110_000)
        placement = rng.randrange(10**8)
        priority_atoms += placement
        counters[market] += placement
        desk.new_fills = ()
        if rng.randrange(4):
            qty = rng.choice([-1, 1]) * rng.randint(1, 9)
            price = marks[market] + rng.randint(-100, 100)
            maker = rng.choice([True, False])
            trades.append((market, qty, price))
            desk.positions[market] += qty
            desk.new_fills = (Execution(Key(market, cut), desk.ts_ns, price,
                                        abs(qty), "maker" if maker else "taker", qty),)
            # Integer oracle in millionths of a micro-dollar. Today's
            # fills do not qualify for the tier until the next midnight.
            premium = volume[day - 2] + volume[day - 1] >= 5_000_000
            rate = (-25 if premium else 100) if maker else (150 if premium else 250)
            fee_atoms += abs(qty) * price * rate
            volume[day] += abs(qty) * price * (2 if market == "B" else 1)

        margin.on_block(desk)
        fees.on_block(desk)
        balance = cash - sum(q * p for _, q, p in trades)
        equity = cash + sum(q * (marks[m] - p) for m, q, p in trades)
        assert margin.cash["pool"] == balance, (seed, cut)
        assert margin.history[-1][1]["pool"].equity == equity, (seed, cut)
        assert fees.trading * 10**6 == fee_atoms, (seed, cut)
        assert fees.priority * 10**8 == priority_atoms, (seed, cut)
