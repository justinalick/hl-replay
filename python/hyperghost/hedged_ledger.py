"""Consolidated marked P&L for linear products and collateral, using decimal inputs."""

from __future__ import annotations

from collections import defaultdict
from dataclasses import dataclass
from decimal import MAX_PREC, Decimal, DefaultContext, Inexact, Overflow, Rounded, Underflow, getcontext


def _arithmetic():
    # All ledger operations are finite sums, differences or products. Avoid
    # silently rounding a posting or valuation, but keep explicit precision
    # traps so callers can reject and retry an inexact posting. Use a private
    # context so price callbacks still run at the caller's precision.
    context = getcontext()
    if context.traps[Inexact] or context.traps[Rounded]:
        return context
    exact = context.copy()
    exact.clamp = 0
    exact.prec = MAX_PREC
    if not context.traps[Overflow]:
        # A small caller Emax must not silently turn a finite posting into
        # infinity. Restore at least the standard range, then fail atomically
        # if the result exceeds even that working range.
        exact.Emax = max(context.Emax, DefaultContext.Emax)
        exact.traps[Overflow] = True
    # Even this precision has a lower exponent limit. Never publish a
    # rounded-away trade leg when two finite operands cross that limit.
    exact.traps[Underflow] = True
    return exact


def _d(value):
    result = Decimal(str(value))
    if not result.is_finite():
        raise ValueError("nonfinite amount")
    return result


def _account(key):
    if not isinstance(key, tuple) or len(key) != 2:
        raise TypeError("expected a (venue, currency) tuple")
    return key


def _price(value):
    result = _d(value)
    if result <= 0:
        raise ValueError("nonpositive price")
    return result


@dataclass(frozen=True)
class Point:
    ns: int
    reporting: str
    equity: Decimal | None
    accounts: dict
    missing: tuple


