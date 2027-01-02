"""Deterministic, receipt-driven cross-venue replay with private venue events."""

from __future__ import annotations

import heapq
from copy import deepcopy
from dataclasses import dataclass
from itertools import count

from .outside import _clock

# Stable source order breaks ties within one phase. A zero-delay child
# follows its parent, then competes with the other still-pending events.
PRIORITY = {
    "depth": 0,
    "arrival": 1,
    "fill": 2,
    "ack": 3,
    "tick": 4,
    "block": 5,
    "timer": 6,
}


@dataclass(frozen=True)
class Event:
    kind: str
    venue: str
    recv_ns: int
    data: object = None
    exch_ns: int | None = None

    def __post_init__(self):
        if (
            self.kind not in PRIORITY
            or not self.venue
            or type(self.recv_ns) is not int
            or self.recv_ns < 0
        ):
            raise ValueError("invalid replay event")
        if self.exch_ns is not None and (
            type(self.exch_ns) is not int or not 0 <= self.exch_ns <= self.recv_ns
        ):
            raise ValueError("invalid exchange clock")
        if self.kind in ("arrival", "depth") and self.exch_ns != self.recv_ns:
            raise ValueError("private events run on the exchange clock")


_PLAIN = (int, float, str, bool, bytes, type(None))


def _snapshot(event):
    # A feed or block row normally carries only plain scalar columns.
    # Copy that flat mapping once. Nested and user-defined payloads can
    # share mutable references (including cycles), so copy the whole graph.
    if type(event) is not Event:
        return deepcopy(event)
    data = event.data
    if type(data) is dict:
        for key, value in data.items():
            if type(key) is not str or type(value) not in _PLAIN:
                return deepcopy(event)
        data = data.copy()
    elif type(data) not in _PLAIN:
        return deepcopy(event)
    if type(event.kind) is not str or type(event.venue) is not str or len(vars(event)) != 5:
        return deepcopy(event)
    return Event(event.kind, event.venue, event.recv_ns, data, event.exch_ns)


def ticks(venue, feed):
    """Adapt an outside.Feed in recorded receipt order."""
    for row in feed._by_recv.iter_rows(named=True):
        yield Event("tick", venue, row["recv_ns"], row, row.get("exch_ns"))


def blocks(replay, *, block_seen="node", depth=1, venue="HL"):
    """One completion per coin-touching replay block, including actual book columns.

    A reader gets blocks in order, so one written late holds back those after
    it, as in outside.simulate.
    """
    stamps, seen = _clock(replay, block_seen)
    i = floor = 0
    for chunk in replay.blocks(depth):
        for row in chunk.iter_rows(named=True):
            if i >= len(stamps) or row["ts_ns"] != stamps[i]:
                raise ValueError("replay clock mismatch")
            floor = max(floor, stamps[i], seen[i])
            yield Event("block", venue, floor, row, stamps[i])
            i += 1
    if i != len(stamps):
        raise ValueError("truncated replay")


@dataclass(frozen=True)
class Decision:
    trigger: Event
    requests: tuple[Event, ...]


def run(
    events, strategy, *, exchange=None, mode="event", until_ns=None, max_events=1000000
):
    """Replay a bounded tape. Call strategy.on_KIND(event) or strategy.on_event.

    Strategy callbacks return an iterable of strictly future timers or
    private arrivals. Exchange callbacks can only generate fills and acks.
    Neither receives the pending heap. Strategy owns its receipt-time state.
    """
    if mode not in ("event", "block") or type(max_events) is not int or max_events <= 0:
        raise ValueError("invalid replay settings")
    if until_ns is not None and (type(until_ns) is not int or until_ns < 0):
        raise ValueError("invalid end time")
    tape = []
    queue = []
    seq = count()

    def push(event, *, source=False):
        outside = until_ns is not None and event.recv_ns > until_ns
        # Skip source rows beyond the window. Charge every callback
        # output, including requests retained only in the decision log.
        if outside and source:
            return
        index = next(seq)
        if index >= max_events:
            raise ValueError("replay event budget exhausted")
        if outside:
            return
        entry = event.recv_ns, PRIORITY[event.kind], index, _snapshot(event)
        if source:
            tape.append(entry)
        else:
            heapq.heappush(queue, entry)

    for event in events:
        push(event, source=True)
    # Source rows are fixed and often already in receipt order. Pop from
    # the end, competing only with the heap of pending callback outputs.
    # Unique sequence numbers keep payloads out of all comparisons.
    tape.sort(reverse=True)
    log = []
    inbox = []
    while tape or queue:
        if tape and (not queue or tape[-1] < queue[0]):
            now, _, _, event = tape.pop()
        else:
            now, _, _, event = heapq.heappop(queue)
        private = event.kind in ("arrival", "depth")
        if private:
            if exchange is None:
                raise ValueError("private events require an exchange handler")
            emitted = exchange(event)
        else:
            if mode == "block":
                if event.kind != "block":
                    inbox.append(event)
                    continue
                emitted = strategy.on_block(_snapshot(event), tuple(inbox))
                inbox = []
            else:
                fn = getattr(strategy, "on_" + event.kind, None) or getattr(
                    strategy, "on_event", None
                )
                emitted = fn(_snapshot(event)) if fn else None
        requests = []
        for child in () if emitted is None else emitted:
            allowed = ("ack", "fill") if private else ("timer", "arrival")
            if (
                child.kind not in allowed
                or child.recv_ns < now
                or (child.kind == "timer" and child.recv_ns == now)
            ):
                raise ValueError("invalid or retroactive event")
            push(child)
            if not private:
                requests.append(_snapshot(child))
        if not private:
            log.append(Decision(event, tuple(requests)))
    return log
