"""Scenario checks for a single market and collateral pool at entry and fill."""

from __future__ import annotations

from dataclasses import dataclass
from fractions import Fraction

from .market_history import Definition, History, _int


@dataclass(frozen=True)
class RiskCut:
    """All values at one watermark. Equity includes marked P&L on the old position."""

    key: tuple[str, str]
    collateral: str
    mode: str
    position: int
    mark: int
    leverage: int
    cross_equity: int | None
    isolated_equity: int | None
    other_margin: int
    open_interest: int | None
    reducing_reserved: int = 0
    fees: int = 0


@dataclass(frozen=True)
class Check:
    reason: str
    lots: int = 0
    tier: int | None = None
    initial: Fraction | None = None
    maintenance: Fraction | None = None
    free: Fraction | None = None

    @property
    def allowed(self):
        return self.reason == "ok"


def requirements(rule: Definition, value, leverage):
    """Exact, continuous maintenance across tier boundaries."""
    _int(value)
    _int(leverage, 1)
    maintenance = Fraction(0)
    for index, (floor, maximum) in enumerate(rule.tiers):
        upper = rule.tiers[index + 1][0] if index + 1 < len(rule.tiers) else value + 1
        maintenance += Fraction(min(value, upper) - floor, 2 * maximum)
        if value < upper:
            return floor, Fraction(value, min(leverage, maximum)), maintenance
    raise AssertionError("unreachable")


def check(
    history: History,
    expected: Definition,
    height,
    known_ns,
    cut: RiskCut | None,
    lots,
    price,
    *,
    reduce_only=False,
    phase="entry",
):
    """Evaluate signed lots. Re-run on a fresh cut before each partial fill."""
    if phase not in ("entry", "fill") or type(reduce_only) is not bool:
        raise ValueError("invalid action")
    fence = history.fence(expected, height, known_ns)
    if fence:
        return Check(fence)
    if (
        cut is None
        or cut.key != expected.key
        or cut.collateral != expected.collateral
        or cut.mode not in ("cross", "isolated")
        or type(cut.position) is not int
    ):
        return Check("unknown")
    equity = cut.cross_equity if cut.mode == "cross" else cut.isolated_equity
    if (
        type(equity) is not int
        or any(
            type(v) is not int or v < 0
            for v in (
                cut.other_margin,
                cut.reducing_reserved,
                cut.fees,
                cut.mark,
                cut.leverage,
            )
        )
        or min(cut.mark, cut.leverage) == 0
    ):
        return Check("unknown")
    if not expected.accepts(price, lots):
        return Check("grid")
    pos = cut.position
    if reduce_only:
        available = max(0, abs(pos) - cut.reducing_reserved)
        size = min(abs(lots), available // expected.step * expected.step)
        if lots * pos >= 0 or size == 0:
            return Check("reduce_only")
        lots = size if lots > 0 else -size
    after = abs(pos + lots)
    closing = 0
    if pos * lots < 0:
        # Reductions already reserved may fill first, leaving less to close.
        left = max(0, abs(pos) - cut.reducing_reserved)
        closing = min(left, abs(lots))
        after = max(after, abs(lots) - left)
    opening = abs(lots) - closing
    if opening:
        if type(cut.open_interest) is not int or cut.open_interest < 0:
            return Check("unknown")
        if cut.open_interest + opening * cut.mark > expected.oi_cap:
            return Check("open_interest")
    floor, initial, maintenance = requirements(
        expected, after * cut.mark, cut.leverage
    )
    # A passive limit cannot count unearned price improvement as collateral.
    impact = lots * (cut.mark - price)
    free = (
        equity
        - cut.other_margin
        - cut.fees
        + (min(impact, 0) if phase == "entry" else impact)
        - initial
    )
    if opening and free < 0:
        return Check("margin", 0, floor, initial, maintenance, free)
    return Check("ok", lots, floor, initial, maintenance, free)
