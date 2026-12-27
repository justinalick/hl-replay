"""The fetcher behind :func:`hyperghost.data.fetch_july_2026`.

The dataset is one tar per coin of order statuses, one tar of book diffs and
one of trades. The tars are uncompressed and each hour is its own xz file
inside them, so an hour is three range reads once its place is known. A tar
has no index: ``july2026_index.json`` holds the size of every member (made by
``scripts/index_july_2026.py`` from the tar headers), from which the offsets
follow, and every fetch checks the header it finds against the index.

Standard library only.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import tempfile
import warnings
from datetime import datetime, timedelta, timezone
from functools import lru_cache
from pathlib import Path

RECORD = 24563234
DOI = "10.5281/zenodo.24563234"
BASE = f"https://zenodo.org/api/records/{RECORD}/files/"
COINS = ("BTC", "ETH", "SOL", "HYPE", "ZEC", "LIT", "WLD", "XRP", "NEAR", "PUMP")
FIRST_HOUR = datetime(2026, 7, 1, 0, tzinfo=timezone.utc)
LAST_HOUR = datetime(2026, 7, 31, 6, tzinfo=timezone.utc)
# The dataset's node wrote insertBefore from 2026-07-18 07:19:34 (block 1076892548).
PAID_PLACES_FROM = datetime(2026, 7, 18, 8, tzinfo=timezone.utc)
WRITER = "hyperghost.data.fetch_july_2026"
ATTRIBUTION = (
    "D. Zhai, \"Hyperliquid Perpetual Futures Level-4 Limit Order Book Dataset\", Zenodo, 2026, "
    "doi:10.5281/zenodo.24563234 (companion paper: arXiv:2608.04373), in the format of J. Albers, "
    "M. Cucuringu, S. Howison, A. Y. Shestopaloff, doi:10.5281/zenodo.18184441. Licensed CC BY 4.0 "
    "(https://creativecommons.org/licenses/by/4.0/). Modified: see the manifest's "
    "\"transformations\". The authors do not endorse hyperghost."
)
TRANSFORMATIONS = [
    "Only the chosen coin and the blocks of the window are kept, found by block time.",
    "Order statuses: accepted and rejected orders are in separate files, as in the dataset. The first 54 bytes of each 70-byte record are kept (the "
    "December 2025 record); the block number and the block time, which repeats `ts`, are dropped. "
    "The dataset's numeric userId stays.",
    "Book diffs: `block_number`, `block_time` and `user` (an Ethereum address) are removed. Other "
    "fields keep their original bytes, `insertBefore` included.",
    "Trades: kept are coin, side, time, px, sz, and oid, twap_id and dir of both sides.",
    "All three files are re-compressed with gzip (no file name, mtime 0).",
]

_RECORD_BYTES = 70
_KEPT_BYTES = 54
_BLOCK_NUMBER = re.compile(rb'"block_number":(\d+)')
# The ten coins together have a book diff in nearly every block (0.07 s each).
# More blocks than this without one were lost when the node restarted.
_MAX_BLOCKS_APART = 100
_BLOCK_TIME = re.compile(rb'"(?:block_time|time)":"([^"]+)"')
# A window edge this close to the edge of a file is moved to it (see `pick`).
_EDGE_NS = 10 * 10**9


@lru_cache(maxsize=1)
def index() -> dict:
    return json.loads(Path(__file__).with_name("july2026_index.json").read_text(encoding="utf-8"))


def members(coin: str, t: datetime, rejected: bool = False) -> dict[str, tuple[str, str]]:
    """Stream -> (archive, member name) for one coin and hour."""
    day, c = f"{t:%Y%m%d}", coin.lower()
    if rejected:
        return {"rejected_statuses": (f"{c}_rejected_202607.tar", f"./{day}/{c}_{t.hour:02d}_rejected.data.xz")}
    return {
        "order_statuses": (f"{c}_orders_202607.tar", f"./{day}/{c}_{t.hour:02d}.data.xz"),
        "book_diffs": ("book_diffs_202607.tar", f"./{day}/ex{t.hour}.jsonl.xz"),
        "trades": ("trades_202607.tar", f"./{day}/{t.hour}.jsonl.xz"),
    }


def locate(archive: str, t: datetime, idx: dict | None = None) -> tuple[int, int] | None:
    """(offset of the tar header, member size), or None when the archive has
    no file for the hour. ``sizes`` lists each day's hours 0 to 23; ``order``
    is the order the archive stores a day's hours in."""
    a = (idx or index())["archives"][archive]
    off = 0
    for day in sorted(a["sizes"]):
        for hour in a["order"]:
            size = a["sizes"][day][hour]
            if day == f"{t:%Y%m%d}" and hour == t.hour:
                return None if size is None else (off, size)
            if size is not None:
                off += 512 + (size + 511) // 512 * 512
    return None


