#!/usr/bin/env python3
"""Cut a small, reproducible BTC fixture from the Oxford Hyperliquid L4 dataset.

Source: Albers, Cucuringu, Howison, Shestopaloff, "An Open Book: Level 4 Order
Book Data from the Hyperliquid Exchange", Zenodo record 18184441,
doi:10.5281/zenodo.18184441, CC BY 4.0.

The archives are tens of GB, so nothing is downloaded whole:

* Raw book diffs (`book_diffs_202512.tar`, an uncompressed tar of gzip
  members) are located by walking tar headers with HTTP range requests, then
  only the target member's byte range is streamed and gunzipped in memory.
* Order statuses (`btc_orders_202512.tar.xz`) are streamed through an xz
  decompressor and a tar header parser until the target member is reached, and
  the stream is closed as soon as the time window is covered.
* Trades (`trades_2025_12.tar`, an uncompressed tar of gzip members, one per
  hour, all coins) are located the same way as the book diffs, and the stream
  is closed at the first trade past the time window.

Only the output files are written to disk (a few MB). Requires Python 3.9+
and curl (curl handles proxies and TLS). No third-party packages.

Transformations applied (CC BY 4.0 requires indicating changes):

* Book diffs: only records for the chosen coin are kept, and the `user`
  field (an Ethereum address) is removed. All other fields keep their original
  string or integer values and key order.
* Order statuses: only the chosen coin's accepted-orders file is read, only
  records inside the time window are kept, and records whose status never
  touches the book (rejections) are dropped. Kept records are the original
  54-byte records, byte for byte.
* Trades: only records for the chosen coin from the start of the hour's
  trade file to the end of the time window are kept.
  Every field that identifies a trader is removed: `user` (an Ethereum
  address), `start_pos` and `cloid` from both `side_info` entries, and the
  transaction `hash`. `trade_dir_override` is removed as unused. The kept
  fields (`coin`, `side`, `time`, `px`, `sz`, and `oid` and `twap_id` of both
  sides) keep their original values and key order.
"""

import argparse
import calendar
import gzip
import hashlib
import json
import lzma
import os
import shutil
import struct
import subprocess
import sys
import re
import zlib
from contextlib import contextmanager
from pathlib import Path

RECORD = struct.Struct("<QIBBBIIQIiBBBBBBBII")  # SCHEMA.md section 1
assert RECORD.size == 54
BASE = "https://zenodo.org/api/records/18184441/files/"
DIFFS_TAR = BASE + "book_diffs_202512.tar/content"
# Trade fields kept in the fixture; everything else identifies a trader.
TRADE_KEYS = ("coin", "side", "time", "px", "sz")
SIDE_INFO_KEYS = ("oid", "twap_id")
# statusId values that never change the visible book (SCHEMA.md, statuses.csv).
REJECTED = {0, 3, 6, 8, 15, 17}
MAX_DISK_WRITE = 2 * 1024**3
TIME = re.compile(rb'"time":"([^"]+)"')
USER = re.compile(rb'\{"user":"0x[0-9a-fA-F]*",')
# gzip level of the extracts: 9 for the committed fixture, 1 with --fast.
GZ_LEVEL = 9
CHUNK = 1 << 16
# The last kept order must open this close to the cutoff (see main).
LATE_CUT_NS = 10 * 10**9
# How far past the cutoff trades are read to see which orders trade next.
LOOKAHEAD_NS = 30 * 10**9


# Set by --mirror: a directory written by scripts/mirror_oxford.py. Members
# are then read from it instead of from Zenodo; the bytes are the same.
MIRROR = None


