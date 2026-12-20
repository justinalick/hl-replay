"""Causal, receipt-time scanner. Only compare observations from the same session."""

import json
import math
import operator
import statistics
import time
from collections import deque
from contextlib import closing
from pathlib import Path

from .store import open_db, read

OPS = {">": operator.gt, "<": operator.lt, ">=": operator.ge, "<=": operator.le}
METRICS = {
    "book": {
        "spread_bps",
        "bid_drop_pct",
        "ask_drop_pct",
        "move_bps",
        "bid_usd",
        "ask_usd",
    },
    "trade": {"trade_usd", "volume_30s", "delta_30s", "volume_multiple"},
    "context": {"oi_change_pct", "basis_bps", "funding_bps"},
}
DEFAULT = [
    {"name": name, "all": [[metric, op, value]], "cooldown": 60}
    for name, metric, op, value in [
        ("bid_thinning", "bid_drop_pct", ">=", 60),
        ("ask_thinning", "ask_drop_pct", ">=", 60),
        ("wide_spread", "spread_bps", ">=", 10),
        ("large_print", "trade_usd", ">=", 100000),
        ("volume_burst", "volume_multiple", ">=", 5),
        ("oi_build", "oi_change_pct", ">=", 2),
        ("oi_contraction", "oi_change_pct", "<=", -2),
        ("premium", "basis_bps", ">=", 30),
        ("discount", "basis_bps", "<=", -30),
        ("funding_high", "funding_bps", ">=", 2),
    ]
]


def ruleset(rules):
    seen = set()
    for r in rules:
        if (
            not r["name"]
            or r["name"] in seen
            or not r["all"]
            or r.get("cooldown", 60) < 0
        ):
            raise ValueError("bad rule name, conditions or cooldown")
        seen.add(r["name"])
        for k, op, v in r["all"]:
            if (
                k not in set.union(*METRICS.values())
                or op not in OPS
                or not math.isfinite(v)
            ):
                raise ValueError(f"bad condition {k}")
    return rules


def book_values(book):
    if not book["bids"] or not book["asks"]:
        return None
    bid = float(book["bids"][0][0])
    ask = float(book["asks"][0][0])
    if bid >= ask:
        return None
    mid = (ask + bid) / 2

    def depth(side):
        return sum(
            float(p) * float(q)
            for p, q in book[side]
            if abs(float(p) - mid) <= mid * 0.001
        )

    return {
        "mid": mid,
        "spread_bps": 10000 * (ask - bid) / mid,
        "bid_usd": depth("bids"),
        "ask_usd": depth("asks"),
    }


class Market:
    def __init__(self):
        self.latest = {}
        self.trades = deque()
        self.vol = self.delta = 0
        self.buckets = deque(maxlen=21)
        self.oi = deque()
        self.cool = {}
        self.start = None

    def update(self, e):
        t, k, d = e["recv"], e["kind"], e["data"]
        if self.start is None:
            self.start = t
        m = {}
        if k == "book":
            m = book_values(d)
            prev = self.latest.pop(k, None)
            if not m:
                return {}
            if prev and t - prev[0] <= 30000:
                old = prev[1]
                for side in ("bid", "ask"):
                    key = side + "_usd"
                    if old[key]:
                        m[side + "_drop_pct"] = 100 * (1 - m[key] / old[key])
                m["move_bps"] = 10000 * (m["mid"] / old["mid"] - 1)
                m["interval_ms"] = t - prev[0]
        elif k == "trade":
            amount = float(d["px"]) * float(d["sz"])
            signed = amount if d["side"] == "B" else -amount
            self.trades.append((t, amount, signed))
            self.vol += amount
            self.delta += signed
            while self.trades[0][0] <= t - 30000:
                _, v, s = self.trades.popleft()
                self.vol -= v
                self.delta -= s
            m = {"trade_usd": amount, "volume_30s": self.vol, "delta_30s": self.delta}
            slot = t // 30000
            last = self.buckets[-1][0] if self.buckets else slot - 1
            for i in range(max(last + 1, slot - 20), slot + 1):
                self.buckets.append([i, 0])
            self.buckets[-1][1] += amount
            if len(self.buckets) == 21 and t - self.start >= 630000:
                base = statistics.median(v for _, v in list(self.buckets)[:-1])
                if base > 0:
                    m["volume_multiple"] = self.buckets[-1][1] / base
        elif k == "context":
            if d.get("openInterest") is not None:
                value = float(d["openInterest"])
                self.oi.append((t, value))
                while len(self.oi) > 1 and self.oi[1][0] <= t - 60000:
                    self.oi.popleft()
                then, old = self.oi[0]
                if old and 60000 <= t - then <= 65000:
                    m["oi_change_pct"] = 100 * (value / old - 1)
            if d.get("funding") is not None:
                m["funding_bps"] = float(d["funding"]) * 10000
            if d.get("markPx") and float(d.get("oraclePx") or 0) > 0:
                m["basis_bps"] = 10000 * (float(d["markPx"]) / float(d["oraclePx"]) - 1)
        self.latest[k] = (t, m)
        return m