def pick(t: datetime, seconds: int) -> tuple[list[datetime], int | None, int | None]:
    """The hour files that hold the window, and the block times in ns to cut
    them at. The files are named by when the dataset's node wrote them, so
    after a lag the blocks of 18:00 to 19:00 can sit in the file of 19:00.
    The index has each file's first block time. A window edge within 10
    seconds of a file's edge is that edge, None: no cut. No file holds blocks
    later than its hour, so an empty list means that the start is missing."""
    a = int(t.timestamp()) * 10**9
    b = a + seconds * 10**9
    used, begin, end = [], None, b
    for k in range(9):
        u = t + timedelta(hours=k)
        first = index()["starts"].get(f"{u:%Y%m%d}", [None] * 24)[u.hour]
        if first is None:
            continue
        first = int(u.timestamp()) * 10**9 + round(first * 1000) * 10**6
        if first >= b - _EDGE_NS:
            end = None if first <= b + _EDGE_NS else b
            break
        if first <= a + _EDGE_NS:
            used, begin = [], None if first >= a - _EDGE_NS else a
        elif not used:
            break
        used.append(u)
    return used, begin, end


def _refusal(t, seconds):
    """Why the window can't be fetched, or None."""
    used, _, _ = pick(t, seconds)
    if not used:
        return "no files"
    cut = sorted({kind for u in used for kind in index()["truncated"].get(f"{u:%Y%m%d}_{u.hour:02d}", [])})
    return f"{' and '.join(cut)} end early" if cut else None


def unavailable_hours() -> list[dict]:
    """The hours :func:`validate` refuses, with why."""
    out, t = [], FIRST_HOUR
    while t <= LAST_HOUR:
        why = _refusal(t, 3600)
        if why:
            out.append({"date": f"{t:%Y%m%d}", "hour": t.hour, "reason": why})
        t += timedelta(hours=1)
    return out


def validate(coin, start, minutes, parse_start):
    if not isinstance(coin, str) or coin.upper() not in COINS:
        raise ValueError(f"no July 2026 data for coin {coin!r}: the dataset has {', '.join(COINS)}. Other "
                         "markets need your own node (docs/record-a-node-window.md)")
    if isinstance(minutes, bool) or not isinstance(minutes, int) or not 1 <= minutes <= 60:
        raise ValueError(f"minutes must be an integer from 1 to 60, not {minutes!r}")
    t = parse_start(start)
    if (t.minute, t.second, t.microsecond) != (0, 0, 0):
        raise ValueError(f"start {t:%Y-%m-%dT%H:%M:%SZ} must be the start of a UTC hour: the dataset has "
                         "one compressed file per hour, readable only from its start")
    if not FIRST_HOUR <= t <= LAST_HOUR:
        raise ValueError(f"{t:%Y-%m-%dT%H:%MZ} is outside the data: it runs from {FIRST_HOUR:%Y-%m-%dT%H:%MZ} "
                         f"to {LAST_HOUR:%Y-%m-%dT%H:%MZ} (UTC)")
    coin = coin.upper()
    why = _refusal(t, minutes * 60)
    if why:
        raise ValueError(f"the dataset does not have {t:%Y-%m-%dT%H:%MZ}: {why}. Pick another hour")
    return coin, t


