"""Timestamped oracle, index, mark and funding inputs for Portfolio.

Use ReferenceTape.from_csv(path) as the first hook. Required CSV columns
are the Update fields. Rows must match the header width. Prices in ticks,
signed funding rates in parts per million.
'funding' is a rate observation, 'payment' is an actual settlement.
Publication is gated by receipt time. Discrete decisions see all updates
received through their timestamp. The ordered batch preserves intrablock
excursions. Use at() for freshness-sensitive reads.
"""

from dataclasses import dataclass
import csv


@dataclass(frozen=True)
class Update:
    received: int
    effective: int
    market: str
    kind: str
    value: int

    @property
    def __deepcopy__(self):
        # Portfolio.fork can reuse frozen updates with plain scalar fields.
        # Let copy handle custom objects or subclasses with extra state.
        if (
            type(self) is Update
            and type(self.received) is int
            and type(self.effective) is int
            and type(self.value) is int
            and type(self.market) is str
            and type(self.kind) is str
            and len(vars(self)) == 5
        ):
            return self._share
        return None

    def _share(self, memo):
        return self


class ReferenceTape:
    def __init__(self, rows):
        self.rows = tuple(rows)
        self.latest = {}
        self.batch = ()
        self.cursor = 0
        self.now = -1
        last = {}
        t = -1
        for r in self.rows:
            k = (r.market, r.kind)
            if (
                not r.market
                or r.kind not in ("mark", "index", "oracle", "funding", "payment")
                or any(type(v) is not int for v in (r.received, r.effective, r.value))
                or not 0 <= r.effective <= r.received
                or r.received < t
                or r.effective <= last.get(k, -1)
                or (r.kind in ("mark", "index", "oracle") and r.value <= 0)
            ):
                raise ValueError("invalid, duplicate or out-of-order update")
            last[k] = r.effective
            t = r.received

    @classmethod
    def from_csv(cls, path):
        with open(path, newline="", encoding="utf-8-sig") as stream:
            return cls(_read_updates(stream))

    def advance(self, now):
        if type(now) is not int or now < 0 or now < self.now:
            raise ValueError("invalid clock")
        start = self.cursor
        while self.cursor < len(self.rows) and self.rows[self.cursor].received <= now:
            r = self.rows[self.cursor]
            self.latest[r.market, r.kind] = r
            self.cursor += 1
        self.batch = self.rows[start : self.cursor]
        self.now = now
        return self.batch

    def on_block(self, desk):
        self.advance(desk.ts_ns)

    def at(self, market, kind, max_age):
        if type(max_age) is not int or max_age < 0:
            raise ValueError("invalid age")
        r = self.latest.get((market, kind))
        return r.value if r and self.now - r.effective <= max_age else None


def _read_updates(stream):
    # Read positions once. DictReader can silently drop surplus fields,
    # for example turning a price written as 1,999 into a single tick.
    reader = csv.reader(stream, strict=True)
    try:
        fields = next(reader, [])
        if len(fields) != len(set(fields)):
            raise ValueError("duplicate reference tape column")
        required = ("received", "effective", "market", "kind", "value")
        if not set(required).issubset(fields):
            raise ValueError("missing reference tape column")
        received, effective, market, kind, value = map(fields.index, required)
        for row in reader:
            if not row:
                continue
            if len(row) != len(fields):
                raise ValueError(f"wrong reference tape width at line {reader.line_num}")
            yield Update(
                int(row[received]),
                int(row[effective]),
                row[market],
                row[kind],
                int(row[value]),
            )
    except csv.Error as exc:
        raise ValueError(f"invalid reference tape at line {reader.line_num}") from exc
