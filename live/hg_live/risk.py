"""Worst-case risk for a dedicated single-perp account across all strategies."""

from dataclasses import astuple, dataclass

from .strategy import integer


@dataclass(frozen=True)
class Limits:
    position: int
    order: int
    gross_micro: int
    collar_bps: int
    max_loss_micro: int
    max_drawdown_micro: int
    max_pending: int
    age_ns: int
    fee_ppm: int

    def __post_init__(self):
        for x in astuple(self):
            integer(x, 1)
        if self.collar_bps >= 10000:
            raise ValueError("collar")


@dataclass(frozen=True)
class Budget:
    mark: int
    free_micro: int
    margin_bps: int
    loss_micro: int
    drawdown_micro: int
    oi_room_micro: int
    observed_ns: int
    version: int

    def __post_init__(self):
        for x in astuple(self):
            integer(x)
        if not self.mark or not self.observed_ns or not 0 < self.margin_bps <= 10000:
            raise ValueError("margin inputs")


def check(db, limits, budget, batch, now, epoch):
    """Collateral in micro-USDC before working order reservations. OI is
    bounded as if every order opened exposure. No cross-margin offsets."""
    integer(now, 1)
    integer(epoch)
    ctl = db.execute("SELECT * FROM control").fetchone()
    t = db.execute("SELECT * FROM totals").fetchone()
    if ctl["stopped"] or ctl["epoch"] != epoch or ctl["version"] != budget.version:
        raise PermissionError("authority")
    if not t["verified_ns"] or any(
        not 0 <= now - stamp < limits.age_ns
        for stamp in (budget.observed_ns, t["verified_ns"])
    ):
        raise PermissionError("stale account")
    if (
        budget.loss_micro >= limits.max_loss_micro
        or budget.drawdown_micro >= limits.max_drawdown_micro
    ):
        raise PermissionError("loss")
    if not batch or any(
        a.kind != "order" or now >= a.deadline_ns or abs(a.lots) > limits.order
        for a in batch
    ):
        raise PermissionError("order")
    rows = list(db.execute("SELECT leaves,price,state FROM orders WHERE leaves!=0"))
    if sum(row[2] != "open" for row in rows) + len(batch) > limits.max_pending:
        raise PermissionError("pending")
    low = high = t["position"]
    gross = losses = oi = 0
    for size, px, _ in rows + [(a.lots, a.price, "new") for a in batch]:
        if abs(px - budget.mark) * 10000 > budget.mark * limits.collar_bps:
            raise PermissionError("collar")
        low += min(size, 0)
        high += max(size, 0)
        notional = abs(size) * px
        gross += notional
        oi += abs(size) * budget.mark
        losses += (
            max(0, size * (px - budget.mark))
            + (notional * limits.fee_ppm + 999999) // 1000000
        )
    margin = (
        max(abs(low), abs(high)) * budget.mark * budget.margin_bps + 9999
    ) // 10000
    if max(abs(low), abs(high)) > limits.position or gross > limits.gross_micro:
        raise PermissionError("exposure")
    if oi > budget.oi_room_micro or margin + losses > budget.free_micro:
        raise PermissionError("collateral")
    return low, high, gross, margin + losses


def reserve(book, limits, budget, intents, now, epoch):
    batch = tuple(intents)
    with book.j.tx() as db:
        exposure = check(db, limits, budget, batch, now, epoch)
        for a in batch:
            book.reserve(db, a)
        return exposure