class _Xz:
    """Decompressed chunks of one tar member, read with one range request
    that starts at the member's tar header."""

    def __init__(self, http, url, name, off, size, error, tar_header):
        import lzma

        self.error, self.name, self.left = error, name, size
        self.body = http.open(url, (off, off + 512 + size - 1))
        self.xz = lzma.LZMADecompressor()
        head = b""
        while len(head) < 512:
            b = self.body.read(512 - len(head))
            if not b:
                raise error(f"{url}: body ended inside a tar header")
            head += b
        try:
            found = tar_header(head)
        except ValueError:  # not a header at all
            found = "none"
        if found != (name, size):
            raise error(f"{url}: expected member {name} of {size} bytes at offset {off}, found {found}. The "
                        "archive is not the version hyperghost has an index for")

    def __iter__(self):
        while self.left:
            b = self.body.read(min(1 << 16, self.left))
            if not b:
                raise self.error(f"{self.name}: body ended {self.left} bytes short of the member")
            self.left -= len(b)
            out = self.xz.decompress(b)
            if out:
                yield out
        if not self.xz.eof:
            raise self.error(f"{self.name}: xz member is truncated")

    def close(self):
        self.body.close()


def _lines(chunks):
    """Blocks of whole lines, each ending in a newline."""
    rest = b""
    for c in chunks:
        cut = c.rfind(b"\n") + 1
        if not cut:
            rest += c
            continue
        yield rest + c[:cut]
        rest = c[cut:]
    if rest:
        yield rest + b"\n"


def _time_of(line, time_ns, error):
    m = _BLOCK_TIME.search(line)
    if not m:
        raise error(f"a line without a block time: {line[:120]!r}")
    return time_ns(m.group(1).decode())


def _until(blocks, begin, cutoff, time_ns, error, seen):
    """The lines from `begin` to `cutoff` of a time-ordered stream: whole
    blocks of the chain are kept or dropped. ``seen`` gets the first and last
    time read."""
    for text in blocks:
        first = _time_of(text[:text.index(b"\n")], time_ns, error)
        last = _time_of(text[text.rfind(b"\n", 0, -1) + 1:], time_ns, error)
        if first < seen.get("last", 0) or last < first:
            raise error("lines go back in time: the dataset's node restarted in this hour and wrote some blocks "
                        "twice. Pick another hour")
        seen.setdefault("first", first)
        seen["last"] = last
        if last < begin:
            continue
        if first >= begin and last < cutoff:
            yield text
            continue
        yield b"".join(line for line in text.splitlines(keepends=True)
                       if begin <= _time_of(line, time_ns, error) < cutoff)
        if last >= cutoff:
            return


def _statuses(chunks, begin, cutoff, out, error):
    """Write the 54-byte records from `begin` to the cutoff. Returns what was
    read, and the time of the first one kept."""
    st = {"records": 0, "first": None, "last": 0, "kept_from": None}
    rest = b""
    for c in chunks:
        rest += c
        n = len(rest) // _RECORD_BYTES
        view, keep, done = memoryview(rest), [], False
        for i in range(0, n * _RECORD_BYTES, _RECORD_BYTES):
            ts = int.from_bytes(view[i:i + 8], "little")
            if st["first"] is None:
                st["first"] = ts
            if ts < st["last"]:
                raise error("order statuses go back in time: the dataset's node restarted in this hour and wrote "
                            "some blocks twice. Pick another hour")
            st["last"] = ts
            if ts >= cutoff:
                done = True
                break
            if ts < begin:
                continue
            if st["kept_from"] is None:
                st["kept_from"] = ts
            keep.append(view[i:i + _KEPT_BYTES])
        out.write(b"".join(keep))
        st["records"] += len(keep)
        if done:
            return st
        del view, keep
        rest = rest[n * _RECORD_BYTES:]
    if rest:
        raise error("the order-status member does not hold whole 70-byte records")
    if st["first"] is None:
        raise error("the order-status member is empty")
    return st


