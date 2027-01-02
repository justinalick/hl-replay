#!/usr/bin/env python3
"""Build python/hyperghost/july2026_index.json from Zenodo record 24563234.

A tar has no index, so finding an hour means walking its headers, one HTTP
request each. This walks them once (about 15,600 requests, two hours at
Zenodo's guest limit of 133 a minute) and keeps the member sizes, from which
hyperghost._july2026 works out the offsets. The hours whose source files end
early come from the dataset's census.json. `starts` is the first block time in
each hour's files, in seconds from the hour: the files are named by when the
author's node wrote them, and on busy days it was late.

    index_july_2026.py WORKDIR            # resumes from WORKDIR/*.tsv
    index_july_2026.py WORKDIR --write    # and writes the index
"""

import json
import lzma
import re
import struct
import sys
import tarfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from datetime import datetime, timezone
from http.client import HTTPException
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "python" / "hyperghost"))
from _july2026 import BASE, COINS, RECORD, locate  # noqa: E402

ARCHIVES = ["book_diffs_202607.tar", "trades_202607.tar"] + [
    f"{c.lower()}_{kind}_202607.tar" for kind in ("orders", "rejected") for c in COINS]
HOUR = re.compile(r"\./(\d{8})/(?:ex|[a-z]+_)?(\d+)(?:_rejected)?\.(?:data|jsonl)\.xz")


def get(name, byte_range=None):
    headers = {"User-Agent": "hyperghost-data/1"}
    if byte_range:
        headers["Range"] = "bytes=%d-%d" % byte_range
    for _ in range(20):
        try:
            with urllib.request.urlopen(urllib.request.Request(f"{BASE}{name}/content", headers=headers), timeout=60) as r:
                if not byte_range:
                    return r.read()
                if r.status != 206:
                    raise SystemExit(f"{name}: no range support")
                first, last = byte_range
                if hasattr(r.headers, "get_all"):
                    if len(r.headers.get_all("Content-Range", [])) > 1:
                        raise SystemExit(f"{name}: multiple Content-Range headers")
                    lengths = r.headers.get_all("Content-Length", [])
                    if len({v.strip().lstrip("0") for v in lengths}) > 1:
                        raise SystemExit(f"{name}: conflicting Content-Length headers")
                value = r.headers.get("Content-Range") or ""
                match = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+|\*)", value.strip(), re.I | re.ASCII)
                if (not match or (int(match[1]), int(match[2])) != byte_range
                        or (match[3] != "*" and int(match[3]) <= last)):
                    raise SystemExit(f"{name}: expected bytes {first}-{last}, got Content-Range {value!r}")
                size = last - first + 1
                length = r.headers.get("Content-Length")
                if length is not None and (not length.strip().isdigit() or int(length) != size):
                    raise SystemExit(f"{name}: expected {size} bytes, got Content-Length {length!r}")
                body = r.read(size + 1)
                if len(body) != size:
                    raise SystemExit(f"{name}: got {len(body)} bytes for range {first}-{last}")
                return body
        except urllib.error.HTTPError as e:
            e.close()
            time.sleep(int(e.headers.get("Retry-After") or 15) + 1)
        except (OSError, HTTPException):
            time.sleep(5)
    raise SystemExit(f"{name}: gave up")


def walk(name, work):
    """Append `member offset size` lines to work/<name>.tsv until the end."""
    path = work / f"{name}.tsv"
    rows = progress(path)
    if rows and rows[-1][0] == "end":
        return
    off = 0
    if rows:
        off = int(rows[-1][1]) + 512 + (int(rows[-1][2]) + 511) // 512 * 512
    with path.open("a", encoding="utf-8", newline="\n") as out:
        while True:
            h = get(name, (off, off + 511))
            if not h.strip(b"\0"):
                print("end", off, 0, sep="\t", file=out)
                return
            try:
                entry = tarfile.TarInfo.frombuf(h, "utf-8", "strict")
            except tarfile.HeaderError as e:
                raise SystemExit(f"{name}: invalid tar header at {off}: {e}") from e
            size = entry.size
            if size < 0:
                raise SystemExit(f"{name}: negative size in tar header at {off}")
            print(entry.name, off, size, sep="\t", file=out, flush=True)
            off += 512 + (size + 511) // 512 * 512


