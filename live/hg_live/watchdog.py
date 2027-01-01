"""Standalone supervisor. Cancel requests are journaled locally, never sent."""

import argparse
import time

from .journal import Journal
from .strategy import integer


class Watchdog:
    def __init__(self, journal):
        self.j = journal
        journal.initialize("""
        CREATE TABLE IF NOT EXISTS protection(id INTEGER PRIMARY KEY CHECK(id=1),
          heartbeat_until INTEGER, cancel_at INTEGER, confirmed_day INTEGER, triggers INTEGER);
        INSERT OR IGNORE INTO protection VALUES(1,0,0,0,0);
        CREATE TABLE IF NOT EXISTS sweep(client TEXT, oid INTEGER, epoch INTEGER,
          PRIMARY KEY(client,epoch));
        """)

    def scheduled(self, now_ms, due_ms, used, accepted):
        integer(now_ms, 1)
        integer(due_ms, 1)
        if due_ms - now_ms < 5000 or integer(used) >= 10:
            raise ValueError("dead man protection unavailable")
        request = dict(type="scheduleCancel", time=due_ms)
        with self.j.tx() as db:
            self.j.write(db, "schedule", dict(action=request, accepted=accepted))
            active, previous = db.execute(
                "SELECT stopped=0, cancel_at FROM control, protection"
            ).fetchone()
            late = active and now_ms + 1000 >= previous
            if late:
                self.j.fence(db, "schedule expired", wall_ms=now_ms)
            elif accepted is True:
                db.execute(
                    "UPDATE protection SET cancel_at=?,confirmed_day=?,triggers=?",
                    (due_ms, due_ms // 86400000, used),
                )
        if late:
            raise PermissionError("schedule expired")
        return request

    def beat(self, epoch, mono_ns, ttl_ns):
        deadline = integer(integer(mono_ns, 1) + integer(ttl_ns, 1))
        with self.j.tx() as db:
            row = db.execute(
                "SELECT heartbeat_until FROM control, protection WHERE epoch=? AND stopped=0",
                (integer(epoch),),
            ).fetchone()
            if row is None:
                raise PermissionError("fenced writer")
            if not row[0] or mono_ns < row[0]:
                db.execute("UPDATE protection SET heartbeat_until=?", (deadline,))
                return
            self.j.fence(db, "heartbeat expired", at=mono_ns)
        # Raise only after committing the stop, even if the poller hasn't run.
        raise PermissionError("heartbeat expired")

    def tick(self, now_ns, wall_ms, guard_ms=1000, *, expected_epoch=None):
        integer(guard_ms, 1)
        with self.j.tx() as db:
            c = db.execute("SELECT * FROM control").fetchone()
            # A delayed emergency sweep must not evaluate a successor's
            # protection using a sample taken before recovery.
            if expected_epoch is not None and (
                c["epoch"] != integer(expected_epoch) or not c["stopped"]
            ):
                raise PermissionError("supervisor lost authority")
            p = db.execute("SELECT * FROM protection").fetchone()
            if not c["stopped"]:
                if (
                    type(now_ns) is int
                    and type(wall_ms) is int
                    and 0 < now_ns < p["heartbeat_until"]
                    and 0 < wall_ms
                    and wall_ms + guard_ms < p["cancel_at"]
                    and p["triggers"] < 10
                ):
                    return ()
                self.j.fence(db, "watchdog", at=now_ns if type(now_ns) is int else None)
            epoch = db.execute("SELECT epoch FROM control").fetchone()[0]
            outstanding = []
            # A sweep before the first acknowledgement has a NULL oid.
            # Distinguish it from a client absent from this epoch's sweep.
            rows = db.execute(
                """SELECT o.client,o.oid,s.client,s.oid
                   FROM orders o LEFT JOIN sweep s
                   ON s.client=o.client AND s.epoch=?
                   WHERE o.leaves!=0""",
                (epoch,),
            ).fetchall()
            for client, oid, previous, prior_oid in rows:
                if previous is None or prior_oid != oid:
                    self.j.write(
                        db,
                        "cancel_requested",
                        dict(client=client, oid=oid, epoch=epoch),
                    )
                    db.execute(
                        "INSERT OR REPLACE INTO sweep VALUES(?,?,?)",
                        (client, oid, epoch),
                    )
                outstanding.append(client)
            return tuple(outstanding)

    def report(self, now_ns, max_age):
        integer(now_ns, 1)
        integer(max_age, 1)
        with self.j.tx() as db:
            t = db.execute("SELECT * FROM totals").fetchone()
            if not t["verified_ns"] or not 0 <= now_ns - t["verified_ns"] < max_age:
                return None, None
            return (
                not db.execute("SELECT 1 FROM orders WHERE leaves!=0").fetchone(),
                t["position"] == 0,
            )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("path", "account", "market"):
        parser.add_argument(name)
    args = parser.parse_args()
    j = Journal(args.path, args.account, args.market)
    guard = Watchdog(j)
    try:
        while True:
            guard.tick(time.monotonic_ns(), time.time_ns() // 1000000)
            time.sleep(0.05)
    finally:
        j.stop("watchdog exited")
        j.close()


if __name__ == "__main__":
    main()
