"""Streaming displayed-depth overlap and maker-side realized markouts."""

import decimal
from collections import defaultdict, deque
from decimal import Decimal, getcontext, localcontext
from math import isfinite

from .markouts import Print, Stats
from .scanner import book_values
from .timing import MS, stamp

# Decimal's default precision leaves 26 fractional digits for squared moves
# up to 25 bp². Add and remove those contributions as integers so expired
# moves cannot shift a later window across the 5 bp threshold.
VARIANCE_SCALE = 10**26


def positive(value):
    n = float(value)
    if not isfinite(n) or n <= 0:
        raise ValueError("expected finite positive price or quantity")
    return n


def book(data):
    levels = {}
    for key in ("bids", "asks"):
        rows = [(positive(p), positive(q)) for p, q in data[key]]
        levels[key] = rows
    values = book_values(data)
    return {**levels, **values} if values else None


def ratio(n, d):
    return n / d if d else None


class Market:
    """One market. Only published prices can release pending outcomes."""

    def __init__(
        self,
        metric,
        horizons,
        tolerance,
        fee,
        band,
        *,
        mark_policy="asof",
        max_quote_age_ms=None,
        block_ms=60000,
        bootstrap_reps=400,
    ):
        self.metric, self.horizons = metric, horizons
        self.policy = mark_policy
        self.age = (tolerance if max_quote_age_ms is None else max_quote_age_ms) * MS
        self.tolerance, self.band = tolerance * MS, band
        self.last = self.latest = self.quote = None
        self.session = self.closes = 0
        self.moves = deque()
        self.variance = 0
        self.counts = defaultdict(int)
        self.pending = {h: deque() for h in horizons}
        self.stats = {h: defaultdict(float) for h in horizons}
        self.marks = (
            {h: Stats(fee, block_ms, bootstrap_reps) for h in horizons}
            if metric == "toxicity"
            else {}
        )

    def reset(self, reason):
        self.counts[reason] += 1
        self.latest = self.quote = None
        self.moves.clear()
        self.variance = 0
        self.session += 1
        self.closes = 0
        for h, q in self.pending.items():
            self.stats[h]["interrupted"] += len(q)
            if self.marks:
                for _, _, fill in q:
                    self.marks[h].record(fill, "interrupted")
            q.clear()

    def enqueue(self, t, value):
        for h, q in self.pending.items():
            # Trades precede their own native close, which is block zero.
            due = (
                self.closes + h + int(bool(self.marks))
                if self.policy == "block"
                else t + h * MS
            )
            q.append((due, t, value))

    def release(self, t, exact):
        # All samples released here have the same endpoint. Build its
        # price indexes lazily and share them across horizons.
        indexes = {}
        for h, q in self.pending.items():
            s = self.stats[h]
            while q:
                due, start, old = q[0]
                if self.policy == "block":
                    if not exact or self.closes < due:
                        break
                    valid = self.quote is not None
                elif self.policy == "next":
                    if t < due or (not exact and t <= due + self.tolerance):
                        break
                    valid = exact and t <= due + self.tolerance
                else:
                    if t < due or (not exact and t == due):
                        break
                    valid = self.quote is not None and due - self.quote[0] <= self.age
                    if valid and self.marks:
                        # Never count the pre-fill quote as a realized outcome.
                        valid = self.quote[3] > old.seq
                q.popleft()
                if not valid:
                    s["expired"] += 1
                    if self.marks:
                        self.marks[h].record(old, "expired")
                    continue
                observed, mid, b, _ = self.quote
                s["matured"] += 1
                s["delay"] += observed - start - h * MS
                if self.marks:
                    self.marks[h].mature(old, mid, observed)
                else:
                    for key, levels in old.items():
                        if not levels:
                            continue
                        if key not in indexes:
                            indexes[key] = dict(b[key])
                        now = indexes[key]
                        edge = b[key][-1][0]
                        for p, size in levels.items():
                            if (key == "bids" and p < edge) or (
                                key == "asks" and p > edge
                            ):
                                s[key + "_unseen"] += float(p) * size
                            else:
                                s[key] += float(p) * size
                                s[key + "_kept"] += float(p) * min(size, now.get(p, 0))

    def step(self, row, clock):
        # Keep the usual working precision for notional buckets, midpoints
        # and fees even when the embedding application rounds more heavily.
        if getcontext().prec < 28:
            with localcontext() as context:
                context.prec = 28
                return self._step(row, clock)
        return self._step(row, clock)

    def _step(self, row, clock):
        kind, data = row["kind"], row["data"]
        if kind == "gap":
            self.reset("gaps")
            self.last = None
            return
        if data.get("bootstrap") or kind not in ("trade", "book", "context"):
            return
        t = stamp(row, clock)
        if kind == "context" and t is None:
            return
        late = t is None or (self.last is not None and t < self.last)
        if late:
            self.counts["late_or_untimed"] += 1
        else:
            while self.moves and self.moves[0][0] <= t - 1000 * MS:
                self.variance -= self.moves.popleft()[1]
            self.last = t
            self.release(t, False)
        if kind == "trade" and self.marks:
            if data["side"] not in ("A", "B"):
                raise ValueError("unknown aggressor")
            positive(data["px"])
            positive(data["sz"])
            pre = (
                self.quote[1]
                if not late and self.quote and t - self.quote[0] <= self.age
                else None
            )
            regime = "unknown_vol"
            if pre is not None and self.moves:
                regime = (
                    "high_vol" if self.variance >= 25 * VARIANCE_SCALE else "normal_vol"
                )
            fill = Print(
                row["seq"],
                t,
                "bid" if data["side"] == "A" else "ask",
                Decimal(str(data["px"])),
                Decimal(str(data["sz"])),
                pre,
                regime,
                self.session,
            )
            for stats in self.marks.values():
                stats.record(fill, "total")
                if late:
                    stats.record(fill, "late")
            self.counts["prints"] += 1
            if not late:
                self.enqueue(t, fill)
        if kind != "book" or (late and self.policy != "block"):
            return
        b = book(data)
        if b is None:
            self.reset("invalid_books")
            return
        if late:
            # This recorded native close occupies a block slot, but cannot
            # supply elapsed time, a realized price or a fresh pre-trade mid.
            self.closes += 1
            self.latest = self.quote = None
            self.moves.clear()
            self.variance = 0
            self.release(t, True)
            return
        bid = Decimal(str(data["bids"][0][0]))
        ask = Decimal(str(data["asks"][0][0]))
        # A narrow spread at a large nominal price must not round its
        # midpoint onto or outside either quote.
        with decimal.localcontext() as ctx:
            ctx.prec = max(ctx.prec, ask.adjusted() - min(
                bid.as_tuple().exponent, ask.as_tuple().exponent
            ) + 3)
            mid = (bid + ask) / 2
        if self.marks and self.quote and t - self.quote[0] <= min(self.age, 1000 * MS):
            # A single move at or above 5 bp already qualifies the window.
            change = (mid - self.quote[1]) * 10000 / self.quote[1]
            move = round(min(abs(change), 5) ** 2 * VARIANCE_SCALE)
            self.moves.append((t, move))
            self.variance += move
        if not self.marks:
            # Match by recorded price. Distinct decimal prices can share
            # one float, even when each book is individually well ordered.
            for key in ("bids", "asks"):
                b[key] = [
                    (Decimal(str(raw)), q)
                    for (raw, _), (_, q) in zip(data[key], b[key], strict=True)
                ]
        self.quote = (t, mid, b, row["seq"])
        self.closes += 1
        self.counts["books"] += 1
        self.latest = {
            "seq": row["seq"],
            "time_ms": t // MS,
            "time_ns": str(t),
            "mid": b["mid"],
            "spread_bps": b["spread_bps"],
        }
        self.release(t, True)
        if not self.marks:
            # Compare raw decimal prices at the inclusive band boundary.
            radius = mid * Decimal(str(self.band)) / 10000
            sample = {}
            for key in ("bids", "asks"):
                sample[key] = {}
                for p, q in b[key]:
                    if abs(p - mid) > radius:
                        # book() has already verified best-to-worst ordering.
                        break
                    sample[key][p] = q
                dollars = [float(p) * q for p, q in sample[key].items()]
                total = sum(dollars)
                self.latest[key] = {
                    "usd": total,
                    "largest_level_share": ratio(max(dollars, default=0), total),
                    "band_covered": abs(Decimal(str(data[key][-1][0])) - mid) >= radius,
                }
            self.enqueue(t, sample)

    def results(self):
        for h, s in self.stats.items():
            n = int(s["matured"])
            out = {
                "horizon_ms": None if self.policy == "block" else h,
                "horizon_blocks": h if self.policy == "block" else None,
                "mark_policy": self.policy,
                "matured": n,
                "pending": len(self.pending[h]),
                "expired": int(s["expired"]),
                "interrupted": int(s["interrupted"]),
                "mean_delay_ms": None
                if self.policy == "block"
                else ratio(s["delay"], n * MS),
            }
            if self.marks:
                with localcontext() as context:
                    context.prec = max(28, context.prec)
                    out.update(self.marks[h].report())
            else:
                out["band_bps"] = self.band
                for side in ("bids", "asks"):
                    unseen = s[side + "_unseen"]
                    out[side + "_unobserved_share"] = ratio(unseen, unseen + s[side])
                    out[side + "_overlap"] = ratio(s[side + "_kept"], s[side])
            yield dict(
                **out,
                counts=dict(self.counts),
                latest=self.latest,
                last_ms=None if self.last is None else self.last // MS,
            )
