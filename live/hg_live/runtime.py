"""The only end-to-end route is offline. There is no exchange write capability."""

from dataclasses import asdict
from uuid import uuid4

from .risk import reserve
from .strategy import State, decide, integer


def _check_session(db, generation, receipt):
    if not db.execute(
        """SELECT 1 FROM signing_session, nonces
        WHERE generation=? AND signer=? AND retired=0""",
        (generation, receipt["signer"]),
    ).fetchone():
        raise PermissionError("signing session retired")


class Shadow:
    def __init__(self, book, health, limits, signer, throttle, epoch, clock):
        self.book, self.j = book, book.j
        self.health, self.limits, self.signer = health, limits, signer
        self.throttle, self.epoch, self.clock = throttle, integer(epoch), clock
        self._health_epoch = health.epoch
        if (
            signer.j is not self.j
            or signer.instrument != health.instrument
            or health.instrument.symbol != self.j.market
        ):
            raise ValueError("incompatible services")
        # Claim the shared reader before the first clock sample. A desk
        # constructed late for a retired epoch must not take it back.
        with self.j.lock, self.health._handoff:
            if self._active(self.j.db):
                self.health._last_writer = (self.j.database, self.epoch)

    def _active(self, db):
        return db.execute(
            "SELECT 1 FROM control WHERE epoch=? AND stopped=0", (self.epoch,)
        ).fetchone() is not None

    def run(self, policy, budget):
        try:
            return self._run(policy, budget)
        except BaseException as exc:
            # A delayed writer may still reference a reader that has
            # explicitly reseeded since it last held account authority.
            # Even without a reader reset, a newer writer may have
            # already claimed the reader for its own decisions.
            with self.health._handoff:
                if (
                    self.health.epoch == self._health_epoch
                    and self.health._last_writer in (None, (self.j.database, self.epoch))
                ):
                    self.health.frame = None
            with self.j.tx() as db:
                if self._active(db):
                    self.health.frame = None
                    self.j.fence(db, type(exc).__name__)
            raise

    def _require_owner(self, db):
        if not self._active(db):
            raise PermissionError("superseded writer")

    def _run(self, policy, budget):
        clock, ref = self.clock()
        with self.j.tx() as db:
            self._require_owner(db)
            with self.health._handoff:
                self._health_epoch = self.health.epoch
                # Let run() stop only this epoch after rollback.
                frame = self.health._validate(clock, ref)
                self.health._last_writer = (self.j.database, self.epoch)
            snap = self.book.snapshot(db)
            verified = db.execute("SELECT verified_ns FROM totals").fetchone()[0]
            version = db.execute("SELECT version FROM control").fetchone()[0]
            state = State(
                snap["position"], tuple(row[0] for row in snap["working"]), version
            )
        batch = decide(policy, frame, state)
        decision = dict(
            frame=asdict(frame),
            state=asdict(state),
            budget=asdict(budget),
            intents=[asdict(a) for a in batch],
        )
        with self.j.tx() as db:
            self._require_owner(db)
            self.j.write(db, "decision", decision)
        if not batch:
            return None
        wire = self.signer.instrument.batch(batch)
        cancel = wire["type"] == "cancelByCloid"
        with self.j.tx() as db:
            self._require_owner(db)
            clock, ref = self.clock()
            if self.health._validate(clock, ref) != frame:
                raise PermissionError("superseded frame")
            p = db.execute("SELECT * FROM protection").fetchone()
            wall = clock.wall // 1000000
            expiry = min(
                p["cancel_at"] - 1000,
                wall + 5000,
                wall + (min(a.deadline_ns for a in batch) - clock.mono) // 1000000,
            )
            if (
                clock.mono >= p["heartbeat_until"]
                or (clock.wall + clock.uncertainty) // 1000000 >= expiry
            ):
                raise PermissionError("expired protection")
        if not cancel:
            if budget.version != version:
                raise PermissionError("wrong account cut")
            reserve(self.book, self.limits, budget, batch, clock.mono, self.epoch)
            version += len(batch)
        key = uuid4().hex
        generation = self.signer.generation
        with self.throttle.rehearsal(
            self.j.account, key, wall, wire["type"], len(batch)
        ):
            receipt = self.signer.rehearse(batch, self.epoch, wall, expiry, clock.mono)
            with self.j.tx() as db:
                self._require_owner(db)
                _check_session(db, generation, receipt)
                now, ref = self.clock()
                if self.health._validate(now, ref) != frame:
                    raise PermissionError("superseded frame")
                c = db.execute("SELECT * FROM control").fetchone()
                p = db.execute("SELECT * FROM protection").fetchone()
                if (
                    c["epoch"] != self.epoch
                    or c["stopped"]
                    or c["version"] != version
                    or now.mono >= p["heartbeat_until"]
                    or expiry + 1000 > p["cancel_at"]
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

    with book.j.tx() as db:
        book.j.fence(db, "external inhibit")
        epoch = db.execute("SELECT epoch FROM control").fetchone()[0]
    if (
        watchdog.j.account != book.j.account
        or watchdog.j.market != book.j.market
        or signer.j is not book.j
        or watchdog.j.database != book.j.database
    ):
        raise ValueError("wrong supervisor scope")
    clients = watchdog.tick(mono, wall_ms, expected_epoch=epoch)
    if not clients:
        return None
    with book.j.tx() as db:
        # Do not adopt an epoch started while the watchdog was enumerating.
        if not db.execute(
            "SELECT 1 FROM control WHERE epoch=? AND stopped=1", (epoch,)
        ).fetchone():
            raise PermissionError("supervisor lost authority")
        requests = tuple(
            Intent(c, 0, 0, mono + 1000000000, "watchdog", "cancel") for c in clients
        )
    key = uuid4().hex
    with throttle.rehearsal(
        book.j.account, key, wall_ms, "cancelByCloid", len(requests)
    ):
        generation = signer.generation
        receipt = signer.rehearse(requests, epoch, wall_ms, wall_ms + 1000, mono)
        with book.j.tx() as db:
            _check_session(db, generation, receipt)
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
