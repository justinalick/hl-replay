"""Joint resampling of entire observed latency and outcome vectors, in ns."""

from __future__ import annotations

from dataclasses import dataclass
from math import ceil
from random import Random

from .delays import ACTIONS

STAGES = ("market", "submit", "cancel", "ack", "hedge", "hedge_ack")
OUTCOMES = ("ok", "rejected", "lost_race", "censored", "missing")


def _natural(value):
    if type(value) is not int or value < 0:
        raise ValueError("expected a nonnegative integer")
    return value


@dataclass(frozen=True)
class Conditions:
    """Trailing observables, available strictly before the simulated action."""

    asof_ns: int
    messages: int
    volatility_ticks: int

    def __post_init__(self):
        for value in (self.asof_ns, self.messages, self.volatility_ticks):
            _natural(value)


@dataclass(frozen=True)
class Episode:
    """A linked quote/cancel/hedge episode. Missing times never mean zero."""

    action: str
    conditions: Conditions
    start_ns: int
    observed_ns: int
    market: int | None
    submit: int | None
    cancel: int | None
    ack: int | None
    hedge: int | None
    hedge_ack: int | None
    submit_status: str = "ok"
    cancel_status: str = "ok"
    hedge_status: str = "ok"

    def __post_init__(self):
        if self.action not in ACTIONS or not self.conditions.asof_ns < _natural(
            self.start_ns
        ) <= _natural(self.observed_ns):
            raise ValueError("invalid action or observation chronology")
        for name in STAGES:
            value = getattr(self, name)
            if value is not None:
                _natural(value)
                if name != "market" and value > self.observed_ns - self.start_ns:
                    raise ValueError("delay exceeds observation window")
        for name in ("submit", "cancel", "hedge"):
            outcome = getattr(self, name + "_status")
            if outcome not in OUTCOMES or (outcome in ("missing", "censored")) != (
                getattr(self, name) is None
            ):
                raise ValueError("inconsistent observed outcome")


def _stats(rows):
    result = {"attempts": len(rows)}
    for name in STAGES:
        times = sorted(x for row in rows if (x := getattr(row, name)) is not None)
        result[name] = {
            "observed": len(times),
            "p99_ns": times[ceil(0.99 * len(times)) - 1] if times else None,
        }
    for name in ("submit", "cancel", "hedge"):
        result[name + "_status"] = {
            k: sum(getattr(row, name + "_status") == k for row in rows)
            for k in OUTCOMES
        }
    result["joint_cancel_hedge_failures"] = sum(
        row.cancel_status in ("lost_race", "rejected")
        and row.hedge_status in ("lost_race", "rejected")
        for row in rows
    )
    return result


class Model:
    """Empirical joint distribution per action and load/volatility cell."""

    def __init__(
        self, episodes, *, cutoff_ns, load, volatility, min_samples=20, run_ns=1000000
    ):
        self.cutoff = _natural(cutoff_ns)
        self.load = _natural(load)
        self.volatility = _natural(volatility)
        self.minimum = _natural(min_samples)
        self.run = _natural(run_ns)
        if not self.minimum or not self.run:
            raise ValueError("empty run or sample floor")
        self._cells = {}
        for row in episodes:
            if row.observed_ns > self.cutoff:
                raise ValueError("training outcome after cutoff")
            self._cells.setdefault(self._key(row.action, row.conditions), []).append(
                row
            )
        for cell in self._cells.values():
            cell.sort(key=lambda r: (r.start_ns, r.observed_ns))

    def _key(self, action, c):
        if action not in ACTIONS:
            raise ValueError("unknown action")
        return action, c.messages >= self.load, c.volatility_ticks >= self.volatility

    def _pool(self, action, c, now_ns):
        if _natural(now_ns) <= max(c.asof_ns, self.cutoff):
            raise ValueError("lookahead or in-sample draw")
        return self._cells.get(self._key(action, c), ())

    def draw(self, action, conditions, now_ns, *, seed):
        """Same scenario per run bucket and cell, independent of callback ordering."""
        rows = self._pool(action, conditions, now_ns)
        if len(rows) < self.minimum:
            return None
        rng = Random(
            f"{_natural(seed)}:{now_ns // self.run}:{self._key(action, conditions)}"
        )
        return rng.choice(rows)

    def describe(self, action, conditions, now_ns):
        rows = self._pool(action, conditions, now_ns)
        return {**_stats(rows), "abstain": len(rows) < self.minimum}

    def evaluate(self, holdout, *, seed):
        """Pair held-out observations with simulated outcomes, including abstentions."""
        cells = {}
        for row in holdout:
            draw = self.draw(row.action, row.conditions, row.start_ns, seed=seed)
            pair = cells.setdefault(self._key(row.action, row.conditions), ([], []))
            pair[0].append(row)
            if draw is not None:
                pair[1].append(draw)
        return {
            key: {
                "observed": _stats(actual),
                "sampled": _stats(sampled),
                "abstained": len(actual) - len(sampled),
            }
            for key, (actual, sampled) in cells.items()
        }
