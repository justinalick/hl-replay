"""Single instrument per account. Integer lots and 1e-8 USDC."""

import json
from hashlib import sha256

from .feed import address
from ._oms import transition
from .journal import encode, require_transaction
from .strategy import integer, units


# The dispositions Hyperliquid documents for an order status, by what they do
# to the order. Anything else, "triggered" included, stops the account.
DISPOSITIONS = {
    **{k: k for k in ("open", "filled", "canceled", "rejected")},
    **dict.fromkeys(
        (
            "marginCanceled",
            "vaultWithdrawalCanceled",
            "openInterestCapCanceled",
            "selfTradeCanceled",
            "reduceOnlyCanceled",
            "siblingFilledCanceled",
            "delistedCanceled",
            "liquidatedCanceled",
            "scheduledCancel",
        ),
        "canceled",
    ),
    **dict.fromkeys(
        (
            "tickRejected",
            "minTradeNtlRejected",
            "perpMarginRejected",
            "reduceOnlyRejected",
            "badAloPxRejected",
            "iocCancelRejected",
            "badTriggerPxRejected",
            "marketOrderNoLiquidityRejected",
            "positionIncreaseAtOpenInterestCapRejected",
            "positionFlipAtOpenInterestCapRejected",
            "tooAggressiveAtOpenInterestCapRejected",
            "openInterestIncreaseRejected",
            "insufficientSpotBalanceRejected",
            "oracleRejected",
            "perpMaxPositionRejected",
        ),
        "rejected",
    ),
}


def _manifest(rows):
    digest = sha256(b"hg-live-executions-v1\n")
    count = 0
    last = None
    for oid, tid, body in rows:
        key = (integer(oid, 1), integer(tid))
        if last is not None and key <= last:
            raise ValueError("duplicate or unordered execution")
        last = key
        digest.update(body.encode())
        digest.update(b"\n")
        count += 1
    return dict(count=count, sha256=digest.hexdigest())


def execution_summary(fills):
    """Summarize one independent, complete set of normalized fill events."""
    rows = []
    for event in fills:
        if event["kind"] != "fill":
            raise ValueError("expected normalized fills")
        rows.append((event["oid"], event["trade"], encode(event)))
    return _manifest(sorted(rows))


