#!/usr/bin/env python3
"""Per-block manifest of recorded node files: the reference in plain Python.

Writes one line per block saying what a reader saw in each stream and which
book it had after the block, and compares two such files down to the first
block where they differ. The format, with the exact bytes hashed, is in
docs/manifest.md. Standard library only; nothing here uses
hyperghost, so it can serve as a second reader. `hyperghost manifest` writes the
same file without holding the events in memory.

A manifest is NOT anonymous: the digest of a small block can be tested
against guessed contents. Don't share one made from data you keep private.

Usage:
    block_manifest.py write --coin SOL --diffs FILE [--fills FILE]
        [--statuses FILE] [--checkpoint HEIGHT=FILE ...]
        [--from BLOCK] [--to BLOCK] --out manifest.jsonl
    block_manifest.py compare a.jsonl b.jsonl
    block_manifest.py show BLOCK <the same inputs as write>

Inputs are `--batch-by-block` JSON lines and `compute-l4-snapshots`
checkpoints, plain or .gz. A stream in several files takes its option once
for each file. `compare` exits 0 when nothing compared differs, 1 at a
difference, 2 when the files cannot be compared.
"""

import argparse
import calendar
import gzip
import hashlib
import json
import os
import re
import sys
import zlib
from decimal import Decimal

FORMAT = "l4 block manifest"
VERSION = 1
TAG = "hlbm1"
STREAMS = ("diffs", "fills", "statuses")
SUM_MOD = 1 << 128
# More blocks than this in one file is a damaged block number or a slip in
# `--to`, not a recording: over two weeks at 70 ms a block.
MAX_BLOCKS = 20_000_000
# What damaged input can raise where no check names the damage.
DAMAGED = (
    EOFError,
    zlib.error,
    LookupError,
    TypeError,
    ValueError,
    AttributeError,
    ArithmeticError,
    RecursionError,
    MemoryError,
)


class ManifestError(ValueError):
    """Input the manifest refuses."""


def need(ok, msg):
    if not ok:
        raise ManifestError(msg)


# --- the bytes that are hashed ---------------------------------------------


def dec(text):
    """A decimal in canonical form: "3675.0" is 3675, "0.70" is 0.7.

    A node prints a few large sizes with float noise ("1701208.8999999999").
    A double holds any 15 digits exactly, so a longer number is rounded to
    15 significant digits, halves up: 1701208.9.
    """
    need(
        isinstance(text, str) and re.fullmatch(r"[0-9]+(\.[0-9]+)?", text),
        f"not a plain decimal string: {text!r}",
    )
    whole, _, frac = text.partition(".")
    digits = (whole + frac).lstrip("0")
    if (extra := len(digits) - 15) > 0:
        units = (int(digits) + 5 * 10 ** (extra - 1)) // 10**extra * 10**extra
        text = str(units).zfill(len(frac) + 1)
        cut = len(text) - len(frac)
        whole, frac = text[:cut], text[cut:]
    whole, frac = whole.lstrip("0") or "0", frac.rstrip("0")
    return f"{whole}.{frac}" if frac else whole


def num(v):
    need(type(v) is int and v >= 0, f"not a whole number: {v!r}")
    return str(v)


def word(v):
    need(
        isinstance(v, str) and re.fullmatch(r"[!-~]+", v),
        f"not a word of printable ASCII: {v!r}",
    )
    return v


def side(v):
    need(v in ("B", "A"), f"side {v!r}")
    return v


def diff_line(e):
    body = e["raw_book_diff"]
    head = f"{num(e['oid'])} {side(e['side'])} {dec(e['px'])}"
    if body == "remove":
        return f"remove {head}\n"
    need(isinstance(body, dict) and len(body) == 1, f"unknown diff {body!r}")
    if "new" in body:
        new = body["new"]
        before = new.get("insertBefore")
        return f"new {head} {dec(new['sz'])} {'-' if before is None else num(before)}\n"
    need("update" in body, f"unknown diff {body!r}")
    up = body["update"]
    return f"update {head} {dec(up['origSz'])} {dec(up['newSz'])}\n"