def _diffs(blocks, coin, out, error):
    want = b'"coin":"%s"' % coin.encode()
    line = re.compile(rb'\{"block_number":\d+,"block_time":"[^"\n]+","user":"0x[0-9a-fA-F]+",("oid":\d+,' + want
                      + rb",[^\n]*\n)")
    n, last = 0, None
    for text in blocks:
        for number in map(int, dict.fromkeys(_BLOCK_NUMBER.findall(text))):
            if last is not None and number - last > _MAX_BLOCKS_APART:
                raise error(f"the dataset has no blocks from {last + 1} to {number - 1}, in the window: its node "
                            "was restarted. Pick another hour, or fewer minutes")
            last = number
        kept = [b"{" + ln[1] for ln in map(line.match, text.splitlines(keepends=True)) if ln]
        if len(kept) != text.count(want):
            raise error(f"a {coin} book diff is not in the dataset's layout")
        n += len(kept)
        out.write(b"".join(kept))
    return n


def _trades(blocks, coin, out, error):
    want = b'"coin":"%s"' % coin.encode()
    n = 0
    for text in blocks:
        for raw in text.splitlines():
            if want not in raw:
                continue
            r = json.loads(raw)
            if len(r["side_info"]) != 2:
                raise error(f"trade {r.get('tid')} has one side only")
            kept = {k: r[k] for k in ("coin", "side", "time", "px", "sz")}
            # `dir` tells a book trade from a transfer between vaults.
            kept["side_info"] = [{"oid": s["oid"], "twap_id": s["twap_id"], "dir": s["dir"]} for s in r["side_info"]]
            out.write(json.dumps(kept, separators=(",", ":")).encode() + b"\n")
            n += 1
    return n