class GzipDecoder:
    """Decode concatenated gzip members across arbitrary read boundaries."""

    def __init__(self, size=None):
        self.remaining = size
        self.decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)

    def decompress(self, chunk):
        if self.remaining is not None:
            self.remaining -= len(chunk)
            if self.remaining < 0:
                sys.exit("compressed data exceeds tar member size")
        parts = []
        while chunk:
            if self.decoder.eof:
                # gzip permits zero padding after a member.
                chunk = chunk.lstrip(b"\0")
                if not chunk:
                    break
                self.decoder = zlib.decompressobj(16 + zlib.MAX_WBITS)
            parts.append(self.decoder.decompress(chunk))
            chunk = self.decoder.unused_data
        # A window can finish before the caller asks for another chunk.
        # Only require the trailer if the whole tar entry was consumed.
        if self.remaining == 0 and not self.eof:
            sys.exit("gzip member is truncated")
        return b"".join(parts)

    @property
    def eof(self):
        return self.decoder.eof


def curl(url, byte_range=None):
    cmd = ["curl", "-sSfL", "--retry", "3"]
    if byte_range:
        cmd += ["-r", f"{byte_range[0]}-{byte_range[1]}"]
    return subprocess.Popen(cmd + [url], stdout=subprocess.PIPE)


def read_range(url, start, end):
    p = curl(url, (start, end))
    data = p.stdout.read()
    p.wait()
    if len(data) != end - start + 1:
        sys.exit(f"short range read at {start}: got {len(data)} bytes")
    return data


def tar_header(h):
    name = h[:100].rstrip(b"\0").decode()
    size = int(h[124:136].rstrip(b"\0 ") or b"0", 8)
    return name, size


def find_tar_member(url, member, max_hops=800):
    """Walk an uncompressed remote tar with 512-byte range reads."""
    off = 0
    for _ in range(max_hops):
        name, size = tar_header(read_range(url, off, off + 511))
        if not name:
            break
        if name == member:
            return off + 512, size
        off += 512 + (size + 511) // 512 * 512
    sys.exit(f"member {member} not found in {url}")


@contextmanager
def transfer(url, byte_range=None):
    """A cutoff or a decode error can leave curl blocked on its pipe."""
    p = curl(url) if byte_range is None else curl(url, byte_range)
    try:
        with p.stdout as source:
            yield source
    finally:
        p.kill()
        p.wait()


@contextmanager
def member_stream(url, folder, member):
    if MIRROR:
        with (MIRROR / folder / member).open("rb") as source:
            yield source, None, os.fstat(source.fileno()).st_size
    else:
        start, size = find_tar_member(url, member)
        with transfer(url, (start, start + size - 1)) as source:
            yield source, start, size


def stream_statuses(coin, date, hour, seconds):
    """Return (window records, first ts, cutoff ts, open-oid -> ts)."""
    url = BASE + f"{coin.lower()}_orders_202512.tar.xz/content"
    member = f"{date}/{coin.lower()}_{hour:02d}.data.gz"
    if MIRROR:
        path = MIRROR / "orders" / member
        with path.open("rb") as fh:
            return statuses_from(fh, seconds, os.fstat(fh.fileno()).st_size)
    with transfer(url) as source:
        return read_status_tar(xz_blocks(source), member, seconds)


def xz_blocks(source):
    """Drain buffered output and continue through padded XZ stream boundaries."""
    decoder = lzma.LZMADecompressor()
    padding = 0
    while True:
        chunk = source.read(CHUNK)
        if not chunk:
            if not decoder.eof or padding % 4:
                sys.exit("truncated status xz stream")
            return
        while chunk:
            if decoder.eof:
                rest = chunk.lstrip(b"\0")
                padding += len(chunk) - len(rest)
                if not rest:
                    break
                if padding % 4:
                    sys.exit("invalid status xz padding")
                padding = 0
                chunk = rest
                decoder = lzma.LZMADecompressor()
            while True:
                block = decoder.decompress(chunk, max_length=CHUNK)
                if block:
                    yield block
                if decoder.eof or decoder.needs_input:
                    break
                chunk = b""
            chunk = decoder.unused_data


