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
from itertools import groupby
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
MAX_BLOCKS_APART = 100
# Match the first timestamp on each line and consume through its newline.
_BLOCK_TIME = re.compile(rb'"(?:block_time|time)":"([^"]+)".*\n')
# A window edge this close to the edge of a file is moved to it (see `pick`).
EDGE_NS = 10 * 10**9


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
    target = f"{t:%Y%m%d}"
    off = 0
    for day, sizes in sorted(a["sizes"].items()):
        for hour in a["order"]:
            size = sizes[hour]
            if day == target and hour == t.hour:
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
        if first >= b - EDGE_NS:
            end = None if first <= b + EDGE_NS else b
            break
        if first <= a + EDGE_NS:
            used, begin = [], None if first >= a - EDGE_NS else a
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
        self.error, self.name, self.left = error, name, size
        self.body = http.open(url, (off, off + 512 + size - 1))
        try:
            self._check_header(url, name, off, size, error, tar_header)
        except BaseException:
            self.close()
            raise

    def _check_header(self, url, name, off, size, error, tar_header):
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
        from .data import _xz_chunks

        return _xz_chunks(self._compressed(), self.name)

    def _compressed(self):
        while self.left:
            b = self.body.read(min(1 << 16, self.left))
            if not b:
                raise self.error(f"{self.name}: body ended {self.left} bytes short of the member")
            self.left -= len(b)
            yield b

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


def _until(blocks, begin, cutoff, time_ns, error, seen):
    """The lines from `begin` to `cutoff` of a time-ordered stream: whole
    blocks of the chain are kept or dropped. ``seen`` gets the first and last
    time read. Check one row after reaching the cutoff when available,
    even if the cutoff row happens to end a chunk. A short fetch cannot
    validate the unread remainder of the hour."""
    for text in blocks:
        confirming = seen.get("last", 0) >= cutoff
        if confirming:
            text = text[:text.index(b"\n") + 1]
        times = _BLOCK_TIME.findall(text)
        if len(times) != text.count(b"\n"):
            raise error("a line without a block time")
        first, last = time_ns(times[0].decode()), time_ns(times[-1].decode())
        # UTC ISO timestamps sort as bytes. Confirm apparent reversals in
        # nanoseconds because trailing fractional zeros can vary on ties.
        prev = times[0]
        for stamp in times:
            if stamp < prev and time_ns(stamp.decode()) < time_ns(prev.decode()):
                raise error("lines go back in time inside a chunk: the dataset's node may have restarted. "
                            "Pick another hour")
            prev = stamp
        if first < seen.get("last", 0):
            raise error("lines go back in time: the dataset's node restarted in this hour and wrote some blocks "
                        "twice. Pick another hour")
        seen.setdefault("first", first)
        seen["last"] = last
        if confirming:
            return
        if last < begin:
            continue
        if first >= begin and last < cutoff:
            yield text
            continue
        yield b"".join(line for line, stamp in zip(text.splitlines(keepends=True), times)
                       if begin <= time_ns(stamp.decode()) < cutoff)
        if last >= cutoff and len(times) > 1 and time_ns(times[-2].decode()) >= cutoff:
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


def _diffs(blocks, outs, error, issues=None):
    """Write each coin's diffs to its file in ``outs``. Returns the lines
    kept per coin, and the first and last block number read, of any coin."""
    want = {c: b'"coin":"%s"' % c.encode() for c in outs}
    line = re.compile(rb'\{"block_number":\d+,"block_time":"[^"\n]+","user":"0x[0-9a-fA-F]+",'
                      rb'("oid":\d+,"coin":"(' + b"|".join(re.escape(c.encode()) for c in outs) + rb')",[^\n]*\n)')
    n, first, last = dict.fromkeys(outs, 0), None, None
    for text in blocks:
        # Many diffs can share a block, but a restart can repeat an earlier
        # block inside this chunk. Collapse only consecutive repeats.
        for raw, _ in groupby(_BLOCK_NUMBER.findall(text)):
            number = int(raw)
            if last is not None and number < last:
                raise error(f"book diff block numbers go back from {last} to {number}. Pick another hour")
            if last is not None and number - last > MAX_BLOCKS_APART:
                raise error(f"the dataset has no blocks from {last + 1} to {number - 1}, in the window: its node "
                            "was restarted. Pick another hour, or fewer minutes")
            first = number if first is None else first
            last = number
        # Match each row once across all requested markets. Keep the
        # independent counts below to catch unrecognized layouts.
        rows = {c.encode(): [] for c in outs}
        for match in filter(None, map(line.match, text.splitlines(keepends=True))):
            rows[match[2]].append(b"{" + match[1])
        for coin, out in outs.items():
            kept = rows[coin.encode()]
            if len(kept) != text.count(want[coin]):
                problem = error(f"a {coin} book diff is not in the dataset's layout")
                if issues is None:
                    raise problem
                issues.setdefault(coin, problem)
                continue
            n[coin] += len(kept)
            out.write(b"".join(kept))
    return n, first, last


