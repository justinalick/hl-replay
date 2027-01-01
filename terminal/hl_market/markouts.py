"""Maker markouts, sampling diagnostics and reproducible time-block inference."""

from collections import Counter, defaultdict
from dataclasses import dataclass
from decimal import Decimal
from math import ceil, exp
from random import Random

from .timing import MS


def ratio(n, d):
    return float(n / d) if d else None


def percentile(ordered, p):
    return ordered[ceil(len(ordered) * p) - 1] if ordered else None


class BlockBootstrap:
    """Streaming Poisson(1) resampling of non-overlapping trade-time buckets."""

    def __init__(self, width, reps):
        self.width = width * MS
        self.rng = Random(108)
        self.samples = [[0.0, 0.0] for _ in range(reps)]
        self.key = None
        self.blocks = 0
        self.weights = []
        self.pnl = self.usd = 0.0

    def add(self, session, t, pnl, usd):
        key = (session, t // self.width)
        if self.key != key:
            # Commit each completed time bucket once. Reporting reads the open
            # bucket without changing the draw sequence or double-counting it.
            for pair, w in zip(self.samples, self.weights):
                pair[0] += w * self.pnl
                pair[1] += w * self.usd
            self.pnl = self.usd = 0.0
            self.key = key
            self.blocks += 1
            self.weights = []
            for _ in self.samples:
                prod = self.rng.random()
                n = 0
                while prod > exp(-1):
                    prod *= self.rng.random()
                    n += 1
                self.weights.append(n)
        self.pnl += pnl
        self.usd += usd

    def interval(self):
        if self.blocks < 10 or not self.samples:
            return None
        means = sorted(
            (p + w * self.pnl) / (d + w * self.usd)
            for (p, d), w in zip(self.samples, self.weights)
            if d + w * self.usd
        )
        return [percentile(means, p) for p in (0.025, 0.975)]


@dataclass(frozen=True)
class Print:
    seq: int
    time: int
    side: str
    px: Decimal
    size: Decimal
    pre: Decimal | None
    regime: str
    session: int

    @property
    def usd(self):
        return self.px * self.size

    def groups(self):
        return self._groups(self.usd)

    def _groups(self, usd):
        bucket = (
            "lt_1k"
            if usd < 1000
            else "1k_to_10k"
            if usd < 10000
            else "ge_10k"
        )
        return ("all", self.side, bucket, self.regime)


class Stats:
    def __init__(self, fee, width, reps):
        self.fee = Decimal(str(fee))
        self.groups = defaultdict(Counter)
        self.s = Counter()
        self.bootstrap = BlockBootstrap(width, reps)
        self.delays = []
        self.rng = Random(107)

    def record(self, fill, status):
        self._record(fill, status, fill.usd)

    def _record(self, fill, status, usd):
        # Share the same notional across categories without retaining an
        # extra Decimal for every pending print.
        amount = status + "_usd"
        for key in fill._groups(usd):
            g = self.groups[key]
            g[status] += 1
            g[amount] += usd

    def mature(self, fill, mid, t):
        usd = fill.usd
        self._record(fill, "matured", usd)
        s = self.s
        sign = 1 if fill.side == "bid" else -1
        # Classify the numerator before division so exact breakevens stay neutral.
        gross = sign * (mid - fill.px) * 10000
        net = gross - self.fee * fill.px
        weighted = net * fill.size
        s["net"] += net / fill.px
        s[fill.side] += weighted
        s["negative" if net < 0 else "positive" if net > 0 else "neutral"] += 1
        if fill.pre is not None:
            s["paired"] += 1
            s["paired_usd"] += usd
            s["spread"] += sign * (fill.pre - fill.px) * 10000 * fill.size
            s["movement"] += sign * (mid - fill.pre) * 10000 * fill.size
            s["paired_net"] += weighted
        self.bootstrap.add(fill.session, fill.time, float(weighted), float(usd))
        age = t - fill.time
        # Bound live memory. The first 8192 measurements are exact.
        if len(self.delays) < 8192:
            self.delays.append(age)
        else:
            j = self.rng.randrange(self.groups["all"]["matured"])
            if j < 8192:
                self.delays[j] = age

    def report(self):
        def coverage(g):
            n = g["total"]
            usd = g["total_usd"]
            return {
                "prints": n,
                "usd": float(usd),
                "matured": g["matured"],
                "matured_usd": float(g["matured_usd"]),
                "count_coverage": ratio(g["matured"], n),
                "notional_coverage": ratio(g["matured_usd"], usd),
            }

        g = self.groups["all"]
        s = self.s
        n = g["matured"]
        ages = sorted(x / MS for x in self.delays)
        out = {
            **coverage(g),
            "maker_fee_bps": float(self.fee),
            "mean_net_bps": ratio(s["net"], n),
            "weighted_net_bps": ratio(s["bid"] + s["ask"], g["matured_usd"]),
            "coverage_by_group": {
                k: coverage(v) for k, v in self.groups.items() if k != "all"
            },
            "paired_prints": s["paired"],
            "paired_usd": float(s["paired_usd"]),
            "spread_capture_bps": ratio(s["spread"], s["paired_usd"]),
            "price_movement_bps": ratio(s["movement"], s["paired_usd"]),
            "paired_net_bps": ratio(s["paired_net"], s["paired_usd"]),
            "timing_sample_size": len(ages),
            "realized_ms": {str(p): percentile(ages, p / 100) for p in (50, 95, 99)},
            "bootstrap_blocks": self.bootstrap.blocks,
            "bootstrap_block_ms": self.bootstrap.width // MS,
            "bootstrap_reps": len(self.bootstrap.samples),
            "weighted_net_ci95_bps": self.bootstrap.interval(),
        }
        for side in ("bid", "ask"):
            out[side + "_net_bps"] = ratio(
                s[side], self.groups.get(side, Counter())["matured_usd"]
            )
        for label in ("positive", "neutral", "negative"):
            out[label + "_fraction"] = ratio(s[label], n)
        for key in ("expired", "interrupted", "late"):
            out[key] = g[key]
            out[key + "_usd"] = float(g[key + "_usd"])
        out["pending_usd"] = float(
            g["total_usd"]
            - sum(g[k + "_usd"] for k in ("expired", "interrupted", "late", "matured"))
        )
        return out