def read_status_tar(blocks, member, seconds):
    tarbuf = b""
    gz = None
    remaining = 0
    rec = b""
    kept, opens = [], {}
    t_first = cutoff = None
    prev_ts = 0
    done = False
    while not done:
        chunk = next(blocks, None)
        if not chunk:
            sys.exit("status stream ended before the window was covered")
        tarbuf += chunk
        while not done:
            if gz is None:
                if len(tarbuf) < 512:
                    break
                name, size = tar_header(tarbuf[:512])
                tarbuf = tarbuf[512:]
                if name == member:
                    gz = GzipDecoder(size)
                    remaining = size
                else:
                    skip = (size + 511) // 512 * 512
                    # Skip a whole member without keeping it in memory.
                    while len(tarbuf) < skip:
                        skip -= len(tarbuf)
                        tarbuf = b""
                        tarbuf = next(blocks, None)
                        if not tarbuf:
                            sys.exit(f"member {member} not found")
                    tarbuf = tarbuf[skip:]
                    continue
            take = tarbuf[:remaining]
            tarbuf = tarbuf[len(take):]
            remaining -= len(take)
            rec += gz.decompress(take)
            n = len(rec) // RECORD.size
            for i in range(n):
                raw = rec[i * RECORD.size:(i + 1) * RECORD.size]
                f = RECORD.unpack(raw)
                ts, status, oid = f[0], f[3], f[7]
                if ts < prev_ts:
                    sys.exit("order statuses are not sorted by ts; window cut would be wrong")
                prev_ts = ts
                if t_first is None:
                    t_first = ts
                    cutoff = ts + int(seconds * 1e9)
                if ts >= cutoff:
                    done = True
                    break
                if status == 1:
                    opens[oid] = ts
                if status not in REJECTED:
                    kept.append(raw)
            rec = rec[n * RECORD.size:]
            if remaining == 0 and not done:
                if not gz.eof:
                    sys.exit(f"{member}: gzip member is truncated")
                sys.exit("member ended before the window was covered")
            if not take:
                break
    return kept, t_first, cutoff, opens


def statuses_from(fh, seconds, size=None):
    """The window of a local status member: same rules as the stream."""
    gz = GzipDecoder(size)
    rec = b""
    kept, opens = [], {}
    t_first = cutoff = None
    prev_ts = 0
    while True:
        chunk = fh.read(CHUNK)
        if not chunk:
            if not gz.eof:
                sys.exit("statuses: gzip member is truncated")
            sys.exit("member ended before the window was covered")
        rec += gz.decompress(chunk)
        n = len(rec) // RECORD.size
        for i in range(n):
            raw = rec[i * RECORD.size:(i + 1) * RECORD.size]
            f = RECORD.unpack(raw)
            ts, status, oid = f[0], f[3], f[7]
            if ts < prev_ts:
                sys.exit("order statuses are not sorted by ts; window cut would be wrong")
            prev_ts = ts
            if t_first is None:
                t_first = ts
                cutoff = ts + int(seconds * 1e9)
            if ts >= cutoff:
                fh.close()
                return kept, t_first, cutoff, opens
            if status == 1:
                opens[oid] = ts
            if status not in REJECTED:
                kept.append(raw)
        rec = rec[n * RECORD.size:]


def maker_oid(trade):
    """The resting order of a trade: `side` is the aggressor's side, and
    `side_info` lists the buyer, then the seller."""
    return trade["side_info"][1 if trade["side"] == "B" else 0]["oid"]


def window_sets(statuses, trades, late_makers):
    """What the window holds, for finding where the diffs leave it.

    Returns the oids with an open or triggered status, the oids with a
    terminal status, the number of trades each oid rests in (the trades that
    show as `update` diffs), and the resting oids of trades just past the
    window.
    """
    entries, terminal, fills = set(), set(), {}
    for raw in statuses:
        f = RECORD.unpack(raw)
        status, sz, oid = f[3], f[6], f[7]
        if status in (1, 9):
            # A conditional open (isTrigger) has not joined the book yet.
            if status == 9 or not f[11]:
                entries.add(oid)
        elif status != 5 or sz & ((1 << 29) - 1) == 0:  # a partial fill is not the end
            terminal.add(oid)
    for line in trades:
        oid = maker_oid(json.loads(line))
        fills[oid] = fills.get(oid, 0) + 1
    return entries, terminal, fills, late_makers