def _trades(blocks, outs, error, issues=None):
    want = {c: b'"coin":"%s"' % c.encode() for c in outs}
    n = dict.fromkeys(outs, 0)
    for text in blocks:
        for raw in text.splitlines():
            coin = next((c for c, w in want.items() if w in raw), None)
            if coin is None:
                continue
            r = json.loads(raw)
            if len(r["side_info"]) != 2:
                problem = error(f"trade {r.get('tid')} has one side only")
                if issues is None:
                    raise problem
                issues.setdefault(coin, problem)
                continue
            kept = {k: r[k] for k in ("coin", "side", "time", "px", "sz")}
            # `dir` tells a book trade from a transfer between vaults.
            kept["side_info"] = [{"oid": s["oid"], "twap_id": s["twap_id"], "dir": s["dir"]} for s in r["side_info"]]
            outs[coin].write(json.dumps(kept, separators=(",", ":")).encode() + b"\n")
            n[coin] += 1
    return n


_KINDS = ("book_diffs", "order_statuses", "trades")


def _names(coin, t, seconds, kinds=_KINDS):
    """The directory of a fetched window, and its file names."""
    stem = f"{coin.lower()}_{t:%Y%m%d}_{t.hour:02d}"
    names = {"book_diffs": f"{stem}_book_diffs.jsonl.gz", "order_statuses": f"{stem}_order_statuses.bin.gz",
             "trades": f"{stem}_trades.jsonl.gz", "rejected_statuses": f"{stem}_rejected_statuses.bin.gz"}
    return (f"{stem}_{seconds}s{'_rejected' if kinds != _KINDS else ''}",
            {k: names[k] for k in kinds} | {"manifest": f"{stem}_manifest.json"})


def fetch(coin, start, minutes, dest, base_url, timeout, compresslevel, max_bytes, rejected=False):
    from . import data as d

    coin, t = validate(coin, start, minutes, d._parse_start)
    if t < PAID_PLACES_FROM and not rejected:
        warnings.warn(EARLY, UserWarning, stacklevel=3)
    return fetch_window([coin], t, minutes, dest, base_url, timeout, compresslevel, max_bytes, rejected)[coin]


EARLY = (f"before {PAID_PLACES_FROM:%Y-%m-%dT%H:%MZ} the dataset does not say which orders paid for "
         "their queue place. Many of these hours fail OxfordReplay's checks, and in one that passes "
         "some queue places can still be wrong (docs/data.md)")