def fill_line(e):
    f = e[1]
    need(type(f["crossed"]) is bool, f"crossed {f['crossed']!r}")
    role = "taker" if f["crossed"] else "maker"
    return (
        f"fill {num(f['oid'])} {side(f['side'])} {dec(f['px'])} {dec(f['sz'])} "
        f"{role} {num(f['tid'])}\n"
    )


def status_line(e):
    s = e[1] if isinstance(e, list) else e
    o = s["order"]
    tif = o.get("tif")
    reduce_only = o.get("reduceOnly", False)
    need(type(reduce_only) is bool, f"reduceOnly {reduce_only!r}")
    return (
        f"status {num(o['oid'])} {side(o['side'])} {dec(o['limitPx'])} {dec(o['sz'])} "
        f"{word(s['status'])} {'-' if tif is None else word(tif)} "
        f"{'reduce' if reduce_only else '-'}\n"
    )


LINE = {"diffs": diff_line, "fills": fill_line, "statuses": status_line}


def coin_of(stream, e):
    if stream == "diffs":
        return e["coin"]
    if stream == "fills":
        return e[1]["coin"]
    return (e[1] if isinstance(e, list) else e)["order"]["coin"]


def digest(data):
    """The first 16 bytes of SHA-256, as 32 lowercase hex digits."""
    return hashlib.sha256(data).hexdigest()[:32]


def events_bytes(stream, coin, block, lines):
    return (f"{TAG} {stream} {coin} {block}\n" + "".join(lines)).encode("ascii")


def level_bytes(coin, sd, px, orders):
    rows = "".join(f"{oid} {sz}\n" for oid, sz in orders.items())
    return (f"{TAG} level {coin} {sd} {px}\n" + rows).encode("ascii")


# --- the book ---------------------------------------------------------------


class Book:
    """Queues by (side, price), and the sum of their digests."""

    def __init__(self, coin):
        self.coin = coin
        self.levels = {}  # (side, px) -> {oid: sz}, in queue order
        self.where = {}  # oid -> (side, px)
        self.hashes = {}
        self.sum = 0
        self.changed = set()

    def apply(self, line):
        kind, oid, sd, px, *rest = line.split()
        key = (sd, px)
        if kind == "new":
            sz, before = rest
            need(oid not in self.where, f"new for resting order {oid}")
            queue = self.levels.setdefault(key, {})
            if before == "-":
                queue[oid] = sz
            else:
                need(before in queue, f"insertBefore {before} is not at {sd} {px}")
                items = list(queue.items())
                at = next(i for i, (o, _) in enumerate(items) if o == before)
                items.insert(at, (oid, sz))
                self.levels[key] = dict(items)
            self.where[oid] = key
        else:
            need(self.where.get(oid) == key, f"{kind}: order {oid} is not at {sd} {px}")
            queue = self.levels[key]
            if kind == "update":
                need(
                    queue[oid] == rest[0],
                    f"order {oid} has {queue[oid]}, not {rest[0]}",
                )
                queue[oid] = rest[1]
            else:
                del queue[oid], self.where[oid]
                if not queue:
                    del self.levels[key]
        self.changed.add(key)

    def record(self):
        """`{"orders", "levels", "digest"}` now; rehashes only what changed."""
        for key in self.changed:
            old = self.hashes.pop(key, 0)
            new = 0
            if key in self.levels:
                new = int(digest(level_bytes(self.coin, *key, self.levels[key])), 16)
                self.hashes[key] = new
            self.sum = (self.sum - old + new) % SUM_MOD
        self.changed.clear()
        return {
            "orders": len(self.where),
            "levels": len(self.levels),
            "digest": f"{self.sum:032x}",
        }

    def text(self, keys=None):
        """The bytes behind the digest, best price first."""
        order = sorted(
            self.levels if keys is None else set(keys) & set(self.levels),
            key=lambda k: (k[0] == "A", Decimal(k[1]) * (1 if k[0] == "A" else -1)),
        )
        return "".join(
            level_bytes(self.coin, *k, self.levels[k]).decode("ascii") for k in order
        )


