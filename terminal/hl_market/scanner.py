"""Causal, clock-selectable scanner. Only compare observations from the same session."""

import json
import math
import operator
import statistics
import time
from collections import deque
from contextlib import closing
from decimal import Context, Decimal, localcontext
from itertools import pairwise
from pathlib import Path

from .store import open_db, read
from .timing import MS, stamp

BUCKET = 30_000 * MS
# Leave room for price × size and many prints, independent of caller precision.
MARKET_CONTEXT = Context(prec=50)

def _comparison(op):
    def compare(value, threshold):
        if isinstance(value, Decimal) and isinstance(threshold, float):
            threshold = Decimal(str(threshold))
        elif isinstance(value, float) and isinstance(threshold, Decimal):
            value = Decimal(str(value))
        return op(value, threshold)

    return compare


OPS = {
    ">": _comparison(operator.gt), "<": _comparison(operator.lt),
    ">=": _comparison(operator.ge), "<=": _comparison(operator.le),
}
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


CLOCKS = ("auto", "exchange", "receipt")


def load_rules(path):
    if not path:
        return DEFAULT
    # Preserve the threshold and cooldown supplied in the JSON file.
    try:
        return json.loads(Path(path).read_text(), parse_float=Decimal)
    except ArithmeticError as exc:
        raise ValueError("invalid rule number") from exc


def number(x):
    if type(x) is Decimal:
        # Reject underflow instead of disabling a cooldown or constructing
        # an unbounded denominator for a duration below the float range.
        return x.is_finite() and (
            x.is_zero() or x.copy_abs() <= 10**300 and float(x) != 0
        )
    return type(x) in (float, int) and abs(x) <= 1e300


def ruleset(rules):
    if not isinstance(rules, list):
        raise ValueError("rules must be a JSON array")  # noqa: TRY004 - invalid JSON schema
    seen = set()
    for r in rules:
        if not isinstance(r, dict) or r.keys() - {"name", "all", "coins", "cooldown"}:
            raise ValueError("unexpected rule field or type")
        name = r.get("name")
        cooldown = r.get("cooldown", 60)
        if not isinstance(name, str) or not name.strip() or name in seen:
            raise ValueError("rule names must be nonempty and unique")
        seen.add(name)
        if not number(cooldown) or cooldown < 0:
            raise ValueError("cooldown must be finite and nonnegative")
        if "coins" in r:
            coins = r["coins"]
            if (
                not isinstance(coins, list)
                or not coins
                or not all(isinstance(c, str) and c and c == c.strip() for c in coins)
                or len(set(coins)) != len(coins)
            ):
                raise ValueError("coins must be a nonempty array of distinct symbols")
        if not isinstance(r.get("all"), list) or not r["all"]:
            raise ValueError("expected at least one condition")
        for cond in r["all"]:
            if not isinstance(cond, (list, tuple)) or len(cond) != 3:
                raise ValueError("expected [metric, comparison, threshold]")
            k, op, v = cond
            if (
                not isinstance(k, str)
                or k not in set.union(*METRICS.values())
                or not isinstance(op, str)
                or op not in OPS
                or not number(v)
            ):
                raise ValueError(f"bad condition {k}")
    return rules


def book_values(book):
    if not book["bids"] or not book["asks"]:
        return None
    for key in ("bids", "asks"):
        levels = book[key]
        if any(
            not (math.isfinite(float(v)) and float(v) > 0)
            for level in levels
            for v in level
        ):
            return None
        if any(
            (float(a) <= float(b) if key == "bids" else float(a) >= float(b))
            for (a, _), (b, _) in pairwise(levels)
        ):
            return None
    bid = Decimal(str(book["bids"][0][0]))
    ask = Decimal(str(book["asks"][0][0]))
    if bid >= ask:
        return None
    mid = (ask + bid) / 2

    # Compare decimal quotes before rounding the reported metrics to floats.
    band = mid / 1000

    def depth(side):
        return sum(
            float(p) * float(q)
            for p, q in book[side]
            if abs(Decimal(str(p)) - mid) <= band
        )

    return {
        "mid": float(mid),
        "spread_bps": float(10000 * (ask - bid) / mid),
        "bid_usd": depth("bids"),
        "ask_usd": depth("asks"),
    }


