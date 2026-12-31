"""The only end-to-end route is offline. There is no exchange write capability."""

from dataclasses import asdict
from uuid import uuid4

from .risk import reserve
from .strategy import State, decide


class Shadow:
    def __init__(self, book, health, limits, signer, throttle, epoch, clock):
        self.book, self.j = book, book.j
        self.health, self.limits, self.signer = health, limits, signer
        self.throttle, self.epoch, self.clock = throttle, epoch, clock
        if (
            signer.j is not self.j
            or signer.instrument != health.instrument
            or health.instrument.symbol != self.j.market
        ):
            raise ValueError("incompatible services")

    def run(self, policy, budget):
        try:
            return self._run(policy, budget)
        except Exception as exc:
            self.j.stop(type(exc).__name__)
            raise

    def _run(self, policy, budget):
        clock, ref = self.clock()
        frame = self.health.check(clock, ref)
        with self.j.tx() as db:
            snap = self.book.snapshot(db)
            verified = db.execute("SELECT verified_ns FROM totals").fetchone()[0]
            version = db.execute("SELECT version FROM control").fetchone()[0]
            state = State(
                snap["position"], tuple(row[0] for row in snap["working"]), version
            )
        batch = decide(policy, frame, state)
        self.j.append(
            "decision",
            dict(
                frame=asdict(frame),
                state=asdict(state),
                budget=asdict(budget),
                intents=[asdict(a) for a in batch],
            ),
        )
        if not batch:
            return None
        wire = self.signer.instrument.batch(batch)
        cancel = wire["type"] == "cancelByCloid"
        if not cancel:
            if budget.version != version:
                raise PermissionError("wrong account cut")
            reserve(self.book, self.limits, budget, batch, clock.mono, self.epoch)
            version += len(batch)
        key = uuid4().hex
        wall = clock.wall // 1000000
        with self.throttle.rehearsal(
            self.j.account, key, wall, wire["type"], len(batch)
        ):
            expiry = wall + min(
                5000, (min(a.deadline_ns for a in batch) - clock.mono) // 1000000
            )
            receipt = self.signer.rehearse(batch, self.epoch, wall, expiry, clock.mono)
            now, ref = self.clock()
            if self.health.check(now, ref) != frame:
                raise PermissionError("superseded frame")
            with self.j.tx() as db:
                c = db.execute("SELECT * FROM control").fetchone()
                p = db.execute("SELECT * FROM protection").fetchone()
                if (
                    c["epoch"] != self.epoch
                    or c["stopped"]
                    or c["version"] != version
                    or now.mono >= p["heartbeat_until"]
                    or now.wall // 1000000 + 1000 >= p["cancel_at"]
                    or (now.wall + now.uncertainty) // 1000000 >= expiry
                    or not 0 <= now.mono - budget.observed_ns < self.limits.age_ns
                    or (
                        not cancel and not 0 <= now.mono - verified < self.limits.age_ns
                    )
                    or any(a.deadline_ns <= now.mono for a in batch)
                ):
                    raise PermissionError("expired dispatch")
                for a in batch:
                    self.book.step(db, a.client, "cancel" if cancel else "attempt")
                self.j.write(db, "simulated_attempt", dict(id=key, receipt=receipt))
        return {"submitted": False, "receipt": receipt, "request": key}


def emergency(book, watchdog, signer, throttle, mono, wall_ms):
    """Independent, cancel-only dry run even when quotes, prices and the
    strategy are unavailable. No successful attempt clears outstanding risk."""
    from .strategy import Intent

    if watchdog.j.account != book.j.account or signer.j is not book.j:
        raise ValueError("wrong supervisor scope")
    book.j.stop("external inhibit")
    clients = watchdog.tick(mono, wall_ms)
    if not clients:
        return None
    with book.j.tx() as db:
        epoch = db.execute("SELECT epoch FROM control").fetchone()[0]
        requests = tuple(
            Intent(c, 0, 0, mono + 1000000000, "watchdog", "cancel") for c in clients
        )
    key = uuid4().hex
    with throttle.rehearsal(
        book.j.account, key, wall_ms, "cancelByCloid", len(requests)
    ):
        receipt = signer.rehearse(requests, epoch, wall_ms, wall_ms + 1000, mono)
        with book.j.tx() as db:
            if not db.execute(
                "SELECT 1 FROM control WHERE epoch=? AND stopped=1", (epoch,)
            ).fetchone():
                raise PermissionError("supervisor lost authority")
            for c in clients:
                if db.execute(
                    "SELECT 1 FROM orders WHERE client=? AND leaves!=0", (c,)
                ).fetchone():
                    book.step(db, c, "cancel")
            book.j.write(db, "simulated_cancel", dict(id=key, receipt=receipt))
    return {"submitted": False, "receipt": receipt, "request": key}