def read_checkpoint(path, coin):
    """A `compute-l4-snapshots` file: `[[coin, [bids, asks]], ...]`."""
    try:
        with opened(path) as fh:
            books = json.load(fh)
    except DAMAGED as err:
        raise ManifestError(f"{path}: not a readable checkpoint: {err!r}") from err
    found = [b for c, b in books if c == coin]
    need(len(found) == 1, f"{path}: {len(found)} books for {coin}")
    book = Book(coin)
    for want, orders in zip("BA", found[0]):
        for o in orders:
            if o.get("isTrigger"):
                continue  # not on the book until it triggers
            need(o["side"] == want, f"{path}: order {o['oid']} on the wrong side")
            book.apply(
                f"new {num(o['oid'])} {want} {dec(o['limitPx'])} {dec(o['sz'])} -\n"
            )
    return book


# --- reading ----------------------------------------------------------------


def opened(path):
    return gzip.open(path, "rb") if str(path).endswith(".gz") else open(path, "rb")


def time_ns(text):
    m = re.fullmatch(
        r"(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.(\d{1,9})Z?)?", text
    )
    need(m, f"block time {text!r}")
    secs = calendar.timegm(tuple(int(x) for x in m.groups()[:6]))
    return str(secs * 10**9 + int((m[7] or "").ljust(9, "0")))


def read_stream(paths, stream, coin):
    """`{block: (time_ns, [canonical line, ...])}` for every line in the files.

    `paths` is one file or a list of them: a node writes one file an hour.
    """
    out, raw = {}, {}
    for path in [paths] if isinstance(paths, (str, os.PathLike)) else paths:
        try:
            read_file(path, stream, coin, out, raw)
        except (EOFError, zlib.error, gzip.BadGzipFile) as err:
            raise ManifestError(f"{path}: damaged .gz: {err}") from err
    return out


def read_file(path, stream, coin, out, raw):
    """One file of a stream, into `out`. `raw` holds a hash of every block."""
    # The node may still be writing the last line of a plain file: with no
    # newline yet, a line that does not parse is skipped, the rule of
    # `hyperghost check`. A .gz or .zst file is finished before it is
    # compressed, so there such a line is damage.
    may_grow = not str(path).lower().endswith((".gz", ".zst"))
    with opened(path) as fh:
        for n, text in enumerate(fh, 1):
            if not text.strip():
                continue
            try:
                try:
                    line = json.loads(text)
                    block = int(num(line["block_number"]))
                    same = (line["block_time"], line["events"])
                except (LookupError, TypeError, ValueError):
                    if may_grow and not text.endswith(b"\n"):
                        break
                    raise
                if block in raw:
                    # A restarted node writes blocks again. An equal copy is
                    # the same block; two different copies are no answer.
                    need(
                        raw[block] == hashlib.sha256(repr(same).encode()).digest(),
                        f"two different copies of block {block}",
                    )
                    continue
                raw[block] = hashlib.sha256(repr(same).encode()).digest()
                events = [e for e in line["events"] if coin_of(stream, e) == coin]
                out[block] = (
                    time_ns(line["block_time"]),
                    [LINE[stream](e) for e in events],
                )
            except DAMAGED as err:
                raise ManifestError(f"{path} line {n}: {err!r}") from err


# --- writing ----------------------------------------------------------------