class Ledger:
    def __init__(self, journal, position=0, cash=0):
        self.j = journal
        journal.initialize("""
        CREATE TABLE IF NOT EXISTS orders(
          client TEXT PRIMARY KEY, strategy TEXT, oid INTEGER UNIQUE,
          qty INTEGER, price INTEGER, filled INTEGER, leaves INTEGER,
          state TEXT, deadline INTEGER);
        CREATE INDEX IF NOT EXISTS active ON orders(client) WHERE leaves!=0;
        CREATE TABLE IF NOT EXISTS trades(oid INTEGER, tid INTEGER, body TEXT,
          applied INTEGER, PRIMARY KEY(oid,tid));
        CREATE INDEX IF NOT EXISTS orphans ON trades(oid) WHERE applied=0;
        CREATE TABLE IF NOT EXISTS movements(tx TEXT PRIMARY KEY, body TEXT);
        CREATE TABLE IF NOT EXISTS funds(time INTEGER PRIMARY KEY, body TEXT);
        CREATE TABLE IF NOT EXISTS totals(id INTEGER PRIMARY KEY CHECK(id=1),
          position INTEGER, cash INTEGER, watermark INTEGER, verified_ns INTEGER);
        """)
        with journal.tx() as db:
            if db.execute("SELECT * FROM totals").fetchone() is None:
                db.execute(
                    "INSERT INTO totals VALUES(1,?,?,-1,0)",
                    (integer(position, -(2**62)), integer(cash, -(2**62))),
                )
                journal.write(db, "opening", dict(position=position, cash=cash))

    @staticmethod
    def changed(db):
        require_transaction(db)
        db.execute("UPDATE control SET version=version+1")
        db.execute("UPDATE totals SET verified_ns=0")

    def reserve(self, db, intent):
        require_transaction(db)
        if intent.kind != "order":
            raise ValueError("new order required")
        db.execute(
            "INSERT INTO orders VALUES(?,?,NULL,?,?,0,?,'reserved',?)",
            (
                intent.client,
                intent.strategy,
                intent.lots,
                intent.price,
                intent.lots,
                intent.deadline_ns,
            ),
        )
        self.j.write(
            db,
            "reserved",
            dict(
                client=intent.client,
                strategy=intent.strategy,
                qty=intent.lots,
                price=intent.price,
                deadline=intent.deadline_ns,
            ),
        )
        self.changed(db)

    def step(self, db, client, kind, value=0):
        """Record a local action. Venue outcomes require ingested evidence."""
        if kind not in ("attempt", "cancel", "cancel_ack", "cancel_failed"):
            raise ValueError("venue transitions require evidence")
        self._transition(db, client, kind, value)

    def _transition(self, db, client, kind, value):
        require_transaction(db)
        row = db.execute("SELECT * FROM orders WHERE client=?", (client,)).fetchone()
        if row is None:
            raise ValueError("unknown client")
        stage, filled, remaining = transition(
            row["state"], row["qty"], row["filled"], kind, integer(value, -(2**62))
        )
        db.execute(
            "UPDATE orders SET state=?,filled=?,leaves=? WHERE client=?",
            (stage, filled, remaining, client),
        )
        self.j.write(db, "transition", dict(client=client, kind=kind, value=value))
        self.changed(db)

    @staticmethod
    def credit(db, qty, cash):
        require_transaction(db)
        t = db.execute("SELECT * FROM totals").fetchone()
        db.execute(
            "UPDATE totals SET position=?,cash=?",
            (
                integer(t["position"] + qty, -(2**62)),
                integer(t["cash"] + cash, -(2**62)),
            ),
        )

    def _flush(self, db, oid):
        row = db.execute(
            "SELECT client,qty,price FROM orders WHERE oid=?", (oid,)
        ).fetchone()
        if row is None:
            return
        for trade in db.execute(
            # The primary key is already sorted but scans the entire fill
            # history of a long-lived order on each new execution.
            """SELECT * FROM trades INDEXED BY orphans
               WHERE oid=? AND applied=0 ORDER BY tid""",
            (oid,),
        ).fetchall():
            event = json.loads(trade["body"])
            if (event["price"] - row["price"]) * row["qty"] > 0:
                raise ValueError("execution outside reserved limit")
            self._transition(db, row["client"], "fill", event["qty"])
            db.execute(
                "UPDATE trades SET applied=1 WHERE oid=? AND tid=?", (oid, trade["tid"])
            )

    def _event(self, db, e):
        kind = e["kind"]
        body = encode(e)
        if kind == "ledger":
            tx, delta = e["tx"], e["delta"]
            if not isinstance(tx, str) or not tx:
                raise ValueError("missing transaction")
            old = db.execute("SELECT body FROM movements WHERE tx=?", (tx,)).fetchone()
            if old:
                if old[0] != body:
                    raise ValueError("ledger correction")
                return
            amount = integer(units(delta["usdc"], 8), 1)
            if delta["type"] == "subAccountTransfer":
                source = address(delta["user"])
                dest = address(delta["destination"])
                if source == dest or self.j.account not in (source, dest):
                    raise ValueError("out of scope transfer")
                if source == self.j.account:
                    amount = -amount
            elif delta["type"] != "deposit":
                raise ValueError("review nonstandard movement")
            self.credit(db, 0, amount)
            db.execute("INSERT INTO movements VALUES(?,?)", (tx, body))
            self.changed(db)
            return
        if kind == "funding":
            key = integer(e["time"])
            old = db.execute("SELECT body FROM funds WHERE time=?", (key,)).fetchone()
            if old and old[0] != body:
                raise ValueError("funding correction")
            if not old:
                db.execute("INSERT INTO funds VALUES(?,?)", (key, body))
                self.credit(db, 0, integer(e["amount"], -(2**62)))
                self.changed(db)
            return
        if kind == "balance":
            position = integer(e["position"], -(2**62))
            if position != db.execute("SELECT position FROM totals").fetchone()[0]:
                raise ValueError("position divergence")
            return
        if kind not in ("status", "fill"):
            raise ValueError("unclassified ledger change requires review")
        oid = integer(e["oid"], 1)
        if kind == "fill":
            tid = integer(e["trade"])
            old = db.execute(
                "SELECT body FROM trades WHERE oid=? AND tid=?", (oid, tid)
            ).fetchone()
            if old:
                if old[0] != body:
                    raise ValueError("trade correction")
                return
            if e["token"] != "USDC" or not e["qty"]:
                raise ValueError("invalid settlement")
            integer(e["price"], 1)
            db.execute("INSERT INTO trades VALUES(?,?,?,0)", (oid, tid, body))
            self.credit(
                db,
                integer(e["qty"], -(2**62)),
                integer(e["pnl"], -(2**62)) - integer(e["fee"], -(2**62)),
            )
            self.changed(db)
            self._flush(db, oid)
            return
        client = e.get("client")
        if client is None:
            client = db.execute(
                "SELECT client FROM orders WHERE oid=?", (oid,)
            ).fetchone()
            if client is None:
                raise ValueError("unbound order")
            client = client[0]
        if (
            db.execute(
                "UPDATE orders SET oid=? WHERE client=? AND (oid IS NULL OR oid=?)",
                (oid, client, oid),
            ).rowcount
            != 1
        ):
            raise ValueError("identity conflict")
        # Older journal rows lack both fields. New wire updates always
        # carry both, including terminal updates with no signed leaves.
        if "original" in e or "limit" in e:
            terms = (integer(e["original"], -(2**62)), integer(e["limit"], 1))
            if terms != tuple(
                db.execute(
                    "SELECT qty,price FROM orders WHERE oid=?", (oid,)
                ).fetchone()
            ):
                raise ValueError("reservation terms conflict")
        self._flush(db, oid)
        outcome = DISPOSITIONS.get(e["status"])
        if outcome is None:
            raise ValueError("unsupported venue disposition")
        left = integer(e["leaves"], -(2**63 - 1))
        if outcome in ("canceled", "rejected") and left:
            # The venue reports the size an order had left when it ended. It
            # must agree with the fills seen so far, then nothing works on.
            row = db.execute(
                "SELECT qty,filled FROM orders WHERE client=?", (client,)
            ).fetchone()
            if left != row["qty"] - row["filled"]:
                raise ValueError("unexplained size at the end of an order")
            left = 0
        self._transition(db, client, outcome, left)

    def capture(self, kind, event):
        if kind == "raw":
            self.j.append(kind, event)
        elif kind != "private" or not self.ingest(event):
            raise ValueError("private stream dispute")

    def ingest(self, event, *, recovery_epoch=None):
        """Keep disputed evidence even if the entire projection update rolls back."""
        with self.j.tx() as db:
            if recovery_epoch is not None and not db.execute(
                "SELECT 1 FROM control WHERE epoch=? AND stopped=1",
                (integer(recovery_epoch),),
            ).fetchone():
                raise PermissionError("backfill superseded")
            try:
                # Both journal and projection must see this same snapshot,
                # even if the caller reuses a nested message during a write.
                event = json.loads(encode(event))
            except (TypeError, ValueError, OverflowError, RecursionError) as err:
                # We cannot store this payload as JSON. Persist the reason
                # and revoke any prior clearance in the same transaction.
                self.j.fence(db, "invalid private evidence")
                self.j.write(db, "dispute", dict(reason=type(err).__name__))
                return False
            self.j.write(db, "evidence", event)
            db.execute("SAVEPOINT apply_event")
            try:
                self._event(db, event)
            except Exception as err:
                db.execute("ROLLBACK TO apply_event")
                db.execute(
                    "UPDATE control SET stopped=1,reason='dispute',epoch=epoch+1"
                )
                self.changed(db)
                self.j.write(db, "dispute", dict(reason=type(err).__name__))
                return False
            return True

    @staticmethod
    def snapshot(db):
        # One statement gives autocommit readers the same SQLite snapshot
        # for balances and leaves, even as another connection applies a fill.
        # NULL sorts before every client ID, so the totals row comes
        # first without copying both balances into every working row.
        rows = db.execute(
            """SELECT NULL AS client,NULL AS oid,position,cash FROM totals
               UNION ALL
               SELECT client,oid,leaves,price FROM orders WHERE leaves!=0
               ORDER BY client"""
        )
        client, _, position, cash = next(rows)
        if client is not None:
            raise ValueError("missing account totals")
        return dict(position=position, cash=cash, working=[list(row) for row in rows])

    def reconcile(self, cut, now, oms, venue):
        """Independent normalized snapshots include a verified complete watermark."""
        try:
            integer(cut)
            integer(now, 1)
            # Freeze input before the comparison. Reject non-JSON amounts even
            # on an already stale cut instead of retaining an older clearance.
            left, right = encode(oms), encode(venue)
            return self._compare(cut, now, left, right)
        except Exception:
            self.j.stop("invalid comparison")
            raise

    def _compare(self, cut, now, left, right):
        # Stream the unique index without holding the SQLite writer lock.
        # A concurrent stop or mutation invalidates this scan.
        with self.j.lock:
            version = tuple(
                self.j.db.execute("SELECT epoch,version FROM control").fetchone()
            )
            executions = _manifest(
                self.j.db.execute("SELECT oid,tid,body FROM trades ORDER BY oid,tid")
            )
        with self.j.tx() as db:
            expected = dict(
                self.snapshot(db),
                cut=cut,
                account=self.j.account,
                market=self.j.market,
                complete=True,
                executions=executions,
            )
            t = db.execute("SELECT watermark FROM totals").fetchone()
            current = tuple(db.execute("SELECT epoch,version FROM control").fetchone())
            matches = left == right == encode(expected)
            ok = (
                version == current
                and not db.execute(
                    "SELECT 1 FROM events WHERE kind='dispute' LIMIT 1"
                ).fetchone()
                and not db.execute(
                    "SELECT 1 FROM events WHERE kind='private' LIMIT 1"
                ).fetchone()
                and cut > t[0]
                and matches
                and not db.execute(
                    "SELECT 1 FROM trades WHERE applied=0 LIMIT 1"
                ).fetchone()
                and not db.execute(
                    "SELECT 1 FROM orders WHERE leaves!=0 AND state!='open' LIMIT 1"
                ).fetchone()
            )
            revised = False
            if cut == t[0]:
                # A racing projection update invalidates local clearance,
                # but cannot change what each source reported at this cut.
                # Compare the two source reports with their own prior values
                # at this cut, skipping intervening lower watermarks.
                for (body,) in db.execute(
                    "SELECT body FROM events WHERE kind='comparison' ORDER BY seq DESC"
                ):
                    prior = json.loads(body)
                    if prior["cut"] == cut:
                        revised = (
                            encode(prior["oms"]) != left
                            or encode(prior["venue"]) != right
                        )
                        break
                else:
                    raise ValueError("missing comparison for watermark")
            db.execute(
                "UPDATE totals SET watermark=max(watermark,?),verified_ns=?",
                (cut, now if ok else 0),
            )
            self.j.write(
                db,
                "comparison",
                dict(
                    ok=ok,
                    cut=cut,
                    oms=json.loads(left),
                    venue=json.loads(right),
                    executions=executions,
                ),
            )
            if not ok:
                if revised:
                    self.j.write(db, "dispute", dict(reason="revised watermark"))
                db.execute(
                    "UPDATE control SET stopped=1,reason='mismatch',epoch=epoch+1"
                )
            return ok