def fetch_window(coins, t, minutes, dest, base_url, timeout, compresslevel, max_bytes, rejected=False,
                 faults=None):
    """One window of several coins, checked by :func:`validate`: the book
    diffs and trades, which hold all ten coins, are downloaded once. Coins
    already in ``dest`` are not fetched again. Returns coin -> paths. With a
    dict ``faults``, a coin with faulty statuses, one-sided trades, or
    malformed or absent diffs is left out and named there, instead of failing the others."""
    from . import data as d

    if max_bytes is not None and (isinstance(max_bytes, bool) or not isinstance(max_bytes, int) or max_bytes <= 0):
        raise ValueError(f"max_bytes must be a positive integer or None, not {max_bytes!r}")
    dest = Path(dest)
    date, seconds = f"{t:%Y%m%d}", minutes * 60
    base = base_url if base_url.endswith("/") else base_url + "/"
    files, begin, end = pick(t, seconds)
    kinds = ("rejected_statuses",) if rejected else _KINDS
    first_file = "rejected_statuses" if rejected else "order_statuses"
    url = {c: {k: f"{base}{a}/content" for k, (a, _) in members(c, t, rejected).items()} for c in coins}
    where = {c: _names(c, t, seconds, kinds) for c in coins}
    final = {c: dest / where[c][0] for c in coins}
    expect = {c: {"coin": c, "date": date, "hour": t.hour, "window_seconds": seconds,
                  "urls": [url[c][k] for k in kinds]} for c in coins}
    result = {c: tuple(str(final[c] / where[c][1][k]) for k in kinds) for c in coins}

    todo = []
    for c in coins:
        if final[c].exists():
            d._check_existing(final[c], where[c][1], expect[c], WRITER)
        else:
            todo.append(c)
    if not todo:
        return result
    try:
        import lzma
    except ImportError as e:
        raise d.FetchError("this Python has no lzma module (_lzma), which the dataset's xz files need; use a "
                           "Python built with liblzma") from e
    from http.client import HTTPException

    dest.mkdir(parents=True, exist_ok=True)
    http = d._Http(timeout, max_bytes)
    staged, paths = {}, {}

    def stream(kind, who, read):
        """Read one file of the dataset into the files of the coins ``who``."""
        def sources():
            for u in files:
                archive, member = members(who[0], u, rejected)[kind]
                src = _Xz(http, url[who[0]][kind], member, *locate(archive, u), d.FetchError, d._tar_header)
                try:
                    yield src
                finally:
                    src.close()

        src, outs = sources(), {}
        try:
            for c in who:
                outs[c] = d._GzipOut(paths[c][kind], compresslevel)
            return read(src, outs)
        finally:
            src.close()
            for out in outs.values():
                out.close()

    try:
        for c in todo:
            staged[c] = Path(tempfile.mkdtemp(prefix=f".{final[c].name}.", suffix=".tmp", dir=dest))
            paths[c] = {k: staged[c] / n for k, n in where[c][1].items()}
        hour_ns = int(t.timestamp()) * 10**9
        lo, hi = begin or 0, end or 1 << 62
        need = hour_ns + seconds * 10**9 - EDGE_NS

        def covers(kind, e):
            if not e or e["first"] > hour_ns + EDGE_NS or e["last"] < need:
                raise d.DatasetError(f"the hour's {kind.replace('_', ' ')} do not cover the window: the dataset's "
                                     "node was down or behind for part of it. Try fewer minutes or another hour")

        counts, status, seen, blocks = {c: {} for c in todo}, {}, {}, None

        def cut(src, kind):
            return _until((b for s in src for b in _lines(s)), lo, hi, d._time_ns, d.DatasetError,
                          seen.setdefault(kind, {}))

        def omit(c, error):
            if faults is None:
                raise error
            faults[c] = str(error)
            todo.remove(c)
            del result[c]
            shutil.rmtree(staged.pop(c), ignore_errors=True)

        downloaded_with = todo.copy()
        for c in downloaded_with:
            try:
                status[c] = stream(first_file, [c], lambda src, outs, c=c: _statuses(
                    (x for s in src for x in s), lo, hi, outs[c], d.DatasetError))
                if not rejected:
                    covers(first_file, status[c])
            except d.DatasetError as e:
                omit(c, e)
                continue
            counts[c][first_file] = status[c]["records"]
        if not todo:
            return result
        if not rejected:
            # Close every output before removing a failed coin's staging
            # directory. Chain gaps and clock reversals still fail the batch.
            issues = {}
            n = stream("trades", todo, lambda src, outs: _trades(cut(src, "trades"), outs, d.DatasetError, issues))
            for c, error in issues.items():
                omit(c, error)
            if not todo:
                return result
            issues.clear()
            for c in todo:
                counts[c]["trades"] = n[c]
            n, *blocks = stream("book_diffs", todo, lambda src, outs: _diffs(
                cut(src, "book_diffs"), outs, d.DatasetError, issues))
            covers("book_diffs", seen["book_diffs"])
            for c in list(todo):
                counts[c]["book_diffs"] = n[c]
                if c in issues:
                    omit(c, issues[c])
                elif not n[c]:
                    omit(c, d.DatasetError(f"no {c} book diff in the window"))
        for c in todo:
            manifest = {
                "schema": d.SCHEMA,
                "source": {"name": "Hyperliquid Level-4 order flow, July 2026 (Zhai)", "doi": DOI, "record": RECORD,
                           "license": "CC-BY-4.0", "license_url": "https://creativecommons.org/licenses/by/4.0/",
                           "attribution": ATTRIBUTION, "urls": expect[c]["urls"]},
                "transformations": TRANSFORMATIONS,
                "written_by": WRITER,
                "coin": c, "date": date, "hour": t.hour, "window_seconds": seconds,
                "status_ts_first_ns": status[c]["kept_from"],
                "status_ts_cutoff_ns": end,
                "bytes_downloaded": http.bytes, "requests": http.requests,
            }
            if blocks:
                # Of the ten coins together: what shows that two hours meet.
                manifest["first_block"], manifest["last_block"] = blocks
            if len(downloaded_with) > 1:
                manifest["downloaded_with"] = downloaded_with  # bytes and requests are for all of them
            for kind in kinds:
                source = []
                for u in files:
                    archive, member = members(c, u, rejected)[kind]
                    off, size = locate(archive, u)
                    source.append({"member": member, "tar_offset": off, "bytes": size})
                manifest[kind] = {"file": where[c][1][kind], "sha256": d._sha256(paths[c][kind]),
                                  "records": counts[c][kind], "source_url": url[c][kind], "source_members": source}
            paths[c]["manifest"].write_text(json.dumps(manifest, indent=2, allow_nan=False) + "\n", encoding="utf-8")
        for c in todo:
            try:
                d._set_default_modes(staged[c])
                os.rename(staged[c], final[c])
            except OSError:
                if not final[c].is_dir():
                    raise
                d._check_existing(final[c], where[c][1], expect[c], WRITER)  # a concurrent fetch won; use its set
                shutil.rmtree(staged[c], ignore_errors=True)
    except BaseException as e:
        for p in staged.values():
            shutil.rmtree(p, ignore_errors=True)
        wrap = (OSError, HTTPException, lzma.LZMAError, ValueError, KeyError, TypeError, IndexError)
        if isinstance(e, wrap) and not isinstance(e, d.FetchError):
            raise d.FetchError(f"fetch failed, nothing written: {type(e).__name__}: {e}") from e
        raise
    return result