def build(coin, files, checkpoints, first=None, last=None, on_block=None):
    """The manifest as (header, block records).

    `files` maps a stream name to its path or list of paths, `checkpoints` a
    height to its path. A checkpoint seeds the book where there is none and
    must equal it where there is one.
    """
    word(coin)
    names = [s for s in STREAMS if files.get(s)]
    need(names, "no stream given")
    data = {s: read_stream(files[s], s, coin) for s in names}
    held = [b for s in names for b in data[s]]
    need(held, "the files hold no block")
    if first is None:
        first = min(checkpoints) + 1 if checkpoints else min(held)
    if last is None:
        last = max(held)
    need(first <= last, f"no block from {first} to {last}")
    need(
        last - first < MAX_BLOCKS,
        f"block {last + 1} is over {MAX_BLOCKS} blocks after the first, {first}: "
        "a wrong range or a damaged block number",
    )
    if not any(data[s][b][1] for s in names for b in data[s]):
        print(
            f"warning: no event for {coin} in any file: is the name right?",
            file=sys.stderr,
        )

    book, seeded, checked = None, [], []
    start = None
    if first - 1 in checkpoints:
        book = read_checkpoint(checkpoints[first - 1], coin)
        start = {"block": first - 1, **book.record()}
        seeded.append(first - 1)
    records = []
    for block in range(first, last + 1):
        here = {s: data[s].get(block) for s in names}
        times = {t for t, _ in filter(None, here.values())}
        need(len(times) <= 1, f"block {block}: the streams give different block times")
        rec = {"block": block, "time_ns": times.pop() if times else None}
        for s in names:
            if here[s] is None:
                rec[s] = None
            else:
                lines = here[s][1]
                rec[s] = {
                    "events": len(lines),
                    "digest": digest(events_bytes(s, coin, block, lines)),
                }
        touched = set()
        if here.get("diffs") is None:
            book = None  # unknown from here to the next checkpoint
        elif book is not None:
            try:
                for line in here["diffs"][1]:
                    book.apply(line)
            except ManifestError as err:
                raise ManifestError(f"block {block}: {err}") from err
            touched = set(book.changed)
        if block in checkpoints:
            truth = read_checkpoint(checkpoints[block], coin)
            if book is None:
                book = truth
                seeded.append(block)
            else:
                need(
                    book.text() == truth.text(),
                    f"the book after block {block} differs from its checkpoint",
                )
                checked.append(block)
        rec["book"] = None if book is None else book.record()
        records.append(rec)
        if on_block:
            on_block(block, here, book, touched)
    header = {
        "format": FORMAT,
        "version": VERSION,
        "coin": coin,
        "from": first,
        "to": last,
        "streams": names,
        "start": start,
        "seeded": seeded,
        "checked": checked,
    }
    return header, records


def to_bytes(header, records):
    """The file: compact JSON, keys in the order written, LF line ends."""
    return b"".join(
        json.dumps(x, separators=(",", ":"), ensure_ascii=True).encode() + b"\n"
        for x in [header, *records]
    )


def write_file(path, data):
    """Write whole or not at all."""
    tmp = f"{path}.{os.getpid()}.tmp"
    fh = open(tmp, "xb")  # fails if it is there: not ours, so it stays
    try:
        with fh:
            fh.write(gzip.compress(data, 9, mtime=0) if path.endswith(".gz") else data)
        os.replace(tmp, path)
    finally:
        if os.path.exists(tmp):
            os.unlink(tmp)


# --- comparing --------------------------------------------------------------


def load(path):
    """Read a manifest, refusing one that is cut short or malformed."""

    def unique_fields(pairs):
        obj = {}
        for key, value in pairs:
            need(key not in obj, f"{path}: duplicate manifest key {key!r}")
            obj[key] = value
        return obj

    try:
        with opened(path) as fh:
            header, *records = [json.loads(x, object_pairs_hook=unique_fields) for x in fh]
        need(header["format"] == FORMAT, f"{path}: not a block manifest")
        need(
            header["version"] == VERSION,
            f"{path}: version {header['version']}, not {VERSION}",
        )
        for key in ("coin", "from", "to", "streams", "start"):
            need(key in header, f"{path}: header: missing field `{key}`")
        first, last = header["from"], header["to"]
        # Counted, not listed: a damaged `to` can be any number.
        need(
            type(first) is int
            and type(last) is int
            and len(records) == last - first + 1
            and all(r["block"] == first + i for i, r in enumerate(records)),
            f"{path}: its lines are not blocks {first} to {last}, one each",
        )
        want = {"block", "time_ns", "book", *header["streams"]}
        need(all(set(r) == want for r in records), f"{path}: a line has other fields")
    except ManifestError:
        raise
    except (OSError, *DAMAGED) as err:
        raise ManifestError(f"{path}: not a readable manifest: {err!r}") from err
    return header, records