class Scanner:
    def __init__(self, rules=DEFAULT):
        self.rules = ruleset(rules)
        self.markets = {}

    def step(self, e):
        c, k, t = e["coin"], e["kind"], e["recv"]
        if k == "gap":
            self.markets.pop(c, None)
            return []
        if e["data"].get("bootstrap"):
            return []
        state = self.markets.setdefault(c, Market())
        changed = state.update(e)
        values = {
            key: v
            for timestamp, m in state.latest.values()
            if t - timestamp <= 5000
            for key, v in m.items()
        }
        alerts = []
        for r in self.rules:
            if r.get("coins") and c not in r["coins"]:
                continue
            if t < state.cool.get(r["name"], 0):
                continue
            if not any(key in changed for key, _, _ in r["all"]):
                continue
            if all(
                key in values and OPS[op](values[key], threshold)
                for key, op, threshold in r["all"]
            ):
                state.cool[r["name"]] = t + 1000 * r.get("cooldown", 60)
                alerts.append(
                    {
                        "seq": e["seq"],
                        "recv": t,
                        "coin": c,
                        "rule": r["name"],
                        "values": values,
                    }
                )
        return alerts


def scan(db, rules=DEFAULT, follow=False, after=0):
    engine = Scanner()
    end = db.execute("SELECT coalesce(max(seq),0) FROM events").fetchone()[0]
    cursor = 0
    while True:
        rows = read(db, cursor, None if follow else end)
        if not rows:
            if not follow:
                return
            time.sleep(0.2)
            continue
        for event in rows:
            cursor = event["seq"]
            alerts = engine.step(event)
            if cursor > after:
                yield from alerts


def markout(db, alert, horizon):
    """First observed mark within five seconds after target, censored on gaps."""
    mid = alert["values"].get("mid")
    if not mid:
        return None
    target = alert["recv"] + horizon * 1000
    row = db.execute(
        """SELECT kind,payload FROM events WHERE coin=? AND seq>? AND recv<=?
        AND (kind='gap' OR (kind='book' AND recv>=?)) ORDER BY seq LIMIT 1""",
        (alert["coin"], alert["seq"], target + 5000, target),
    ).fetchone()
    if not row or row[0] == "gap":
        return None
    future = book_values(json.loads(row[1]))
    return 10000 * (future["mid"] / mid - 1) if future else None


def cli(args):
    rules = json.loads(Path(args.rules).read_text()) if args.rules else DEFAULT
    with closing(open_db(args.db)) as db:
        if args.forward is not None:
            if args.follow or args.forward <= 0:
                raise ValueError("--forward requires positive seconds and offline mode")
            db.execute("BEGIN")
        start = (
            db.execute("SELECT coalesce(max(seq),0) FROM events").fetchone()[0]
            if args.follow
            else 0
        )
        for alert in scan(db, rules, args.follow, start):
            if args.forward:
                alert["forward_seconds"] = args.forward
                alert["return_bps"] = markout(db, alert, args.forward)
            print(json.dumps(alert, allow_nan=False), flush=True)


def register(commands):
    p = commands.add_parser(
        "scan", help="Replay the tape or follow new alerts as JSON lines"
    )
    p.add_argument("db")
    p.add_argument("--rules")
    p.add_argument(
        "--forward", type=int, help="offline midpoint return after N seconds"
    )
    p.add_argument("--follow", action="store_true")
    p.set_defaults(run=cli)
