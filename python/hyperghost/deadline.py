"""One WebSocket connection, one reader, one independent deadline watchdog."""

import threading
import time


def _uint(n):
    if type(n) is not int or n < 0:
        raise ValueError("expected an unsigned integer")
    return n


class DecisionGate:
    """Fence a downstream consumer after it has applied each L4 message.

    The sink must be bounded and return True to acknowledge an event. Log
    events to a durable destination in production. Create a new gate for
    each socket. Start the watchdog with a context manager.
    """

    def __init__(self, markets, sink, record, *, max_age_ns, max_silence_ns,
                 max_unverified, interval_ns, clock=time):
        self.markets = frozenset(markets)
        if not self.markets or isinstance(markets, str):
            raise ValueError("supply a nonempty collection of market names")
        self.age = _uint(max_age_ns)
        self.silence = _uint(max_silence_ns)
        self.distance = _uint(max_unverified)
        self.interval = _uint(interval_ns)
        if not 0 < self.interval <= min(self.age, self.silence):
            raise ValueError("watch interval must fit both deadlines")
        self.clock, self.sink, self.record = clock, sink, record
        self.lock = threading.Lock()
        self.stop = threading.Event()
        self.pending = {}
        self.snapshots = {}
        self.rebuilding = True
        self.last = None
        self.deadline = None
        self._anchor = None
        self._checked = None
        self.failed = False
        self.closed = False
        self.reason = None
        self.serial = 0
        self._signal("startup")

    def _request(self, event):
        try:
            return self.sink(event.copy()) is True
        except Exception:
            return False

    def _emergency(self, reason):
        """Send an inhibit past a recorder that has failed."""
        self.serial += 1
        self._request(dict(id=self.serial, kind="inhibit", reason=reason,
                           key=self.last, at_ns=self.clock.monotonic_ns()))

    def _signal(self, reason):
        if self.failed and self.reason == "record_failed":
            # Nothing more can be recorded. Closing the gate is still told to
            # the supervisor, which may have missed the emergency inhibit.
            if reason == "closed":
                self._emergency(reason)
            return
        self.reason = reason
        self.serial += 1
        event = dict(id=self.serial, kind="inhibit" if reason else "recover",
                     reason=reason, key=self.last, at_ns=self.clock.monotonic_ns())
        if reason is None:
            event.update(deadline_ns=self.deadline, expires_wall_ns=self.stamp + self.age)
        try:
            self.record(event.copy())
            # Durable logging can take longer than the whole freshness budget.
            # Pair the suppressed intent with its own negative acknowledgment.
            if reason is None and (expired := self._expiry()):
                self.record(dict(id=self.serial, kind="ack", ok=False, skipped=expired,
                                 at_ns=self.clock.monotonic_ns()))
                self._inhibit(expired)
                return
            ok = self._request(event)
            self.record(dict(id=self.serial, kind="ack", ok=ok, at_ns=self.clock.monotonic_ns()))
        except Exception:
            # An acknowledgment can fail to persist after a recovery reached
            # the supervisor. Stop it even when the journal is unavailable.
            self.failed = True
            self.deadline = None
            self.reason = "record_failed"
            self._emergency(self.reason)
            return
        if not ok:
            self.failed = True
            self.reason = "unacknowledged"
            if reason is None:
                self._signal("unacknowledged")

    def _inhibit(self, reason, reset=False):
        self.deadline = None
        if reset:
            self.rebuilding = True
            self.snapshots.clear()
            self.pending.clear()
        if self.reason != reason:
            self._signal(reason)

    def _age_at(self, mono):
        # Carry the highest observed wall time forward with elapsed time.
        # A corrected clock step can hold back new markers for one age
        # budget, but cannot keep a connection blocked indefinitely.
        wall = self.clock.time_ns()
        if self._checked is not None and mono < self._checked:
            return None
        self._checked = mono
        if (self._anchor is None or mono - self._anchor > self.age
                or wall >= self._wall + mono - self._anchor):
            self._anchor, self._wall = mono, wall
        if wall < self.stamp:
            return None
        return self._wall + mono - self._anchor - self.stamp

    def _expiry(self):
        mono = self.clock.monotonic_ns()
        age = self._age_at(mono)
        if age is None:
            return "clock"
        if mono >= self.deadline or age >= self.age:
            return "expired"
        return None

    def _check(self):
        if self.deadline is None:
            # Timer ticks while inhibited can see a later clock than the
            # next marker. Retain that evidence without issuing a new stop.
            if self.last is not None and not (self.failed or self.closed):
                self._age_at(self.clock.monotonic_ns())
            return None
        if reason := self._expiry():
            self._inhibit(reason)
        return self.last if self.deadline is not None and not (
            self.reason or self.failed or self.pending or self.closed) else None

    def eligible(self):
        """Return (generation, sequence, height) or None at decision time."""
        with self.lock:
            return self._check()

    def observe(self, message):
        """Call only after applying the message to the corresponding book."""
        with self.lock:
            if self.closed or self.failed:
                return
            self._check()
            # Expiry can itself issue an inhibit. Never tell the supervisor
            # to recover on this marker if it did not acknowledge that stop.
            if self.failed:
                return
            try:
                channel, data = message["channel"], message["data"]
                if channel == "error" or (channel == "status" and data["serving"] is not True):
                    self._inhibit("stopped", True)
                elif channel == "l4Book":
                    if "Snapshot" in data:
                        snap = data["Snapshot"]
                        if not self.rebuilding or not self.snapshots:
                            self._inhibit("snapshot", True)
                        coin = snap["coin"]
                        if coin in self.snapshots or coin not in self.markets:
                            raise ValueError
                        self.snapshots[coin] = _uint(snap["height"])
                    else:
                        u = data["Updates"]
                        coin, height = u["coin"], _uint(u["height"])
                        if coin not in self.snapshots or height <= self.snapshots[coin]:
                            raise ValueError
                        if coin in self.pending and (
                                self.last or height <= self.pending[coin]):
                            raise ValueError
                        self.pending[coin] = height
                elif channel == "blockEnd":
                    self._marker(data)
            except (TypeError, ValueError, KeyError, AttributeError):
                self._inhibit("invalid_stream", True)

    def _marker(self, data):
        g, seq, h = (_uint(data[k]) for k in ("generation", "sequence", "height"))
        stamp = data["timeNs"]
        if not isinstance(stamp, str) or not stamp.isascii() or not stamp.isdecimal():
            raise ValueError
        chain_ns = int(stamp)
        distance = _uint(data["blocksSinceVerified"])
        # Blocks can pass between the book subscriptions and the first marker.
        # The server sends every update after a snapshot, so earlier heights
        # are complete there. After any later reset they must be current.
        first = self.last is None
        if self.snapshots.keys() != self.markets or any(
                v > h or (v != h and not first) for v in self.pending.values()):
            raise ValueError
        if data["reset"] is not self.rebuilding:
            raise ValueError
        if self.rebuilding:
            if self.last and g <= self.last[0]:
                raise ValueError
            if any(v > h or (v < h - 1 and not first) for v in self.snapshots.values()):
                raise ValueError
        elif data["reset"] is not False or not self.last or self.last[:3] != (g, seq-1, h-1):
            raise ValueError
        elif chain_ns < self.stamp:
            raise ValueError
        self.rebuilding = False
        self.pending.clear()
        self.last = g, seq, h
        self.stamp = chain_ns
        self.received = self.clock.monotonic_ns()
        age = self._age_at(self.received)
        if age is None or age >= self.age:
            self._inhibit("age")
        elif distance > self.distance:
            self._inhibit("unverified")
        else:
            self.deadline = self.received + min(self.silence, self.age - age)
            if self.reason:
                self._signal(None)
            self._check()

    def _watch(self):
        while not self.stop.wait(self.interval / 1e9):
            self.eligible()

    def __enter__(self):
        self.thread = threading.Thread(target=self._watch, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *_):
        with self.lock:
            self.closed = True
            self._inhibit("closed", True)
        self.stop.set()
        self.thread.join()
