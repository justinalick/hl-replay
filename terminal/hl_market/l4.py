"""Rust-backed L4 feeds. Keep order details out of the polling response."""

import json
import os
import time
import zlib
from contextlib import closing, contextmanager
from datetime import datetime
from decimal import Context, Decimal, MAX_PREC
from itertools import islice
from pathlib import Path

from .store import open_db


def native():
    try:
        import hyperghost
    except ImportError as exc:
        raise ValueError(
            "install the native reader with pip install ./python ./terminal"
        ) from exc
    return hyperghost


@contextmanager
def destination(path, source):
    # A separate tape keeps capture and historical clocks apart.
    path = Path(path)
    path.touch(exist_ok=False)
    identity = path.stat()
    try:
        with closing(open_db(path, True)) as db:
            db.execute(
                "CREATE TABLE orders(seq INTEGER PRIMARY KEY, payload TEXT NOT NULL)"
            )
            with db:
                db.execute("INSERT INTO metadata VALUES('source',?)", (source,))
            yield db
    except BaseException:
        # Failed one-shot imports must be retryable. Keep any live capture.
        if (
            source in ("node", "oxford")
            and path.exists()
            and os.path.samestat(identity, path.stat())
        ):
            path.unlink()
        raise


def encode(data):
    return json.dumps(data, allow_nan=False, separators=(",", ":"))


# Keyframes bound seek cost. Deltas replace complete changed price queues so
# priority insertions, removals and size-ahead values retain their exact order.
KEYFRAME = 128


class Queues:
    def __init__(self):
        self.previous = {}
        self.raw = {}

    def reset(self):
        self.previous.clear()
        self.raw.clear()

    def prepare(self, coin, frame):
        # Compare complete ordered queues. Equal totals and counts can hide
        # replacements, priority changes and offsetting size changes.
        book, raw = group(frame)
        old = self.raw.get(coin, {})
        levels = {}
        for key, queue in raw.items():
            prior = old.get(key)
            levels[key] = prior[1] if prior and prior[0] == queue else describe(queue)
        self.raw[coin] = {key: (queue, levels[key]) for key, queue in raw.items()}
        return book, levels

    def pack(self, coin, seq, orders):
        levels = {}
        for order in orders:
            key = (order["side"], order["px"])
            levels.setdefault(key, []).append(order)
        return self.pack_levels(coin, seq, levels)

    def pack_levels(self, coin, seq, levels):
        old, parent, distance = self.previous.get(coin, ({}, None, 0))
        if distance >= KEYFRAME:
            old, parent, distance = {}, None, 0
        changed = [rows for key, rows in levels.items() if old.get(key) != rows]
        patch = [parent, list(levels), changed]
        self.previous[coin] = (levels, seq, distance + 1)
        return zlib.compress(encode(patch).encode(), 1)


class QueueReader:
    """One tape, one previous close. Consumers treat returned rows as read-only."""

    def __init__(self, db, *, _pinned=False):
        self.db = db
        self.previous = None
        # Only for a reader owned by one synchronous, read-only walk.
        # Its entire lifetime is inside the same transaction.
        self._pinned = _pinned

    def read(self, seq):
        # A writer may have pruned a parent or the same connection may have
        # edited the tape. Never use a cached prefix across such changes.
        # Neither counter changes on ROLLBACK or ROLLBACK TO. A reusable
        # reader must not cache a potentially uncommitted parent.
        cacheable = self._pinned or not self.db.in_transaction
        if not cacheable:
            self.previous = None
        version = (
            self.db.total_changes,
            self.db.execute("PRAGMA data_version").fetchone()[0],
        )
        target = seq
        patches = []
        levels = {}
        depth = 0
        for _ in range(KEYFRAME):
            row = self.db.execute(
                "SELECT payload FROM orders WHERE seq=?", (seq,)
            ).fetchone()
            if not row:
                raise ValueError("unknown or incomplete order snapshot")
            if isinstance(row[0], str):
                # Legacy rows are standalone, never delta parents. Returning
                # one here would silently discard every newer queue change.
                if patches:
                    raise ValueError("invalid queue ancestry")
                self.previous = None
                return json.loads(row[0])
            try:
                parent, keys, changed = json.loads(zlib.decompress(row[0]))
            except (zlib.error, ValueError, TypeError) as exc:
                raise ValueError("corrupt queue snapshot") from exc
            patches.append((keys, changed))
            if parent is None:
                break
            if type(parent) is not int or parent < 1 or parent >= seq:
                raise ValueError("invalid queue ancestry")
            if self.previous and self.previous[:2] == (version, parent):
                depth, prior = self.previous[2:]
                if depth + len(patches) > KEYFRAME:
                    raise ValueError("missing queue keyframe")
                levels = prior.copy()
                break
            seq = parent
        else:
            raise ValueError("missing queue keyframe")
        try:
            for keys, changed in reversed(patches):
                for rows in changed:
                    levels[(rows[0]["side"], rows[0]["px"])] = rows
                levels = {tuple(key): levels[tuple(key)] for key in keys}
                if len(levels) != len(keys):
                    raise ValueError("duplicate queue level")
        except (IndexError, KeyError, TypeError) as exc:
            raise ValueError("incomplete queue snapshot") from exc
        if cacheable:
            self.previous = version, target, depth + len(patches), levels
        return [order for rows in levels.values() for order in rows]


