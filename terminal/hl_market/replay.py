"""Historical playback with bounded browser memory and scanner pre-roll."""

from contextlib import closing
from pathlib import Path

from . import scanner, web
from .store import open_db, read

LIMIT = 20000


class Replay:
    def __init__(
        self,
        path,
        coin=None,
        start=1,
        end=None,
        at=None,
        rules=scanner.DEFAULT,
        clock="auto",
        suppress_catchup=False,
    ):
        self.path = path
        self.identity = Path(path).stat()
        self.clock = clock
        self.suppress_catchup = suppress_catchup
        self.rules = scanner.ruleset(rules)
        with closing(open_db(path)) as db:
            db.execute("BEGIN")
            last = db.execute("SELECT coalesce(max(seq),0) FROM events").fetchone()[0]
            self.end = last if end is None else min(last, end)
            self.start = start
            if not 1 <= start <= self.end:
                raise ValueError("empty or inverted sequence range")
            self.coins = [
                r[0]
                for r in db.execute(
                    "SELECT DISTINCT coin FROM events WHERE seq BETWEEN ? AND ? ORDER BY coin",
                    (start, self.end),
                )
            ]
            if not self.coins or coin is not None and coin not in self.coins:
                raise ValueError("no events for selection")
            if at is not None:
                if not start <= at <= self.end:
                    raise ValueError("seek outside selection")
                row = db.execute(
                    "SELECT coin FROM events WHERE seq=?", (at,)
                ).fetchone()
                if not row or coin and coin != row[0]:
                    raise ValueError("seek event missing or wrong market")
                coin = row[0]
            self.initial = coin or self.coins[0]
            self.at = at

    @web.same_tape
    def api(self, path, q):
        if path == "/analysis":
            from .observatory import panel

            return panel(self, q)
        if path == "/orders":
            from .l4 import details

            return details(self, q)
        if path == "/meta":
            return {
                "mode": "replay",
                "coins": self.coins,
                "initial": self.initial,
                "at": self.at,
            }
        if path != "/data" or q["coin"][0] not in self.coins:
            raise ValueError("unknown route or market")
        coin = q["coin"][0]
        engine = scanner.Scanner(self.rules, self.clock, self.suppress_catchup)
        with closing(open_db(self.path)) as db:
            db.execute("BEGIN")
            start = self.start
            anchor = int(q["anchor"][0]) if "anchor" in q else self.at
            if anchor is not None:
                if not self.start <= anchor <= self.end:
                    raise ValueError("anchor outside selection")
                row = db.execute(
                    "SELECT seq FROM events WHERE coin=? AND seq BETWEEN ? AND ? ORDER BY seq DESC LIMIT 1 OFFSET ?",
                    (coin, start, anchor, LIMIT // 2),
                ).fetchone()
                if row:
                    start = row[0]
            rows = read(db, start - 1, self.end, coin, LIMIT + 1)
            if not rows:
                raise ValueError("no retained data")
            events = rows[:LIMIT]
            limited = len(rows) > LIMIT or start > self.start
            # This request creates a new, single-market scanner. If no
            # rule applies, even the pre-roll has no observable effect.
            if not any("coins" not in r or coin in r["coins"] for r in self.rules):
                return {"events": events, "alerts": [], "limited": limited}
            # Replay from the last gap to preserve cooldowns and rolling history.
            prev = db.execute(
                "SELECT coalesce(max(seq),0) FROM events WHERE coin=? AND seq<? AND kind='gap'",
                (coin, start),
            ).fetchone()[0]
            while batch := read(db, prev, start - 1, coin):
                for event in batch:
                    engine.step(event)
                prev = batch[-1]["seq"]
            alerts = [a for e in events for a in engine.step(e)]
            return {
                "events": events,
                "alerts": alerts,
                "limited": limited,
            }


def run(args):
    rules = scanner.load_rules(args.rules)
    web.serve(
        Replay(
            args.db,
            args.coin,
            args.start_seq,
            args.end_seq,
            args.at_seq,
            rules,
            args.clock,
            args.suppress_catchup,
        ),
        args.port,
    )


def register(commands):
    p = commands.add_parser(
        "replay", help="Inspect recorded events by sequence on localhost"
    )
    p.add_argument("db")
    p.add_argument("--coin")
    p.add_argument("--start-seq", type=int, default=1)
    p.add_argument("--end-seq", type=int)
    p.add_argument("--at-seq", type=int)
    p.add_argument("--rules")
    p.add_argument("--clock", choices=scanner.CLOCKS, default="auto")
    p.add_argument("--suppress-catchup", action="store_true")
    p.add_argument("--port", type=int, default=8766)
    p.set_defaults(run=run)