def other_coin(line, want):
    # A compact time alone says nothing about the coin. Fall back to JSON
    # for escapes, noncompact keys or ambiguous (e.g. nested) coin fields.
    return (
        want not in line
        and b'"coin":"' in line
        and b'\\' not in line
        and line.count(b'"coin"') == 1
    )


def stream_diffs(coin, date, hour, max_open_oid, window):
    """Keep coin diffs up to the first one that happened past the window.

    Diffs carry no time, and they are in execution order. A `new` with no
    open or triggered status in the window, or a `remove` with no terminal
    status in it, happened past the window: the stream stops there. An
    `update` beyond the order's resting trades in the window is either a
    fill just past the window or a reduce-only resize, which has no trade.
    It is only taken as past the window when nothing dated inside the window
    follows it before the stop: then the cut moves back to it. Returns why
    the stream stopped.
    """
    with member_stream(DIFFS_TAR, "book_diffs", f"{date}/ex{hour}.gz") as (source, start, size):
        return read_diffs(source, start, size, coin, max_open_oid, window)


def read_diffs(source, start, size, coin, max_open_oid, window):
    entries, terminal, fills, late = window
    gz = GzipDecoder(size)
    buf = b""
    items = []  # (line kept, kind, oid) of the coin, in stream order
    want = b'"coin":"' + coin.encode() + b'"'
    updates = {}
    candidate = None  # first unmatched update since the last dated diff
    stop = None
    while stop is None:
        chunk = source.read(CHUNK)
        if not chunk and not gz.eof:
            sys.exit("diffs: gzip member is truncated")
        if not chunk:
            if not buf:
                sys.exit("diff stream ended before the window was covered")
            buf += b"\n"  # Process the unterminated final JSON record once.
        else:
            buf += gz.decompress(chunk)
        *lines, buf = buf.split(b"\n")
        for line in lines:
            if other_coin(line, want):
                continue
            r = json.loads(line)
            if r["coin"] != coin:
                continue
            d = r["raw_book_diff"]
            kind = d if isinstance(d, str) else next(iter(d))
            oid = r["oid"]
            if kind == "new" and (oid > max_open_oid or oid not in entries):
                stop = "new"
            elif kind == "remove" and oid not in terminal:
                stop = "remove"
            if stop:
                break
            dated = kind != "update"
            if kind == "update":
                updates[oid] = updates.get(oid, 0) + 1
                dated = updates[oid] <= fills.get(oid, 0)
                if not dated and oid in late and candidate is None:
                    candidate = len(items)
            if dated:
                candidate = None
            # Dropping the leading "user" field from the compact line gives
            # the bytes json.dumps would; anything else goes the long way.
            m = USER.match(line)
            if m and list(r)[0] == "user":
                kept = b"{" + line[m.end():]
            else:
                del r["user"]
                kept = json.dumps(r, separators=(",", ":")).encode()
            items.append((kept, kind, oid))
    if candidate is not None:
        items = items[:candidate]
        stop = "update"
    stats = {"new": 0, "remove": 0, "update": 0, "non_monotone_new_oids": 0}
    seen_new, preexisting = set(), set()
    max_new = last_new = 0
    for _, kind, oid in items:
        if kind == "new":
            if oid <= max_new:
                stats["non_monotone_new_oids"] += 1
            max_new = max(max_new, oid)
            last_new = oid
            seen_new.add(oid)
        elif oid not in seen_new:
            preexisting.add(oid)
        stats[kind] += 1
    out = [kept for kept, _, _ in items]
    stats["oids_touched_before_new"] = len(preexisting)
    stats["last_new_oid"] = last_new
    return out, stats, stop, (start, size)