# --- many hours -----------------------------------------------------------

_WAITS = (5, 20, 60)


def parse_hours(start, hours):
    """The UTC hours of a range, inside the dataset."""
    from . import data as d

    if isinstance(hours, bool) or not isinstance(hours, int) or hours < 1:
        raise ValueError(f"hours must be a whole number, at least 1, not {hours!r}")
    t = d._parse_start(start)
    if (t.minute, t.second, t.microsecond) != (0, 0, 0):
        raise ValueError(f"start {t:%Y-%m-%dT%H:%M:%SZ} must be the start of a UTC hour")
    end = t + timedelta(hours=hours - 1)
    if t < FIRST_HOUR or end > LAST_HOUR:
        raise ValueError(f"{t:%Y-%m-%dT%H:%MZ} to {end + timedelta(hours=1):%Y-%m-%dT%H:%MZ} is not all inside the "
                         f"data: its hours are {FIRST_HOUR:%Y-%m-%dT%H:%MZ} to {LAST_HOUR:%Y-%m-%dT%H:%MZ} (UTC)")
    return [t + timedelta(hours=k) for k in range(hours)]


def check_coin(coin):
    if not isinstance(coin, str) or coin.upper() not in COINS:
        raise ValueError(f"no July 2026 data for coin {coin!r}: the dataset has {', '.join(COINS)}")
    return coin.upper()


def _note(dest, coin, t):
    """The file that says why an hour could not be had from the dataset."""
    return Path(dest) / f"{_names(coin, t, 3600)[0]}_missing.json"