class Ledger:
    """Keys are (venue,currency) for cash and (venue,currency,market) for inventory."""

    def __init__(self, reporting, opening):
        if not reporting:
            raise ValueError("missing reporting currency")
        self.reporting = reporting
        self.cash = defaultdict(lambda: defaultdict(Decimal))
        self.positions = defaultdict(Decimal)
        self._posted = {}
        self.series = []
        self._last = -1
        for account, value in opening.items():
            self.cash[_account(account)]["capital"] = _d(value)

    def _post(self, key, ns, entries, positions=()):
        record = ns, entries, positions
        if not key or type(ns) is not int or ns < 0:
            raise ValueError("invalid posting")
        if key in self._posted:
            if self._posted[key] != record:
                raise ValueError("conflicting journal entry")
            return False
        if ns < self._last or (self.series and ns <= self.series[-1].ns):
            raise ValueError("closed accounting period")
        # Resolve keys and decimal arithmetic for every leg before publishing
        # any of them. A failed posting can then be retried under the same key.
        add = _arithmetic().add
        cash = {}
        inventory = {}
        for account, category, value in entries:
            item = account, category
            if item not in cash:
                cash[item] = self.cash.get(account, {}).get(category, Decimal(0))
            cash[item] = add(cash[item], value)
        for instrument, size in positions:
            if instrument not in inventory:
                inventory[instrument] = self.positions.get(instrument, Decimal(0))
            inventory[instrument] = add(inventory[instrument], size)
        for (account, category), balance in cash.items():
            self.cash[account][category] = balance
        self.positions.update(inventory)
        self._posted[key] = record
        self._last = ns
        return True

    def trade(self, key, ns, instrument, units, price, *, fee=0, priority=0):
        if not isinstance(instrument, tuple):
            raise TypeError("expected a (venue, currency, market) tuple")
        venue, ccy, market = instrument
        qty = _d(units)
        if not qty or not all((venue, ccy, market)):
            raise ValueError("invalid trade")
        account = venue, ccy
        math = _arithmetic()
        return self._post(
            key,
            ns,
            (
                (account, "trading", math.multiply(math.minus(qty), _price(price))),
                (account, "fees", math.minus(_d(fee))),
                (account, "priority", math.minus(_d(priority))),
            ),
            ((instrument, qty),),
        )

    def hedge(self, key, fill, ccy, market):
        """Post one depth_hedge.Execution on the economic clock."""
        return self.trade(
            key,
            fill.at,
            (fill.venue, ccy, market),
            fill.units,
            fill.price,
            fee=fill.fee,
        )

    def funding(self, key, ns, account, amount):
        return self._post(key, ns, ((_account(account), "funding", _d(amount)),))

    def transfer(self, key, ns, source, destination, ccy, amount):
        amount = _price(amount)
        return self._post(
            key,
            ns,
            (
                ((source, ccy), "transfer", _arithmetic().minus(amount)),
                ((destination, ccy), "transfer", amount),
            ),
        )

    def convert(self, key, ns, venue, sold, bought, paid, received):
        if sold == bought:
            raise ValueError("same currency")
        return self._post(
            key,
            ns,
            (
                ((venue, sold), "conversion", _arithmetic().minus(_price(paid))),
                ((venue, bought), "conversion", _price(received)),
            ),
        )

    def snapshot(self, ns, marks, fx):
        """Provide fresh marks and reporting units per currency. No forward filling."""
        if (
            type(ns) is not int
            or ns < 0
            or ns < self._last
            or (self.series and ns <= self.series[-1].ns)
        ):
            raise ValueError("snapshot chronology")
        accounts = {}
        missing = []
        math = _arithmetic()
        total = Decimal(0)
        # Group once per snapshot, preserving insertion order within each
        # account. A tiny ledger needs no temporary buckets.
        grouped = None
        # Both a lookup and converting its result can post a trade
        # for a later account. Only group inert, ordinary price data.
        def plain(prices):
            types = (int, float, str, Decimal, type(None))
            return all(type(v) in types for v in prices.values())

        # A shared feed can dwarf the ledger. Fall back to direct valuation
        # when checking every feed value would visit more entries than
        # scanning inventory once per account.
        if (
            len(self.cash) > 2
            and type(marks) is dict
            and type(fx) is dict
            and len(marks) + len(fx) <= len(self.cash) * len(self.positions)
            and plain(marks)
            and plain(fx)
        ):
            grouped = defaultdict(dict)
            for instrument, units in self.positions.items():
                if units:
                    grouped[instrument[:2]][instrument] = units
        for account, categories in self.cash.items():
            currency = account[1]
            rate = 1 if currency == self.reporting else fx.get(currency)
            if rate is None:
                missing.append(("fx", currency))
            else:
                rate = _price(rate)
            inventory = Decimal(0)
            positions = {}
            entries = self.positions if grouped is None else grouped.get(account, {})
            for instrument, units in entries.items():
                if grouped is None and (instrument[:2] != account or not units):
                    continue
                positions[instrument[2]] = units
                px = marks.get(instrument)
                if px is None:
                    missing.append(("mark", instrument))
                    inventory = None
                elif inventory is not None:
                    inventory = math.add(inventory, math.multiply(units, _price(px)))
            cash = Decimal(0)
            for balance in categories.values():
                cash = math.add(cash, balance)
            value = None
            if inventory is not None and rate is not None:
                value = math.multiply(math.add(cash, inventory), rate)
                total = math.add(total, value)
            accounts[account] = {
                "components": dict(categories),
                "cash": cash,
                "positions": positions,
                "inventory": inventory,
                "fx": rate,
                "equity": value,
            }
        point = Point(
            ns, self.reporting, None if missing else total, accounts, tuple(missing)
        )
        self.series.append(point)
        return point