def time_ns(iso):
    """Nanoseconds since the epoch of `2025-12-01T00:00:00.123456789` (UTC)."""
    whole, _, frac = iso.partition(".")
    date, clock = whole.split("T")
    y, mo, d = (int(x) for x in date.split("-"))
    h, mi, sec = (int(x) for x in clock.split(":"))
    secs = calendar.timegm((y, mo, d, h, mi, sec))
    return secs * 1_000_000_000 + int(frac.ljust(9, "0")[:9] or 0)


def stream_trades(coin, date, hour, t_first, cutoff):
    """Keep the member's coin trades before the cutoff, without trader fields.

    Trades before `t_first` are kept: an hour can open with a block that has
    a fill but no status (a TWAP slice taking part of a resting order), and
    its diff is in the hour's diff file.

    Also returns the resting oids of the coin's trades in the LOOKAHEAD_NS
    after the cutoff, which tell a fill past the window from one inside it.
    """
    url = BASE + f"trades_{date[:4]}_{date[4:6]}.tar/content"
    with member_stream(url, "trades", f"{date}/{hour}.gz") as (source, start, size):
        return read_trades(source, start, size, coin, cutoff)


def read_trades(source, start, size, coin, cutoff):
    gz = GzipDecoder(size)
    buf = b""
    out = []
    twap = 0
    want = b'"coin":"' + coin.encode() + b'"'
    prev = 0
    late = set()
    done = False
    while not done:
        chunk = source.read(CHUNK)
        if not chunk and not gz.eof:
            sys.exit("trades: gzip member is truncated")
        if not chunk and gz.remaining:
            # One complete gzip stream can be only a prefix of the hour.
            sys.exit(f"trades: short read, missing {gz.remaining} bytes")
        if not chunk:
            if not buf:
                break  # the member ended inside the window or the lookahead
            buf += b"\n"  # Process the unterminated final JSON record once.
        else:
            buf += gz.decompress(chunk)
        *lines, buf = buf.split(b"\n")
        for line in lines:
            # Other coins only matter for their time (the sort check and
            # the cutoff): read it without parsing the line.
            m = TIME.search(line) if other_coin(line, want) else None
            # A nested timestamp may precede the actual trade time.
            if m and line.count(b'"time"') == 1:
                t = time_ns(m.group(1).decode())
                if t < prev:
                    sys.exit("trades are not sorted by time; window cut would be wrong")
                prev = t
                if t >= cutoff + LOOKAHEAD_NS:
                    done = True
                    break
                continue
            r = json.loads(line)
            t = time_ns(r["time"])
            if t < prev:
                sys.exit("trades are not sorted by time; window cut would be wrong")
            prev = t
            if t >= cutoff + LOOKAHEAD_NS:
                done = True
                break
            if t >= cutoff:
                if r["coin"] == coin:
                    late.add(maker_oid(r))
                continue
            if r["coin"] != coin:
                continue
            kept = {k: r[k] for k in TRADE_KEYS}
            kept["side_info"] = [{k: s[k] for k in SIDE_INFO_KEYS} for s in r["side_info"]]
            twap += any(s["twap_id"] is not None for s in r["side_info"])
            out.append(json.dumps(kept, separators=(",", ":")).encode())
    return out, twap, late, (start, size)