def unpack(db, seq):
    return QueueReader(db).read(seq)


def write(db, coin, kind, t, exchange, data, orders=None, queues=None, *, levels=None):
    cursor = db.execute(
        "INSERT INTO events(coin,kind,recv,exchange_ms,payload,trade_key) VALUES(?,?,?,?,?,?)",
        (coin, kind, t, exchange, encode(data), data.get("tid")),
    )
    if levels is not None:
        payload = queues.pack_levels(coin, cursor.lastrowid, levels)
    elif orders is not None:
        payload = (
            queues.pack(coin, cursor.lastrowid, orders) if queues else encode(orders)
        )
    else:
        return
    db.execute("INSERT INTO orders VALUES(?,?)", (cursor.lastrowid, payload))


def details(tape, q):
    seq = int(q["seq"][0])
    if not getattr(tape, "start", 1) <= seq <= getattr(tape, "end", 2**63 - 1):
        raise ValueError("outside tape")
    with closing(open_db(tape.path)) as db:
        if not db.execute(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='orders'"
        ).fetchone():
            raise ValueError("no L4 data")
        return unpack(db, seq)


def levels(block, side, depth):
    return [
        [block[f"{side}_px_{i}"], block[f"{side}_sz_{i}"]]
        for i in range(depth)
        if block[f"{side}_px_{i}"] is not None
    ]


def archive(db, session, coin, source, depth):
    if not hasattr(session, "event_chunks"):
        raise ValueError(
            "this hyperghost has no bounded L4 import; from the repository: "
            "pip install ./python"
        )
    events = (
        event
        for frame in session.event_chunks()
        for event in frame.iter_rows(named=True)
    )
    previous = -1
    exact = Context(prec=MAX_PREC)
    report = session.report
    count = 0
    with db:
        db.execute("INSERT INTO metadata VALUES('report',?)", (encode(report),))
        for frame in session.blocks(depth=depth, chunk_blocks=1000):
            for b in frame.iter_rows(named=True):
                ns = b["ts_ns"]
                t = ns // 1_000_000
                n = sum(b["n_" + key] for key in ("lead", "maker", "cancel", "taker"))
                rows = list(islice(events, n))
                if (
                    not rows
                    or len(rows) != n
                    or ns < previous
                    or any(
                        e["ts_ns"] != ns or e["height"] != rows[0]["height"]
                        for e in rows
                    )
                ):
                    raise ValueError("L4 events and block boundaries disagree")
                previous = ns
                count += 1
                tag = {
                    "source": source,
                    "block": rows[0]["height"],
                    "index": b["block"],
                    "ns": str(ns),
                }
                for e in rows:
                    e["oid"] = str(e["oid"])
                    e["ts_ns"] = str(ns)
                    if e["kind"] == "fill":
                        qty = exact.subtract(
                            Decimal(str(e["size_before"])), Decimal(str(e["size_after"]))
                        )
                        if qty <= 0 or e["side"] not in ("ask", "bid"):
                            raise ValueError("invalid maker execution")
                        trade = {
                            **tag,
                            "side": "B" if e["side"] == "ask" else "A",
                            "sz": str(qty),
                            "px": e["px"],
                            "tid": str(e["seq"]),
                            "maker_oid": e["oid"],
                        }
                        write(db, coin, "trade", t, t, trade)
                data = {
                    **tag,
                    "bids": levels(b, "bid", depth),
                    "asks": levels(b, "ask", depth),
                    "resting": b["resting"],
                    "changes": n,
                    "verified_to": report.get("verified_to"),
                }
                write(db, coin, "book", t, t, data, rows)
        if not count or next(events, None) is not None:
            raise ValueError("empty or incomplete L4 replay")
    return count