def fetch_hours(coins, start, hours, dest, parallel, progress, base_url, timeout, compresslevel):
    from concurrent.futures import ThreadPoolExecutor, as_completed

    from . import data as d

    coins = list(dict.fromkeys(check_coin(c) for c in ([coins] if isinstance(coins, str) else coins)))
    if not coins:
        raise ValueError("give at least one coin")
    if isinstance(parallel, bool) or not isinstance(parallel, int) or not 1 <= parallel <= 8:
        raise ValueError("parallel must be 1 to 8: Zenodo is a free service")
    when = parse_hours(start, hours)
    if when[0] < PAID_PLACES_FROM:
        warnings.warn(EARLY, UserWarning, stacklevel=3)
    dest = Path(dest)
    say = progress or (lambda text: None)

    def one(t):
        why = _refusal(t, 3600)
        if why:
            return "left out", {c: why for c in coins}
        want = [c for c in coins if not _note(dest, c, t).exists()]
        faults = {c: json.loads(_note(dest, c, t).read_text(encoding="utf-8"))["reason"]
                  for c in coins if c not in want}
        had = all((dest / _names(c, t, 3600)[0]).exists() for c in want)
        for wait in (*_WAITS, None):
            found = {}
            try:
                if want:
                    fetch_window(want, t, 60, dest, base_url, timeout, compresslevel, None, faults=found)
                break
            except d.DatasetError as e:
                found.update({c: str(e) for c in want if c not in found
                              and not (dest / _names(c, t, 3600)[0]).exists()})
                break
            except d.FetchError as e:
                # A set on disk that is not what it says will not mend itself.
                if wait is None or "cannot stand in for this request" in str(e):
                    raise
                stop.wait(wait)
                if stop.is_set():
                    raise
        for c, reason in found.items():
            dest.mkdir(parents=True, exist_ok=True)
            note = _note(dest, c, t)
            with tempfile.TemporaryDirectory(prefix=".missing.", dir=dest) as stage:
                tmp = Path(stage) / note.name
                tmp.write_text(json.dumps({"schema": d.SCHEMA, "written_by": WRITER, "coin": c,
                                           "hour": f"{t:%Y-%m-%dT%H:%MZ}", "reason": reason}, indent=2) + "\n",
                               encoding="utf-8")
                os.replace(tmp, note)
        faults.update(found)
        return "had" if had and not found else "fetched", faults

    import threading

    stop = threading.Event()
    left_out, failed, done, fetched = [], [], 0, 0
    with ThreadPoolExecutor(max_workers=parallel) as ex:
        jobs = {ex.submit(one, t): t for t in when}
        try:
            for job in as_completed(jobs):
                t, done = jobs[job], done + 1
                try:
                    how, faults = job.result()
                except d.FetchError as e:
                    failed.append((t, e))
                    say(f"{t:%Y-%m-%dT%H:%MZ} failed ({done}/{len(when)}): {e}")
                    continue
                fetched += how == "fetched"
                left_out += [{"hour": f"{t:%Y-%m-%dT%H:%MZ}", "coin": c, "reason": r} for c, r in faults.items()]
                say(f"{t:%Y-%m-%dT%H:%MZ} {how} ({done}/{len(when)})")
        except BaseException:
            stop.set()
            for job in jobs:
                job.cancel()
            raise
    if failed:
        t, e = min(failed, key=lambda x: x[0])
        raise d.FetchError(f"{len(failed)} of {len(when)} hours could not be downloaded. The others are in {dest}: "
                           f"run this again to fetch the rest. First, {t:%Y-%m-%dT%H:%MZ}: {e}") from e
    return {"coins": coins, "hours": len(when), "fetched": fetched,
            "left_out": sorted(left_out, key=lambda x: (x["hour"], x["coin"]))}


def local_hours(coin, start, hours, dest):
    """What ``dest`` holds of a range of hours: per hour its start, the three
    files and the manifest, or the reason the dataset does not have it.
    An hour that was never fetched raises."""
    from . import data as d

    coin = check_coin(coin)
    out, absent = [], []
    for t in parse_hours(start, hours):
        folder, names = _names(coin, t, 3600)
        at = Path(dest) / folder
        x = {"hour": t, "paths": None, "manifest": None, "reason": None}
        out.append(x)
        if at.is_dir():
            m = json.loads((at / names["manifest"]).read_text(encoding="utf-8"))
            if "first_block" not in m:
                raise d.FetchError(f"{at} was fetched by an older hyperghost, which did not record the block numbers "
                                   "that show two hours meet: remove it and fetch it again")
            x["manifest"], x["paths"] = m, tuple(str(at / names[k]) for k in _KINDS)
        elif _refusal(t, 3600):
            x["reason"] = f"the dataset does not have this hour: {_refusal(t, 3600)}"
        elif _note(dest, coin, t).is_file():
            x["reason"] = json.loads(_note(dest, coin, t).read_text(encoding="utf-8"))["reason"]
        else:
            absent.append(t)
    if absent:
        raise FileNotFoundError(
            f"{len(absent)} of these {hours} hours of {coin} are not in {str(dest)!r}, the first is "
            f"{absent[0]:%Y-%m-%dT%H:%MZ}: fetch them with hyperghost.data.fetch_july_2026_hours({coin!r}, "
            f"\"{out[0]['hour']:%Y-%m-%dT%H:%MZ}\", {hours}, dest={str(dest)!r})")
    return out
