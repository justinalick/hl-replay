"""Append-only HIP-3 definitions. Store effective height and local receipt separately."""

from __future__ import annotations

import json
import sqlite3
from dataclasses import asdict, dataclass, replace


def _int(value, minimum=0):
    if type(value) is not int or value < minimum:
        raise ValueError("invalid integer rule")
    return value


@dataclass(frozen=True)
class Definition:
    """One full definition. Prices and cash are integer atoms per lot and atoms."""

    market: str
    lifecycle: str
    asset_id: int
    height: int
    seen_ns: int
    tick: int
    step: int
    collateral: str
    maker_ppm: int
    taker_ppm: int
    oi_cap: int
    tiers: tuple[tuple[int, int], ...]  # (lower notional bound, max leverage)
    state: str = "open"
    settlement: int | None = None

    def __post_init__(self):
        for x in (self.market, self.lifecycle, self.collateral):
            if not isinstance(x, str) or not x.strip():
                raise ValueError("missing identity")
        for x in (self.asset_id, self.height, self.seen_ns, self.oi_cap):
            _int(x)
        for x in (self.tick, self.step):
            _int(x, 1)
        for x in (self.maker_ppm, self.taker_ppm):
            _int(x, -1000000)
        try:
            tiers = tuple(tuple(row) for row in self.tiers)
        except TypeError as exc:
            raise ValueError("expected pairs of tier bounds and leverage") from exc
        if any(len(row) != 2 for row in tiers):
            raise ValueError("expected pairs of tier bounds and leverage")
        if not tiers or tiers[0][0] != 0:
            raise ValueError("need base tier")
        previous = -1
        leverage = None
        for floor, maximum in tiers:
            _int(maximum, 1)
            if _int(floor) <= previous or (leverage is not None and maximum > leverage):
                raise ValueError("invalid tier progression")
            previous, leverage = floor, maximum
        object.__setattr__(self, "tiers", tiers)
        if self.state not in ("open", "paused", "settled") or (
            self.state == "settled"
        ) != (self.settlement is not None):
            raise ValueError("invalid trading state")
        if self.settlement is not None:
            _int(self.settlement, 1)

    @property
    def key(self):
        """Namespace for positions, orders and funding."""
        return self.market, self.lifecycle

    def accepts(self, price, lots):
        return (
            self.state == "open"
            and type(price) is int
            and type(lots) is int
            and price > 0
            and lots != 0
            and price % self.tick == 0
            and lots % self.step == 0
        )


class History:
    """One SQLite history per dataset. Use a file path for durable capture."""

    def __init__(self, path):
        self.db = sqlite3.connect(path)
        self.db.execute("""CREATE TABLE IF NOT EXISTS definitions(
            market TEXT, height INTEGER, seen INTEGER, body TEXT,
            PRIMARY KEY(market,height))""")

    def close(self):
        self.db.close()

    def record(self, rule: Definition):
        """One effective change per height. Seeing it again keeps the first receipt."""
        with self.db:
            self.db.execute("BEGIN IMMEDIATE")
            found = self.db.execute(
                "SELECT body FROM definitions WHERE market=? AND height=?",
                (rule.market, rule.height),
            ).fetchone()
            if found:
                old = Definition(**json.loads(found[0]))
                if old != replace(rule, seen_ns=old.seen_ns):
                    raise ValueError("conflicting definition")
                return False
            # The committed prefix is already valid. Appending within its
            # last lifecycle only adds one transition. Backfills and new
            # lifecycles still need the full retirement history.
            tail = self.db.execute(
                "SELECT body FROM definitions WHERE market=? ORDER BY height DESC LIMIT 1",
                (rule.market,),
            ).fetchone()
            latest = Definition(**json.loads(tail[0])) if tail else None
            self.db.execute(
                "INSERT INTO definitions VALUES (?,?,?,?)",
                (rule.market, rule.height, rule.seen_ns, json.dumps(asdict(rule))),
            )
            if latest and rule.height > latest.height and rule.key == latest.key:
                changes = (latest, rule)
            else:
                changes = (
                    Definition(**json.loads(body))
                    for (body,) in self.db.execute(
                        "SELECT body FROM definitions WHERE market=? ORDER BY height",
                        (rule.market,),
                    )
                )
            prior = None
            retired = set()
            for new in changes:
                if prior and prior.key != new.key and prior.state != "settled":
                    raise ValueError("unsettled lifecycle")
                if new.key in retired:
                    raise ValueError("retired lifecycle")
                if (
                    prior
                    and prior.key == new.key
                    and (prior.asset_id, prior.collateral)
                    != (new.asset_id, new.collateral)
                ):
                    raise ValueError("identity changed")
                if new.state == "settled":
                    retired.add(new.key)
                prior = new
        return True

    def at(self, market, height, known_ns):
        row = self.db.execute(
            """SELECT body FROM definitions WHERE market=? AND height<=? AND seen<=?
                               ORDER BY height DESC LIMIT 1""",
            (market, _int(height), _int(known_ns)),
        ).fetchone()
        return Definition(**json.loads(row[0])) if row else None

    def fence(self, expected, height, known_ns):
        current = self.at(expected.market, height, known_ns)
        if current is None:
            return "unknown"
        # record() keeps the first receipt, so a later receipt is the same rule.
        if expected.seen_ns != current.seen_ns:
            expected = replace(expected, seen_ns=current.seen_ns)
        if current != expected:
            return "definition_changed"
        return None if current.state == "open" else current.state

    def settlements(self, market, height, known_ns):
        """Full known settlement ledger keyed by lifecycle for idempotent upsert."""
        rows = self.db.execute(
            "SELECT body FROM definitions WHERE market=? AND height<=? AND seen<=? ORDER BY height",
            (market, _int(height), _int(known_ns)),
        )
        # record() already validated each definition. Avoid rebuilding
        # tiers and checking every grid change on each settlement read.
        result = {}
        for (body,) in rows:
            fields = json.loads(body)
            if fields["state"] == "settled":
                rule = Definition(**fields)
                result[rule.key] = rule
        return result