def from_simulation(sim, ccys, market, reporting, fx, *, primary="HL", end_ns):
    """End-of-run adapter for one outside.simulate window starting flat."""
    if primary in sim.hedge_pnl:
        raise ValueError("ambiguous venue")
    # Terminal marks use the last block receipt or a later hedge answer.
    # Posting earlier would leak those results into a preceding period.
    assumptions = getattr(sim, "assumptions", {})
    last_block = assumptions.get("window", {}).get("last_ts_ns")
    last_seen = assumptions.get("outside", {}).get("last_seen_ns")
    last_answer = sim.hedges["known_ns"].max() if hasattr(sim, "hedges") else None
    if type(end_ns) is not int or any(
        t is not None and end_ns < t for t in (last_block, last_seen, last_answer)
    ):
        raise ValueError("end_ns precedes the last block receipt or hedge answer")
    ledger = Ledger(reporting, {})
    ledger.snapshot(0, {}, {})
    math = _arithmetic()
    marks = {}
    for venue, pnl in [(primary, sim.pnl), *sim.hedge_pnl.items()]:
        name = (venue, ccys[venue], market)
        priority = math.add(
            _d(pnl.get("alo_priority_fees", 0)), _d(pnl.get("taker_priority_fees", 0))
        )
        ledger._post(
            venue,
            end_ns,
            (
                (name[:2], "trading", _d(pnl["cash"])),
                (name[:2], "priority", math.minus(priority)),
                (name[:2], "fees", math.subtract(priority, _d(pnl["fees"]))),
            ),
            ((name, _d(pnl["position"])),),
        )
        marks[name] = pnl["mark"]
    ledger.snapshot(end_ns, marks, fx)
    return ledger


def _series(points):
    points = list(points)
    # Not itertools.pairwise: that needs Python 3.10 and the package runs on 3.9.
    if len(points) < 2 or any(
        a.reporting != b.reporting or a.ns >= b.ns
        for a, b in zip(points, points[1:])
    ):
        raise ValueError("need ordered comparable snapshots")
    return points


def summary(points):
    """Bridge opening to closing equity, including revaluation of opening balances."""
    points = _series(points)
    first, last = points[0], points[-1]
    result = {
        "reporting": first.reporting,
        "net": None,
        "bridge": None,
        "drawdown": None,
        "unmarked": sum(p.equity is None for p in points),
    }
    if first.equity is None or last.equity is None:
        return result
    math = _arithmetic()
    bridge = defaultdict(Decimal)

    def accumulate(category, change, rate):
        bridge[category] = math.add(bridge[category], math.multiply(change, rate))

    for key, end in last.accounts.items():
        start = first.accounts.get(key)
        if start:
            accumulate(
                "fx",
                math.add(start["cash"], start["inventory"]),
                math.subtract(end["fx"], start["fx"]),
            )
        before = start["components"] if start else {}
        for category, value in end["components"].items():
            accumulate(category, math.subtract(value, before.get(category, 0)), end["fx"])
        accumulate(
            "inventory",
            math.subtract(end["inventory"], start["inventory"] if start else 0),
            end["fx"],
        )
    if first.accounts.keys() - last.accounts.keys():
        raise ValueError("account disappeared")
    result.update(net=math.subtract(last.equity, first.equity), bridge=dict(bridge))
    if not result["unmarked"]:
        peak = first.equity
        worst = Decimal(0)
        for point in points:
            peak = max(peak, point.equity)
            worst = max(worst, math.subtract(peak, point.equity))
        result["drawdown"] = worst
    return result


def _paths(paths):
    if not paths:
        raise ValueError("no paths")
    data = {key: _series(points) for key, points in paths.items()}
    if len({tuple((p.ns, p.reporting) for p in rows) for rows in data.values()}) != 1:
        raise ValueError("unaligned paths")
    return data


def break_even(paths):
    """Longest profitable prefix of tested delays. Unknown or zero stops the prefix."""
    data = _paths(paths)
    rows = {delay: summary(data[delay]) for delay in sorted(data)}
    best = None
    for delay, row in rows.items():
        if row["unmarked"] or row["net"] <= 0:
            break
        best = delay
    return {"break_even": best, "rows": rows}


def walk_forward(paths, train, test):
    """Choose by trailing consolidated P&L, then score the next disjoint intervals."""
    data = _paths(paths)
    if any(type(n) is not int or n <= 0 for n in (train, test)):
        raise ValueError("invalid window")
    count = len(next(iter(data.values())))
    folds = []
    for i in range(train, count - test, test):
        training = {k: summary(rows[i - train : i + 1]) for k, rows in data.items()}
        eligible = [k for k, r in training.items() if not r["unmarked"]]
        choice = max(eligible, key=lambda k: training[k]["net"]) if eligible else None
        # None can itself name a policy, such as the unhedged baseline.
        sample = data[choice][i : i + test + 1] if eligible else None
        folds.append(
            {
                "cut": next(iter(data.values()))[i].ns,
                "choice": choice,
                "test": summary(sample) if sample else None,
            }
        )
    return folds