class Market:
    def __init__(self):
        self.latest = {}
        self.trades = deque()
        self.vol = self.delta = 0
        self.buckets = deque(maxlen=21)
        self.volume_base = None
        self.oi = deque()
        self.cool = {}
        self.start = None

    def expire(self, t):
        while self.trades and self.trades[0][0] <= t - BUCKET:
            _, v, s = self.trades.popleft()
            self.vol -= v
            self.delta -= s
        if not self.trades:
            self.vol = self.delta = 0
        if "trade" in self.latest:
            stamp, values = self.latest["trade"]
            # Preserve the original freshness time and previously emitted alerts.
            updated = {
                **values,
                "volume_30s": self.vol,
                "delta_30s": self.delta,
            }
            if stamp // BUCKET != t // BUCKET:
                updated.pop("volume_multiple", None)
            self.latest["trade"] = (stamp, updated)

    def update(self, e):
        return {k: float(v) for k, v in self._measure(e).items()}

    def _measure(self, e):
        # Keep decimal amounts through both single and mixed conditions.
        with localcontext(MARKET_CONTEXT):
            return self._update(e)

    def _update(self, e):
        t = e.get("time_ns", e["recv"] * MS)
        k, d = e["kind"], e["data"]
        self.expire(t)
        if self.start is None:
            self.start = t
            # Include observed empty buckets before the first print.
            self.buckets.append([t // BUCKET, 0])
        m = {}
        if k == "book":
            m = book_values(d)
            prev = self.latest.pop(k, None)
            if not m:
                return {}
            if prev and t - prev[0] <= BUCKET:
                old = prev[1]
                for side in ("bid", "ask"):
                    key = side + "_usd"
                    if old[key]:
                        m[side + "_drop_pct"] = 100 * (1 - m[key] / old[key])
                m["move_bps"] = 10000 * (m["mid"] / old["mid"] - 1)
                m["interval_ms"] = (t - prev[0]) / MS
        elif k == "trade":
            # Removing old trades must not leave a residual that triggers a
            # signed-flow rule at zero. Round only the reported metrics.
            amount = Decimal(str(d["px"])) * Decimal(str(d["sz"]))
            signed = amount if d["side"] == "B" else -amount
            self.trades.append((t, amount, signed))
            self.vol += amount
            self.delta += signed
            m = {
                "trade_usd": amount,
                "volume_30s": self.vol,
                "delta_30s": self.delta,
            }
            slot = t // BUCKET
            last = self.buckets[-1][0] if self.buckets else slot - 1
            if slot != last:
                self.volume_base = None
            for i in range(max(last + 1, slot - 20), slot + 1):
                self.buckets.append([i, 0])
            self.buckets[-1][1] += amount
            # The oldest baseline bucket must be observed from its UTC boundary.
            if (slot - 20) * BUCKET >= self.start:
                # Only the numerator changes within a UTC bucket.
                if self.volume_base is None:
                    self.volume_base = statistics.median(
                        v for _, v in list(self.buckets)[:-1]
                    )
                if self.volume_base > 0:
                    m["volume_multiple"] = self.buckets[-1][1] / self.volume_base
        elif k == "context":
            if d.get("openInterest") is not None:
                value = float(d["openInterest"])
                self.oi.append((t, value))
                while len(self.oi) > 1 and self.oi[1][0] <= t - 60_000 * MS:
                    self.oi.popleft()
                then, old = self.oi[0]
                if old and 60_000 * MS <= t - then <= 65_000 * MS:
                    m["oi_change_pct"] = 100 * (value / old - 1)
            if d.get("funding") is not None:
                m["funding_bps"] = float(d["funding"]) * 10000
            if d.get("markPx") and float(d.get("oraclePx") or 0) > 0:
                m["basis_bps"] = 10000 * (float(d["markPx"]) / float(d["oraclePx"]) - 1)
        self.latest[k] = (t, m)
        return m


class Scanner:
    def __init__(self, rules=DEFAULT, clock="auto", suppress_catchup=False):
        if clock not in CLOCKS:
            raise ValueError("unknown clock")
        self.clock = clock
        self.suppress = suppress_catchup
        self.rules = ruleset(rules)
        self.markets = {}

    def step(self, e):
        c, k = e["coin"], e["kind"]
        if k == "gap":
            self.markets.pop(c, None)
            return []
        if e["data"].get("bootstrap"):
            return []
        source = e["data"].get("source")
        exchange = self.clock == "exchange" or (
            self.clock == "auto" and source in ("node-live", "node", "oxford")
        )
        observed = e.get("exchange_ms")
        if exchange and observed is None:
            return []
        t = stamp(e, "exchange_ms" if exchange else "recv")
        state = self.markets.setdefault(c, Market())
        if state.start is not None and t < state.last:
            # Late public packets cannot be applied to an already evaluated window.
            return []
        state.last = t
        changed = state._measure({**e, "time_ns": t})
        catching = (
            source == "node-live"
            and observed is not None
            and e["recv"] - observed > 5000
        )
        if catching and self.suppress:
            return []
        values = {
            key: v
            for timestamp, m in state.latest.values()
            if t - timestamp <= 5000 * MS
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
                cooldown = Decimal(str(r.get("cooldown", 60))) * (1000 * MS)
                state.cool[r["name"]] = t + math.ceil(cooldown)
                alerts.append(
                    {
                        "seq": e["seq"],
                        "recv": e["recv"],
                        "clock": "exchange" if exchange else "receipt",
                        "time_ms": t // MS,
                        "time_ns": str(t),
                        "catchup": catching,
                        "coin": c,
                        "rule": r["name"],
                        "values": {k: float(v) for k, v in values.items()},
                    }
                )
        return alerts


def scan(
    db, rules=DEFAULT, follow=False, after=0, clock="auto", suppress_catchup=False
):
    engine = Scanner(rules, clock, suppress_catchup)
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
    start = (
        int(alert["time_ns"])
        if "time_ns" in alert
        else alert.get("time_ms", alert["recv"]) * MS
    )
    target = start + horizon * 1000 * MS
    field = "exchange_ms" if alert.get("clock") == "exchange" else "recv"
    # Match Scanner.step's per-market clock, including intervening trades.
    watermark = start
    for kind, t, payload in db.execute(
        f"SELECT kind,{field},payload FROM events WHERE coin=? AND seq>? ORDER BY seq",
        (alert["coin"], alert["seq"]),
    ):
        if kind == "gap":
            return None
        if t is None:
            continue
        data = json.loads(payload)
        t = stamp({field: t, "data": data}, field)
        if t < watermark or data.get("bootstrap"):
            continue
        watermark = t
        if t > target + 5000 * MS:
            return None
        if kind == "book" and t >= target:
            future = book_values(data)
            return 10000 * (future["mid"] / mid - 1) if future else None
    return None


def cli(args):
    rules = load_rules(args.rules)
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
        for alert in scan(
            db, rules, args.follow, start, args.clock, args.suppress_catchup
        ):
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
    p.add_argument("--clock", choices=CLOCKS, default="auto")
    p.add_argument(
        "--suppress-catchup",
        action="store_true",
        help="Warm state without alerts for node blocks over five seconds behind",
    )
    p.add_argument(
        "--forward", type=int, help="offline midpoint return after N seconds"
    )
    p.add_argument("--follow", action="store_true")
    p.set_defaults(run=cli)