def oxford_paths(args):
    explicit = (args.diffs, args.statuses, args.trades)
    if args.mirror or args.hour:
        if any(explicit) or not args.mirror or not args.hour:
            raise ValueError(
                "supply --mirror and --hour together without individual files"
            )
        when = datetime.strptime(args.hour, "%Y%m%d-%H")
        date = when.strftime("%Y%m%d")
        root = Path(args.mirror)
        return (
            root / "book_diffs" / date / f"ex{when.hour}.gz",
            root / "orders" / date / f"{args.coin.lower()}_{when.hour:02}.data.gz",
            root / "trades" / date / f"{when.hour}.gz",
        )
    if not all(explicit):
        raise ValueError(
            "supply --diffs, --statuses and --trades or --mirror and --hour"
        )
    return explicit


def import_tape(args):
    h = native()
    if args.command == "oxford":
        session = h.OxfordReplay(*oxford_paths(args), coin=args.coin)
    else:
        session = h.NodeReplay(
            diffs=args.diffs,
            fills=args.fills,
            checkpoints=args.checkpoints,
            coin=args.coin,
            sz_decimals=args.sz_decimals,
            statuses=args.statuses,
        )
    with destination(args.db, args.command) as db:
        blocks = archive(db, session, args.coin, args.command, args.depth)
    print(encode({"books": blocks, "native": session.report}))


def visible(frame):
    book = {"bids": [], "asks": []}
    selected = set()
    for side, px, sz, _ in frame["l2"]:
        book[side + "s"].append([px, sz])
        selected.add((side, px))
    return book, selected


def group(frame):
    book, selected = visible(frame)
    raw = {}
    for order in frame["l4"]:
        key = order[0], order[1]
        if key in selected:
            raw.setdefault(key, []).append(tuple(order))
    return book, raw


def describe(queue):
    exact = Context(prec=MAX_PREC)
    rows = []
    total = Decimal(0)
    for side, px, oid, sz in queue:
        rows.append(
            {"side": side, "px": px, "oid": str(oid), "sz": sz, "ahead": str(total)}
        )
        total = exact.add(total, Decimal(str(sz)))
    return rows


def snapshot(frame):
    book, selected = visible(frame)
    orders = []
    exact = Context(prec=MAX_PREC)
    ahead = {}
    for side, px, oid, sz in frame["l4"]:
        key = side, px
        if key in selected:
            total = ahead.get(key, Decimal(0))
            orders.append(
                {"side": side, "px": px, "oid": str(oid), "sz": sz, "ahead": str(total)}
            )
            ahead[key] = exact.add(total, Decimal(str(sz)))
    return book, orders