def fetch(coin, start, minutes, dest, base_url, timeout, compresslevel, max_bytes, rejected=False):
    from . import data as d

    coin, t = validate(coin, start, minutes, d._parse_start)
    if max_bytes is not None and (isinstance(max_bytes, bool) or not isinstance(max_bytes, int) or max_bytes <= 0):
        raise ValueError(f"max_bytes must be a positive integer or None, not {max_bytes!r}")
    dest = Path(dest)
    date, seconds = f"{t:%Y%m%d}", minutes * 60
    base = base_url if base_url.endswith("/") else base_url + "/"
    files, begin, end = pick(t, seconds)
    where = members(coin, t, rejected)
    urls = {k: f"{base}{a}/content" for k, (a, _) in where.items()}
    stem = f"{coin.lower()}_{date}_{t.hour:02d}"
    names = {"book_diffs": f"{stem}_book_diffs.jsonl.gz", "order_statuses": f"{stem}_order_statuses.bin.gz",
             "trades": f"{stem}_trades.jsonl.gz", "rejected_statuses": f"{stem}_rejected_statuses.bin.gz"}
    kinds = ("rejected_statuses",) if rejected else ("book_diffs", "order_statuses", "trades")
    names = {k: names[k] for k in kinds} | {"manifest": f"{stem}_manifest.json"}
    final = dest / f"{stem}_{seconds}s{'_rejected' if rejected else ''}"
    source_urls = [urls[k] for k in kinds]
    expect = {"coin": coin, "date": date, "hour": t.hour, "window_seconds": seconds, "urls": source_urls}

    def result(p):
        return tuple(str(p / names[k]) for k in kinds)

    if t < PAID_PLACES_FROM and not rejected:
        warnings.warn(f"before {PAID_PLACES_FROM:%Y-%m-%dT%H:%MZ} the dataset does not say which orders paid for "
                      "their queue place. Many of these hours fail OxfordReplay's checks, and in one that passes "
                      "some queue places can still be wrong (docs/data.md)", UserWarning, stacklevel=3)
    if final.exists():
        d._check_existing(final, names, expect, WRITER)
        return result(final)
    try:
        import lzma
    except ImportError as e:
        raise d.FetchError("this Python has no lzma module (_lzma), which the dataset's xz files need; use a "
                           "Python built with liblzma") from e
    from http.client import HTTPException

    dest.mkdir(parents=True, exist_ok=True)
    http = d._Http(timeout, max_bytes)
    staged = Path(tempfile.mkdtemp(prefix=f".{final.name}.", suffix=".tmp", dir=dest))
    paths = {k: staged / n for k, n in names.items()}

    def stream(kind, read):
        def sources():
            for u in files:
                archive, member = members(coin, u, rejected)[kind]
                src = _Xz(http, urls[kind], member, *locate(archive, u), d.FetchError, d._tar_header)
                try:
                    yield src
                finally:
                    src.close()

        src, out = sources(), d._GzipOut(paths[kind], compresslevel)
        try:
            return read(src, out)
        finally:
            src.close()
            out.close()

    try:
        hour_ns = int(t.timestamp()) * 10**9
        lo, hi = begin or 0, end or 1 << 62
        first_file = "rejected_statuses" if rejected else "order_statuses"
        st = stream(first_file, lambda src, out: _statuses(
            (c for s in src for c in s), lo, hi, out, d.FetchError))
        counts, ends = {first_file: st["records"]}, {first_file: st}

        def cut(src, kind):
            return _until((b for s in src for b in _lines(s)), lo, hi, d._time_ns, d.FetchError, ends.setdefault(kind, {}))

        if not rejected:
            for kind, keep in (("trades", _trades), ("book_diffs", _diffs)):
                counts[kind] = stream(kind, lambda src, out, kind=kind, keep=keep: keep(
                    cut(src, kind), coin, out, d.FetchError))
            need = hour_ns + seconds * 10**9 - _EDGE_NS
            for kind in ("order_statuses", "book_diffs"):
                e = ends[kind]
                if not e or e["first"] > hour_ns + _EDGE_NS or e["last"] < need:
                    raise d.FetchError(f"the hour's {kind.replace('_', ' ')} do not cover the window: the dataset's "
                                       "node was down or behind for part of it. Try fewer minutes or another hour")
            if not counts["book_diffs"]:
                raise d.FetchError(f"no {coin} book diff in the window")
        manifest = {
            "schema": d.SCHEMA,
            "source": {"name": "Hyperliquid Level-4 order flow, July 2026 (Zhai)", "doi": DOI, "record": RECORD,
                       "license": "CC-BY-4.0", "license_url": "https://creativecommons.org/licenses/by/4.0/",
                       "attribution": ATTRIBUTION, "urls": source_urls},
            "transformations": TRANSFORMATIONS,
            "written_by": WRITER,
            "coin": coin, "date": date, "hour": t.hour, "window_seconds": seconds,
            "status_ts_first_ns": st["kept_from"],
            "status_ts_cutoff_ns": end,
            "bytes_downloaded": http.bytes, "requests": http.requests,
        }
        for kind in kinds:
            source = []
            for u in files:
                archive, member = members(coin, u, rejected)[kind]
                off, size = locate(archive, u)
                source.append({"member": member, "tar_offset": off, "bytes": size})
            manifest[kind] = {"file": names[kind], "sha256": d._sha256(paths[kind]), "records": counts[kind],
                              "source_url": urls[kind], "source_members": source}
        paths["manifest"].write_text(json.dumps(manifest, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        try:
            d._set_default_modes(staged)
            os.rename(staged, final)
        except OSError:
            if not final.is_dir():
                raise
            d._check_existing(final, names, expect, WRITER)  # a concurrent fetch won; use its set
            shutil.rmtree(staged, ignore_errors=True)
    except BaseException as e:
        shutil.rmtree(staged, ignore_errors=True)
        wrap = (OSError, HTTPException, lzma.LZMAError, ValueError, KeyError, TypeError, IndexError)
        if isinstance(e, wrap) and not isinstance(e, d.FetchError):
            raise d.FetchError(f"fetch failed, nothing written: {type(e).__name__}: {e}") from e
        raise
    return result(final)