def first_timestamp(name, start, size):
    """Read just the timestamp, even across padded XZ stream boundaries."""
    decoder = lzma.LZMADecompressor(format=lzma.FORMAT_XZ)
    prefix = bytearray()
    padding = 0
    for offset in range(0, size, 60_000):
        chunk = get(name, (start + offset, start + min(size, offset + 60_000) - 1))
        while chunk:
            if decoder.eof:
                rest = chunk.lstrip(b"\0")
                padding += len(chunk) - len(rest)
                if not rest:
                    break
                if padding % 4:
                    raise SystemExit(f"{name}: invalid XZ padding before timestamp")
                chunk = rest
                padding = 0
                decoder = lzma.LZMADecompressor(format=lzma.FORMAT_XZ)
            prefix.extend(decoder.decompress(chunk, max_length=8 - len(prefix)))
            if len(prefix) == 8:
                return struct.unpack("<Q", prefix)[0]
            chunk = decoder.unused_data
    raise SystemExit(f"{name}: missing first timestamp at {start}")


def first_blocks(work, idx, days):
    """`day: [seconds from the hour x 24]`, from the first SOL order status of
    each hour. work/starts.tsv keeps what was read."""
    name, path = "sol_orders_202607.tar", work / "starts.tsv"
    known = dict(progress(path))

    def first(day, hour):
        key, t = f"{day}{hour:02d}", datetime.strptime(f"{day}{hour:02d}", "%Y%m%d%H").replace(tzinfo=timezone.utc)
        if key not in known:
            at = locate(name, t, idx)
            if at is None:
                return None
            ts = first_timestamp(name, at[0] + 512, at[1])
            known[key] = f"{ts / 1e9 - t.timestamp():.1f}"
            with path.open("a", encoding="utf-8", newline="\n") as out:
                print(key, known[key], sep="\t", file=out)
        return float(known[key])

    with ThreadPoolExecutor(5) as pool:
        return {day: list(pool.map(lambda h, day=day: first(day, h), range(24))) for day in days}


def progress(path):
    """Only a newline commits a progress row. Retry any interrupted append."""
    if not path.exists():
        return []
    with path.open("r+b") as f:
        raw = f.read()
        end = raw.rfind(b"\n") + 1
        if end < len(raw):
            f.truncate(end)
    return [line.split("\t") for line in raw[:end].decode().splitlines()]


def build(work):
    truncated = {}
    for entry in json.loads(get("census.json"))["truncated"]:
        hour, kind = entry.split("/")
        truncated.setdefault(hour, []).append(kind.replace("_", " "))
    idx = {"record": RECORD, "truncated": truncated, "archives": {}}
    days = [f"202607{d:02d}" for d in range(1, 32)]
    for name in ARCHIVES:
        rows = [ln.split("\t") for ln in (work / f"{name}.tsv").read_text().splitlines()]
        if rows.pop()[0] != "end":
            raise SystemExit(f"{name}: the walk is not finished")
        sizes, found, order = {d: [None] * 24 for d in days}, [], []
        for member, off, size in rows:
            day, hour = HOUR.fullmatch(member).groups()
            sizes[day][int(hour)] = int(size)
            found.append((day, int(hour), int(off), int(size)))
            if day == days[0]:
                order.append(int(hour))
        idx["archives"][name] = {"order": order, "sizes": sizes}
        # The offsets worked out from the sizes must be the ones walked.
        for day, hour, off, size in found:
            t = datetime.strptime(f"{day}{hour:02d}", "%Y%m%d%H")
            if locate(name, t, idx) != (off, size):
                raise SystemExit(f"{name} {day} {hour}: offset does not follow from the sizes")
    idx["starts"] = first_blocks(work, idx, days)
    return idx


if __name__ == "__main__":
    work = Path(sys.argv[1])
    work.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(5) as pool:
        list(pool.map(lambda n: walk(n, work), ARCHIVES))
    if "--write" in sys.argv[2:]:
        out = ROOT / "python" / "hyperghost" / "july2026_index.json"
        with TemporaryDirectory(dir=out.parent) as staging:
            path = Path(staging) / out.name
            path.write_text(json.dumps(build(work), separators=(",", ":")) + "\n", encoding="utf-8")
            path.replace(out)
        print(out, out.stat().st_size, "bytes")
