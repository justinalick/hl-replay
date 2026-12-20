"""Streaming displayed-depth overlap and maker-side realized markouts."""

import itertools
from collections import defaultdict, deque
from math import isfinite

from .scanner import book_values


def positive(value):
    n = float(value)
    if not isfinite(n) or n <= 0:
        raise ValueError("expected finite positive price or quantity")
    return n


def book(data):
    levels = {}
    for key in ("bids", "asks"):
        rows = [(positive(p), positive(q)) for p, q in data[key]]
        if any(
            (p <= r if key == "bids" else p >= r)
            for (p, _), (r, _) in itertools.pairwise(rows)
        ):
            return None
        levels[key] = rows
    values = book_values(levels)
    return {**levels, **values} if values else None


def ratio(n, d):
    return n / d if d else None


class Market:
    """One market per instance. Keep completed aggregates across session breaks."""

    def __init__(self, metric, horizons, tolerance, fee, band):
        self.metric, self.horizons = metric, horizons
        self.tolerance, self.fee, self.band = tolerance, fee, band
        self.last = self.latest = None
        self.counts = defaultdict(int)
        self.pending = {h: deque() for h in horizons}
        self.stats = {h: defaultdict(float) for h in horizons}

    def reset(self, reason):
        self.counts[reason] += 1
        self.latest = None
        for h, q in self.pending.items():
            self.stats[h]["interrupted"] += len(q)
            q.clear()

    def step(self, row, clock):
        kind, data = row["kind"], row["data"]
        if kind == "gap":
            self.reset("gaps")
            self.last = None
            return
        if data.get("bootstrap") or kind not in ("trade", "book"):
            return
        t = row[clock]
        if t is None or (self.last is not None and t < self.last):
            self.counts["late_or_untimed"] += 1
            return
        self.last = t
        for h, q in self.pending.items():
            while q and t > q[0][0] + h + self.tolerance:
                q.popleft()
                self.stats[h]["expired"] += 1
        if kind == "trade":
            if self.metric == "toxicity":
                if data["side"] not in ("A", "B"):
                    raise ValueError("unknown aggressor")
                self.enqueue(
                    t, (data["side"], positive(data["px"]), positive(data["sz"]))
                )
                self.counts["prints"] += 1
            return
        b = book(data)
        if b is None:
            self.reset("invalid_books")
            return
        self.counts["books"] += 1
        self.latest = {
            "seq": row["seq"],
            "time_ms": t,
            "mid": b["mid"],
            "spread_bps": b["spread_bps"],
        }
        for h, q in self.pending.items():
            s = self.stats[h]
            while q and t >= q[0][0] + h:
                start, old = q.popleft()
                s["matured"] += 1
                s["delay"] += t - start - h
                if self.metric == "toxicity":
                    side, px, sz = old
                    # Aggressor buy means passive sell.
                    net = (1 if side == "A" else -1) * (
                        b["mid"] / px - 1
                    ) * 10000 - self.fee
                    usd = px * sz
                    maker = "bid" if side == "A" else "ask"
                    s[maker] += usd
                    s[maker + "_net"] += usd * net
                    s["negative"] += int(net < 0)
                    s["net"] += net
                else:
                    for key, levels in old.items():
                        now = dict(b[key])
                        for p, size in levels.items():
                            # A truncated endpoint cannot establish disappearance.
                            edge = b[key][-1][0]
                            if (key == "bids" and p < edge) or (
                                key == "asks" and p > edge
                            ):
                                s[key + "_unseen"] += p * size
                                continue
                            s[key] += p * size
                            s[key + "_kept"] += p * min(size, now.get(p, 0))
        if self.metric == "liquidity":
            sample = {}
            for key in ("bids", "asks"):
                sample[key] = {
                    p: q
                    for p, q in b[key]
                    if abs(p - b["mid"]) <= b["mid"] * self.band / 10000
                }
                dollars = [p * q for p, q in sample[key].items()]
                total = sum(dollars)
                self.latest[key] = {
                    "usd": total,
                    "largest_level_share": ratio(max(dollars, default=0), total),
                    "band_covered": abs(b[key][-1][0] - b["mid"])
                    >= b["mid"] * self.band / 10000,
                }
            self.enqueue(t, sample)

    def enqueue(self, t, value):
        for q in self.pending.values():
            q.append((t, value))

    def results(self):
        for h, s in self.stats.items():
            n = int(s["matured"])
            out = {
                "horizon_ms": h,
                "matured": n,
                "pending": len(self.pending[h]),
                "expired": int(s["expired"]),
                "interrupted": int(s["interrupted"]),
                "mean_delay_ms": ratio(s["delay"], n),
            }
            if self.metric == "toxicity":
                usd = s["bid"] + s["ask"]
                out.update(
                    matured_usd=usd,
                    maker_fee_bps=self.fee,
                    mean_net_bps=ratio(s["net"], n),
                    negative_fraction=ratio(s["negative"], n),
                    weighted_net_bps=ratio(s["bid_net"] + s["ask_net"], usd),
                )
                for side in ("bid", "ask"):
                    out[side + "_net_bps"] = ratio(s[side + "_net"], s[side])
            else:
                out["band_bps"] = self.band
                for side in ("bids", "asks"):
                    unseen = s[side + "_unseen"]
                    out[side + "_unobserved_share"] = ratio(unseen, unseen + s[side])
                    out[side + "_overlap"] = ratio(s[side + "_kept"], s[side])
            yield dict(
                **out, counts=dict(self.counts), latest=self.latest, last_ms=self.last
            )