def follow(db, live, markets, depth, seconds=None):
    head = None
    published = None
    published_ns = None
    late = None
    state = None
    last = time.time_ns() // 1_000_000

    queues = Queues()
    integrity = {}

    def gap(reason, t):
        queues.reset()
        with db:
            for c in markets:
                write(
                    db,
                    c,
                    "gap",
                    t,
                    None,
                    {"source": "node-live", "reason": reason, "integrity": integrity},
                )

    gap("waiting for checkpoint", last)
    try:
        for u in live.block_updates(depth=depth, seconds=seconds):
            last = max(last, time.time_ns() // 1_000_000)
            integrity = u.get("integrity", {})
            health = u["health"]
            if not health["serving"]:
                reason = str(health.get("reason", "resyncing"))
                if reason != state:
                    gap(reason, last)
                head = None
                state = reason
                # Audit R5a: after a stop or a reseed the gap row already bounds
                # the session. Keeping an outlier's time would turn every later
                # block into a gap until block time caught up.
                published_ns = late = None
                continue
            if u["reset"]:
                if head is not None:
                    gap("node reseeded", last)
                head = None
                published_ns = late = None
            block = u["block"]
            if block is None or block == head:
                continue
            # Checkpoint recovery can reprocess previously published heights.
            # Keep the reset boundary and resume only at an unseen block.
            if published is not None and block <= published:
                if head is not None:
                    gap(f"height regressed from {head} to {block}", last)
                    head = None
                continue
            if head is not None and block != head + 1:
                gap(f"expected {head + 1}, received {block}", last)
                head = None
            ns = u.get("block_time_ns")
            # Audit R5b: as in Rust, only a positive time is a block time. A block
            # without one is written untimed and is neither late nor a high-water
            # mark.
            timed = isinstance(ns, int) and ns > 0
            # A block time before the last published block would let a decision
            # see a book stamped earlier than one already on the tape. Equal
            # times are valid. Record a gap and wait for a block that is not late.
            if timed and published_ns is not None and ns < published_ns:
                if block == late:
                    continue
                late = block
                gap(
                    f"block {block} time {ns} ns precedes published block "
                    f"{published} at {published_ns} ns",
                    last,
                )
                head = None
                continue
            exchange = ns // 1_000_000 if timed else None
            tag = {"source": "node-live", "block": block}
            if timed:
                tag["ns"] = str(ns)
            tag["verified_at"] = health["verified_at"]
            # Publish the entire cross-market block in a single WAL commit.
            with db:
                for coin in markets:
                    frame = u["markets"][coin]
                    book, levels = queues.prepare(coin, frame)
                    for fill in frame["executions"]:
                        trade = {
                            **tag,
                            "px": fill["px"],
                            "sz": fill["sz"],
                            "side": fill["side"],
                            "maker_oid": str(fill["maker_oid"]),
                            "tid": f"{block}:{fill['seq']}",
                        }
                        write(db, coin, "trade", last, exchange, trade)
                    book.update(
                        tag,
                        orders=sum(map(len, levels.values())),
                        executions=len(frame["executions"]),
                        integrity=integrity,
                    )
                    write(
                        db,
                        coin,
                        "book",
                        last,
                        exchange,
                        book,
                        queues=queues,
                        levels=levels,
                    )
            published = head = block
            if timed:
                published_ns = ns
            state = None
    finally:
        gap("node reader stopped", max(last, time.time_ns() // 1_000_000))


def run_live(args):
    h = native()
    markets = {}
    for item in args.markets:
        coin, decimals = item.rsplit("=", 1)
        if not coin or coin in markets or not 0 <= int(decimals) <= 6:
            raise ValueError("expected distinct COIN=szDecimals markets")
        markets[coin] = int(decimals)
    if not hasattr(h.Live, "block_updates"):
        raise ValueError(
            "this hyperghost has no block stream, which node-live needs; from the "
            "repository: pip install --force-reinstall --no-deps ./python"
        )
    live = h.Live(args.root, args.checkpoints, markets)
    with destination(args.db, "node-live") as db:
        follow(db, live, markets, args.depth)


def register(commands):
    for name, help_text in [
        ("node-live", "Tail a local node into a new tape"),
        ("node", "Import checkpoint-verified node archives"),
        ("oxford", "Import Oxford L4 data"),
    ]:
        p = commands.add_parser(name, help=help_text)
        p.add_argument("db")
        p.add_argument(
            "--depth", type=int, choices=range(1, 51), metavar="1..50", default=20
        )
        if name == "node-live":
            p.add_argument("--root", required=True)
            p.add_argument("--checkpoints", required=True)
            p.add_argument(
                "--markets", nargs="+", required=True, metavar="COIN=DECIMALS"
            )
            p.set_defaults(run=run_live)
            continue
        p.set_defaults(run=import_tape)
        p.add_argument("--coin", required=True)
        if name == "node":
            p.add_argument("--sz-decimals", type=int, choices=range(7), required=True)
            for flag in ("diffs", "fills", "checkpoints", "statuses"):
                p.add_argument("--" + flag, nargs="+", required=flag != "statuses")
        else:
            p.add_argument("--mirror")
            p.add_argument("--hour", metavar="YYYYMMDD-HH")
            for flag in ("diffs", "statuses", "trades"):
                p.add_argument("--" + flag)