def block_differences(a, b, streams):
    """Which parts of one block differ: [(part, text)], cause before effect."""
    out = []
    for s in streams:
        if (a[s] is None) != (b[s] is None):
            out.append(("coverage", f"{s}: missing in {'A' if a[s] is None else 'B'}"))
    if None not in (a["time_ns"], b["time_ns"]) and a["time_ns"] != b["time_ns"]:
        out.append(("time", f"block time {a['time_ns']} in A, {b['time_ns']} in B"))
    for s in streams:
        if None in (a[s], b[s]) or a[s] == b[s]:
            continue
        x, y = a[s]["events"], b[s]["events"]
        what = (
            f"{x} events in A, {y} in B"
            if x != y
            else f"{x} events in both, contents or order differ"
        )
        out.append((s, f"{s}: {what}"))
    if None not in (a["book"], b["book"]) and a["book"] != b["book"]:
        x, y = a["book"], b["book"]
        out.append(
            (
                "book",
                f"book: {x['orders']} orders on {x['levels']} levels in A, "
                f"{y['orders']} on {y['levels']} in B"
                + (
                    "; sizes, prices or queue order differ"
                    if (x["orders"], x["levels"]) == (y["orders"], y["levels"])
                    else ""
                ),
            )
        )
    return out


def compare(a, b):
    """Compare two loaded manifests. Returns (differs, report text)."""
    (ha, ra), (hb, rb) = a, b
    need(ha["coin"] == hb["coin"], f"A is {ha['coin']}, B is {hb['coin']}")
    first, last = max(ha["from"], hb["from"]), min(ha["to"], hb["to"])
    need(first <= last, "the two files have no block in common")
    both = [s for s in ha["streams"] if s in hb["streams"]]
    out = [f"{ha['coin']}, blocks {first} to {last} ({last - first + 1} in both files)"]
    for name, h in (("A", ha), ("B", hb)):
        only = [s for s in h["streams"] if s not in both]
        if only:
            out.append(f"not compared: {', '.join(only)} (only in {name})")
        if (h["from"], h["to"]) != (first, last):
            out.append(
                f"not compared: the rest of {name}, which covers {h['from']} to {h['to']}"
            )
    differs = False
    sa, sb = ha["start"], hb["start"]
    if sa and sb and sa["block"] == sb["block"] and sa != sb:
        differs = True
        out.append(
            f"the starting books differ (after block {sa['block']}): fix that first"
        )
    ra, rb = ra[first - ha["from"] :], rb[first - hb["from"] :]
    firsts, books, holes = {}, 0, dict.fromkeys(both, 0)
    n_differ = 0
    known = bool(sa and sb and sa == sb)  # equal books just before this block
    for x, y in zip(ra, rb):
        known_before, known = known, None not in (x["book"], y["book"])
        books += known
        for s in both:
            holes[s] += x[s] is None and y[s] is None
        found = block_differences(x, y, both)
        n_differ += bool(found)
        for part, text in found:
            firsts.setdefault(part, (x["block"], text))
        if found and n_differ == 1:
            differs = True
            out.append(f"first difference: block {x['block']}")
            out += [f"  {text}" for _, text in found]
            if [p for p, _ in found] == ["book"]:
                if "diffs" not in both:
                    out.append(
                        "  the diffs were not compared, so the cause may be there"
                    )
                elif not known_before:
                    out.append(
                        "  same diffs, but no equal books just before it: they may have differed earlier"
                    )
                else:
                    out.append(
                        "  same diffs, different book: the two readers apply this block differently"
                    )
    if n_differ:
        out.append(f"{n_differ} blocks differ; first block for each part:")
        out += [
            f"  {p}: {b}"
            for p, (b, _) in sorted(firsts.items(), key=lambda kv: kv[1][0])
        ]
    for s, n in holes.items():
        if n:
            out.append(f"not compared: {s} of {n} blocks, missing in both files")
    total = last - first + 1
    if books < total:
        out.append(
            f"not compared: the book after {total - books} blocks, unknown in at least one file"
        )
    if not differs:
        out.append(
            f"no difference in what was compared: {', '.join(both) or 'no stream'}; the book after {books} blocks"
        )
    return differs, "\n".join(out)


