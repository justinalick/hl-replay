"""Order delays that differ by action, drawn from the ones you measured.

``simulate(latency=2)`` gives every order and cancel the same delay. A
:class:`Delays` in its place gives cancels, post-only orders and takers their
own, constant or drawn from a log of real ones. ``seed`` numbers the run:
one seed always gives the same run, and :func:`hyperghost.kit.delay_range`
runs many to show how far delay luck alone moves the result. See
docs/random-delays.md.
"""

from __future__ import annotations

import hashlib
import json
from functools import cached_property
from operator import index
from types import MappingProxyType

import polars as pl

from ._hyperghost import NativeDelays as _NativeDelays

__all__ = ["ACTIONS", "Delays"]

#: ``cancel``; ``alo``, a post-only order or a modify; ``taker``, an IOC or
#: GTC order.
ACTIONS = ("cancel", "alo", "taker")


class Delays:
    """A delay in blocks for each kind of action (:data:`ACTIONS`).

    ``samples`` are measured delays: rows of ``(sent_ns, action, blocks)``,
    or a polars DataFrame or list of dicts with those names, in any order.
    ``cancel``, ``alo`` and ``taker`` give a kind a constant instead. Every
    kind needs one or the other::

        Delays(cancel=2, alo=2, taker=6)          # constants, nothing drawn
        Delays(samples, taker=6)                  # cancels and post-only drawn
        Delays.from_report(report)                # from hyperghost.order_latency

    Drawn delays come in stretches of ``run_ms`` of block time. Each stretch
    replays a piece of the log that starts at a random sample, so slow
    moments stay together, and cancels and orders are slow at the same time
    if they were in the log. ``run_ms`` should be longer than your slow
    moments last. The log should cover several times ``run_ms``, or every
    run replays the same few moments.

    :meth:`to_dict` gives plain JSON, which ``simulate`` also takes as
    ``latency``, so delays fit in a sweep config. Settings are read-only.
    To change a delay, edit a copy from :meth:`to_dict` and call :meth:`from_dict`.
    """

    def __init__(self, samples=(), *, run_ms: float = 30_000, cancel: int | None = None,
                 alo: int | None = None, taker: int | None = None):
        if isinstance(samples, pl.DataFrame) and not samples.is_empty():
            fields = ("sent_ns", "action", "blocks")
            for name in fields:
                if name not in samples.columns:
                    raise KeyError(name)
            rows = samples.select(*fields).iter_rows()
        else:
            rows = samples.to_dicts() if hasattr(samples, "to_dicts") else samples

        def measured(value, name):
            # Retain whole values in numeric exports and integer text.
            # Flooring a positive delay can move a cancellation ahead of a fill.
            if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
                raise ValueError(f"{name} must be an integer")
            try:
                n = int(value)
            except (TypeError, ValueError, OverflowError) as exc:
                raise ValueError(f"{name} must be an integer") from exc
            if not isinstance(value, str) and n != value:
                raise ValueError(f"{name} must be an integer")
            return n

        out = []
        for r in rows:
            sent, action, blocks = (r["sent_ns"], r["action"], r["blocks"]) if isinstance(r, dict) else r
            if action not in ACTIONS:
                raise ValueError(f"action must be one of {', '.join(ACTIONS)}, not {action!r}")
            out.append((measured(sent, "sent_ns"), action, measured(blocks, "blocks")))
        if not run_ms > 0 or run_ms > 1e12:
            raise ValueError("run_ms must be positive")
        self._samples = tuple(out)
        self._run_ms = float(run_ms)
        # Normalize integer-like values once for both Rust and JSON.
        constants = (cancel, alo, taker)
        for action, value in zip(ACTIONS, constants):
            if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
                raise TypeError(f"{action} must be an integer, not bool")
        self._constant = MappingProxyType({a: None if k is None else index(k) for a, k in zip(ACTIONS, constants)})
        self._native = _NativeDelays(out, max(1, round(self.run_ms * 1e6)), **self.constant)

    @property
    def samples(self):
        return self._samples

    @property
    def constant(self):
        return self._constant

    @property
    def run_ms(self):
        return self._run_ms

    @classmethod
    def from_report(cls, report: dict, **kwargs) -> "Delays":
        """The delays :func:`hyperghost.order_latency` measured, called with
        ``per_order=True``. Keyword arguments are those of the class. Only
        the times between orders are kept, and no oid. Read
        ``report["warnings"]`` first: a wrong clock gives wrong delays."""
        rows = report.get("orders")
        if rows is None:
            raise ValueError("the report has no orders: call order_latency with per_order=True")
        # Normalize before subtracting. Mixed integer and float epochs
        # otherwise lose low bits, and a fractional origin cancels itself.
        def clock(value):
            if isinstance(value, bool) or getattr(getattr(value, "dtype", None), "kind", None) == "b":
                raise ValueError("sent_ns must be an integer")
            try:
                stamp = int(value)
            except (TypeError, ValueError, OverflowError) as exc:
                raise ValueError("sent_ns must be an integer") from exc
            if not isinstance(value, str) and stamp != value:
                raise ValueError("sent_ns must be an integer")
            return stamp

        samples = [(clock(r["sent_ns"]), r["action"], r["replay_blocks"]) for r in rows]
        first = min((t for t, _, _ in samples), default=0)
        return cls(((t - first, action, blocks) for t, action, blocks in samples), **kwargs)

    @property
    def is_random(self) -> bool:
        """Whether anything is drawn, so that the seed matters."""
        return self._native.is_random()

    def quantile(self, action: str, p: float) -> int:
        """The delay a share ``p`` of the action's samples met (nearest
        rank), or its constant."""
        return self._native.quantile(action, p)

    def at_quantile(self, p: float) -> "Delays":
        """Every kind of action at its quantile ``p``, as constants."""
        return Delays(**{a: self.quantile(a, p) for a in ACTIONS})

    def draw(self, seed: int, now_ns: int, action: str) -> int:
        """The delay of an action sent when the last block time was
        ``now_ns``, in run ``seed``."""
        return self._native.draw(seed, now_ns, action)

    def to_dict(self) -> dict:
        """Plain JSON from which :meth:`from_dict` rebuilds the same draws."""
        out: dict = {k: v for k, v in self.constant.items() if v is not None}
        if self.samples:
            out.update(run_ms=self.run_ms, samples=[list(s) for s in self.samples])
        return out

    @classmethod
    def from_dict(cls, d: dict) -> "Delays":
        """The inverse of :meth:`to_dict`."""
        extra = set(d) - {"samples", "run_ms", *ACTIONS}
        if extra:
            raise ValueError(f"unknown delay settings: {', '.join(sorted(map(str, extra)))}")
        return cls(d.get("samples", ()), **{k: v for k, v in d.items() if k != "samples"})

    def describe(self) -> dict:
        """What ``Simulation.assumptions`` records: per kind its constant,
        or the number of samples with their median and 90th percentile; and
        a SHA-256 over :meth:`to_dict`, to tell two logs apart."""
        summary = self._description
        return {**summary, **{a: summary[a].copy() for a in ACTIONS}}

    @cached_property
    def _description(self):
        # Settings are immutable. Repeated simulations with new seeds
        # need the same quantiles and digest of the complete sample log.
        by = {}
        for a in ACTIONS:
            k = self.constant[a]
            by[a] = {"constant": k} if k is not None else {
                "samples": sum(s[1] == a for s in self.samples),
                "p50": self.quantile(a, 0.5), "p90": self.quantile(a, 0.9)}
        return {**by, "run_ms": self.run_ms if self.is_random else None,
                "sha256": hashlib.sha256(json.dumps(self.to_dict(), sort_keys=True).encode()).hexdigest()}

    def __eq__(self, other) -> bool:
        # Constant-only exports omit the unused run length.
        return (isinstance(other, Delays) and self.constant == other.constant
                and self.samples == other.samples
                and (not self.samples or self.run_ms == other.run_ms))

    __hash__ = None

    def __repr__(self) -> str:
        parts = [f"{a}={self.constant[a]}" if self.constant[a] is not None else
                 f"{a}: {sum(s[1] == a for s in self.samples)} samples" for a in ACTIONS]
        return f"Delays({', '.join(parts)})"


def split(latency) -> tuple:
    """``simulate``'s ``latency`` as (constant blocks, Delays or None)."""
    if isinstance(latency, dict):
        latency = Delays.from_dict(latency)
    return (1, latency) if isinstance(latency, Delays) else (latency, None)