def write_gz(path, data):
    # mtime=0 and no filename make the bytes deterministic.
    with open(path, "wb") as fh:
        with gzip.GzipFile(filename="", mode="wb", fileobj=fh, mtime=0, compresslevel=GZ_LEVEL) as g:
            g.write(data)
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--coin", default="BTC")
    ap.add_argument("--date", default="20251201")
    ap.add_argument("--hour", type=int, default=0)
    ap.add_argument("--seconds", type=float, default=120.0)
    ap.add_argument("--out", type=Path, default=Path("tests/fixtures/oxford"))
    ap.add_argument("--mirror", type=Path, help="read members from a scripts/mirror_oxford.py directory")
    ap.add_argument("--fast", action="store_true", help="gzip level 1 (same content, other bytes)")
    a = ap.parse_args()
    global MIRROR, GZ_LEVEL
    MIRROR = a.mirror
    if a.fast:
        GZ_LEVEL = 1

    a.out.mkdir(parents=True, exist_ok=True)
    free = shutil.disk_usage(a.out).free
    if free < MAX_DISK_WRITE:
        sys.exit(f"only {free} bytes free; refusing to run")

    statuses, t_first, cutoff, opens = stream_statuses(a.coin, a.date, a.hour, a.seconds)
    if not opens:
        sys.exit("no open statuses in window")
    max_open_oid = max(opens)
    trades, twap, late, (t_off, t_size) = stream_trades(a.coin, a.date, a.hour, t_first, cutoff)
    window = window_sets(statuses, trades, late)
    diffs, stats, stop, (d_off, d_size) = stream_diffs(a.coin, a.date, a.hour, max_open_oid, window)
    # A diff with no status or trade in the window means the window ended
    # there. If that happens long before the cutoff, data is missing
    # instead, and the extract would be silently short: refuse it.
    # A triggered order joins with its older oid at status 9, even
    # when the original open predates the window.
    last_open = next((f[0] for f in map(RECORD.unpack, reversed(statuses))
                      if f[7] == stats["last_new_oid"] and f[3] in (1, 9)), 0)
    if cutoff - last_open > LATE_CUT_NS:
        sys.exit(f"diffs stop at a {stop} {(cutoff - last_open) / 1e9:.1f} s before the cutoff; "
                 f"last new oid {stats['last_new_oid']}")

    preexisting = range(stats["oids_touched_before_new"])  # counted while streaming

    stem = f"{a.coin.lower()}_{a.date}_{a.hour:02d}"
    diff_path = a.out / f"{stem}_book_diffs.jsonl.gz"
    stat_path = a.out / f"{stem}_order_statuses.bin.gz"
    trade_path = a.out / f"{stem}_trades.jsonl.gz"
    diff_sha = write_gz(diff_path, b"\n".join(diffs) + b"\n")
    stat_sha = write_gz(stat_path, b"".join(statuses))
    trade_sha = write_gz(trade_path, b"".join(t + b"\n" for t in trades))

    manifest = {
        "source": {"doi": "10.5281/zenodo.18184441", "record": 18184441, "license": "CC-BY-4.0"},
        "coin": a.coin,
        "date": a.date,
        "hour": a.hour,
        "window_seconds": a.seconds,
        "status_ts_first_ns": t_first,
        "status_ts_cutoff_ns": cutoff,
        "max_open_oid_in_window": max_open_oid,
        "book_diffs": {
            "file": diff_path.name,
            "sha256": diff_sha,
            "records": len(diffs),
            "by_kind": {k: stats[k] for k in ("new", "remove", "update")},
            "non_monotone_new_oids": stats["non_monotone_new_oids"],
            "stopped_at": stop,
            "oids_touched_before_new": len(preexisting),
            "source_member": f"{a.date}/ex{a.hour}.gz",
            "source_tar_offset": d_off,
            "source_member_bytes": d_size,
        },
        "order_statuses": {
            "file": stat_path.name,
            "sha256": stat_sha,
            "records": len(statuses),
            "record_bytes": RECORD.size,
            "dropped_status_ids": sorted(REJECTED),
            "source_member": f"{a.date}/{a.coin.lower()}_{a.hour:02d}.data.gz",
        },
        "trades": {
            "file": trade_path.name,
            "sha256": trade_sha,
            "records": len(trades),
            "records_with_twap_id": twap,
            "removed_fields": ["hash", "trade_dir_override", "side_info.user",
                               "side_info.start_pos", "side_info.cloid"],
            "source_member": f"{a.date}/{a.hour}.gz",
            "source_tar_offset": t_off,
            "source_member_bytes": t_size,
        },
    }
    (a.out / f"{stem}_manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    print(json.dumps(manifest, indent=2))


if __name__ == "__main__":
    main()