# --- command line -----------------------------------------------------------


def show(block, coin, files, checkpoints, whole_book):
    """Print the bytes hashed for one block, to diff against another reader."""
    out = []

    def on_block(b, here, book, touched):
        if b != block:
            return
        for s, got in here.items():
            if got is None:
                out.append(f"# {s}: missing\n")
            else:
                out.append(f"# {s}: {len(got[1])} events\n")
                out.append(events_bytes(s, coin, b, got[1]).decode())
        if book is None:
            out.append("# book: unknown\n")
        else:
            out.append(
                f"# book: {'every level' if whole_book else 'levels this block changed'}\n"
            )
            out.append(book.text(None if whole_book else touched))

    # With no checkpoint before the block, the book is unknown before it, so
    # the block alone is enough: what `write` has for it when it starts there.
    first = None if any(h < block for h in checkpoints) else block
    build(coin, files, checkpoints, first, block, on_block)
    need(out, f"block {block} is before the first block")
    return "".join(out)


def main(argv=None):
    p = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    sub = p.add_subparsers(dest="cmd", required=True)
    w, s, c = (sub.add_parser(x) for x in ("write", "show", "compare"))
    s.add_argument("block", type=int)
    s.add_argument("--whole-book", action="store_true")
    for q in (w, s):
        q.add_argument("--coin", required=True)
        for stream in STREAMS:
            q.add_argument(f"--{stream}", action="append", default=[])
        q.add_argument(
            "--checkpoint", action="append", default=[], metavar="HEIGHT=FILE"
        )
    w.add_argument("--from", type=int, dest="first")
    w.add_argument("--to", type=int, dest="last")
    w.add_argument("--out", required=True)
    c.add_argument("a")
    c.add_argument("b")
    args = p.parse_args(argv)
    try:
        if args.cmd == "compare":
            differs, text = compare(load(args.a), load(args.b))
            print(text)
            return int(differs)
        files = {x: getattr(args, x) for x in STREAMS}
        cks = {}
        for item in args.checkpoint:
            height, _, path = item.partition("=")
            need(height.isdigit() and path, f"--checkpoint {item}: want HEIGHT=FILE")
            need(int(height) not in cks, f"two checkpoints for block {int(height)}")
            cks[int(height)] = path
        if args.cmd == "show":
            sys.stdout.write(show(args.block, args.coin, files, cks, args.whole_book))
            return 0
        # The names `hyperghost manifest write` refuses: its `compare` picks
        # the decoder by the name and could not read such a file back.
        need(
            not args.out.endswith((".zst", ".lz4"))
            and args.out.lower().endswith(".gz") == args.out.endswith(".gz"),
            f"{args.out}: a manifest is plain text or gzip: "
            "name it .jsonl or .jsonl.gz",
        )
        header, records = build(args.coin, files, cks, args.first, args.last)
        write_file(args.out, to_bytes(header, records))
        known = sum(r["book"] is not None for r in records)
        print(
            f"{args.out}: {len(records)} blocks, book known after {known}, "
            f"matched {len(header['checked'])} later checkpoints. Not anonymous: "
            "don't share it if the data is private."
        )
        return 0
    except (ManifestError, OSError) as err:
        print(f"error: {err}", file=sys.stderr)
        return 2
    except DAMAGED as err:
        # Exit code 1 means a difference, so damage must not end in a traceback.
        print(f"error: damaged input: {err!r}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
