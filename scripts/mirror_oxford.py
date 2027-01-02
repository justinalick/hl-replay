#!/usr/bin/env python3
"""Copy the Oxford L4 members for chosen days to a local directory, fast.

Source: Albers, Cucuringu, Howison, Shestopaloff, Zenodo record 18184441,
doi:10.5281/zenodo.18184441, CC BY 4.0. Members are saved byte for byte,
unchanged; nothing here is meant to be committed or redistributed.

Zenodo limits each connection to about 0.4 to 2 MB/s but serves byte ranges,
so throughput grows with the number of connections (about 12 MB/s with 32).
Every download here is many ranges at once:

* Uncompressed tars (book diffs, trades): the tar headers are walked with
  small range reads to find each member's offset (the index is saved, so a
  rerun skips the walk), then only the chosen days' members are fetched.
* The order status archives are xz streams, which cannot be read from the
  middle. Each is downloaded whole, the chosen members are pulled out of the
  local copy, and the copy is deleted before the next archive starts, so the
  disk never holds more than one.

Layout:

    <out>/book_diffs/<date>/ex<H>.gz        all coins, as in the archive
    <out>/orders/<date>/<coin>_<HH>.data.gz  accepted orders only
    <out>/trades/<date>/<H>.gz               all coins, as in the archive

Every saved member's SHA-256 goes into <out>/<archive>.manifest.json, written
last. A rerun skips archives whose manifest matches the requested days
and whose members still have the recorded sizes. It does not rehash them.
Requires Python 3.9+ and curl.

    nice -n 19 scripts/mirror_oxford.py --plan --out /data/oxford --connections 24
"""

import argparse
import hashlib
import http.client
import json
import lzma
import os
import re
import subprocess
import sys
import tarfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from pathlib import Path
from tempfile import TemporaryDirectory

RECORD = 18184441
BASE = f"https://zenodo.org/api/records/{RECORD}/files/"
# docs/m9-analysis-plan.md, section 2: the 10 lowest SHA-256 ranks.
PLAN_DAYS = [
    "20251202", "20251209", "20251211", "20251212", "20251214",
    "20251218", "20251221", "20251226", "20251230", "20251231",
]
TARS = {"book_diffs": "book_diffs_202512.tar", "trades": "trades_2025_12.tar"}
XZ = {
    "btc_orders": "btc_orders_202512.tar.xz",
    "eth_orders": "eth_orders_202512.tar.xz",
    "sol_orders": "sol_orders_202512.tar.xz",
}
PIECE = 32 << 20
LOCK = threading.Lock()


def log(msg):
    with LOCK:
        print(time.strftime("%H:%M:%S"), msg, flush=True)


def url(name):
    return BASE + name + "/content"


def range_headers(stream, start, end):
    """Read curl --include headers, including any redirect hops."""
    try:
        while True:
            status = stream.readline(4096).split()
            if len(status) < 2 or not status[0].startswith(b"HTTP/"):
                return False
            headers = http.client.parse_headers(stream)
            if not status[1].startswith((b"1", b"3")):
                break
        values = headers.get_all("Content-Range", [])
        if status[1] != b"206" or len(values) != 1:
            return False
        match = re.fullmatch(r"bytes (\d+)-(\d+)/(\d+|\*)", values[0].strip(), re.I)
        return (match is not None and (int(match[1]), int(match[2])) == (start, end)
                and (match[3] == "*" or int(match[3]) > end))
    except (http.client.HTTPException, ValueError):
        return False


def get_range(name, start, end, tries=8):
    """Bytes start..=end of an archive, retried with backoff."""
    want = end - start + 1
    cmd = ["curl", "-sfL", "--include", "--suppress-connect-headers",
           "--speed-limit", "20000", "--speed-time", "60", "-r", f"{start}-{end}", url(name)]
    for attempt in range(tries):
        with subprocess.Popen(cmd, stdout=subprocess.PIPE) as p:
            # An ignored Range could send the entire multi-GB archive.
            if range_headers(p.stdout, start, end):
                data = p.stdout.read(want + 1)
                if len(data) == want and p.wait() == 0:
                    return data
            p.kill()
        if attempt + 1 < tries:
            time.sleep(min(60, 2 ** attempt))
    sys.exit(f"{name}: range {start}-{end} failed after {tries} tries")


def sizes():
    p = subprocess.run(["curl", "-sSfL", f"https://zenodo.org/api/records/{RECORD}"],
                       capture_output=True, check=True)
    return {f["key"]: f["size"] for f in json.loads(p.stdout)["files"]}


def fetch(name, ranges, pool):
    """Download (path, start, size) ranges of an archive in PIECE-sized parts."""
    with ExitStack() as pending:
        jobs = []
        for path, start, size in ranges:
            path.parent.mkdir(parents=True, exist_ok=True)
            part = pending.enter_context(staged(path))
            with open(part, "wb") as fh:
                fh.truncate(size)
            for off in range(0, size, PIECE):
                jobs.append((part, off, start + off, min(size, off + PIECE) - off))
        fetch_parts(name, jobs, pool)


def fetch_parts(name, jobs, pool):
    def one(job):
        part, off, at, n = job
        data = get_range(name, at, at + n - 1)
        with open(part, "r+b") as fh:
            fh.seek(off)
            fh.write(data)
        return n

    done, t0, total = 0, time.time(), sum(j[3] for j in jobs)
    for n in pool.map(one, jobs):
        done += n
        if done == total or done // (1 << 30) != (done - n) // (1 << 30):
            rate = done / 1e6 / max(time.time() - t0, 1e-9)
            log(f"{name}: {done / 1e9:.1f} of {total / 1e9:.1f} GB, {rate:.1f} MB/s")


def header(h):
    """Decode one block, checking its checksum and including any ustar prefix."""
    try:
        member = tarfile.TarInfo.frombuf(h, "utf-8", "strict")
    except tarfile.EOFHeaderError:
        return "", 0
    except tarfile.HeaderError as exc:
        sys.exit(f"invalid tar header: {exc}")
    if member.size < 0:
        sys.exit("negative tar member size")
    return member.name, member.size


@contextmanager
def staged(path):
    """Publish a single closed file only after the write succeeds."""
    with TemporaryDirectory(dir=path.parent) as tmp:
        part = Path(tmp) / path.name
        yield part
        os.replace(part, path)


def tar_index(name, out):
    """Every member's [name, data offset, size], by walking the headers."""
    path = out / f"{name}.index.json"
    if path.exists():
        return json.loads(path.read_text())
    index, off = [], 0
    while True:
        member, size = header(get_range(name, off, off + 511))
        if not member:
            break
        index.append([member, off + 512, size])
        if len(index) % 50 == 0:
            log(f"{name}: indexed {len(index)} members")
        off += 512 + (size + 511) // 512 * 512
    with staged(path) as part:
        part.write_text(json.dumps(index))
    return index


def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for block in iter(lambda: fh.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def finish(key, archive, days, saved, out):
    # 24 hourly members per day in every archive (dataset README).
    short = {d: n for d in days if (n := sum(m.startswith(d + "/") for m in saved)) != 24}
    if short:
        sys.exit(f"{key}: members per day are not 24: {short}")
    manifest = json.dumps({
        "source": {"doi": f"10.5281/zenodo.{RECORD}", "license": "CC-BY-4.0", "archive": archive},
        "days": days,
        "members": saved,
    }, indent=1, sort_keys=True) + "\n"
    with staged(out / f"{key}.manifest.json") as part:
        part.write_text(manifest)
    log(f"{key}: done, {len(saved)} members")


def has_size(path, size):
    try:
        return path.stat().st_size == size
    except FileNotFoundError:
        return False


def expected_members(key, days):
    for day in days:
        if len(day) != 8 or not day.isascii() or not day.isdigit():
            sys.exit(f"expected YYYYMMDD, got {day!r}")
    if key in XZ:
        pattern = key.split("_")[0] + "_{:02}.data.gz"
    else:
        pattern = "ex{}.gz" if key == "book_diffs" else "{}.gz"
    return {f"{day}/{pattern.format(hour)}" for day in days for hour in range(24)}


def complete(key, days, out):
    """Check the requested hours before spending time on metadata or ranges."""
    root = out / ("orders" if key in XZ else key)
    expected = expected_members(key, days)
    try:
        manifest = json.loads((out / f"{key}.manifest.json").read_text())
        if manifest["days"] != days or set(manifest["members"]) != expected:
            return False
        for name in expected:
            size = manifest["members"][name]["bytes"]
            if size <= 0 or not has_size(root / name, size):
                return False
    except (FileNotFoundError, ValueError, KeyError, TypeError):
        return False
    log(f"{key}: already complete")
    return True


def mirror_tar(key, days, out, pool):
    archive = TARS[key]
    chosen = [(m, start, size) for m, start, size in tar_index(archive, out)
              if m.partition("/")[0] in days and m.partition("/")[2]]
    expected = expected_members(key, days)
    if (len(chosen) != len(expected) or {m for m, _, _ in chosen} != expected
            or any(size <= 0 for _, _, size in chosen)):
        sys.exit(f"{key}: expected one member per requested hour")
    todo = [(out / key / m, start, size) for m, start, size in chosen
            if not has_size(out / key / m, size)]
    fetch(archive, todo, pool)
    saved = {m: {"bytes": size, "sha256": sha(out / key / m)} for m, _, size in chosen}
    finish(key, archive, days, saved, out)


def mirror_xz(key, days, out, pool, total):
    archive = XZ[key]
    local = out / archive
    if not has_size(local, total):
        fetch(archive, [(local, 0, total)], pool)
    log(f"{key}: extracting the chosen days")
    saved = {}
    try:
        source = open(local, "rb")
    except FileNotFoundError:
        # A peer can finish and remove our shared download before we open it.
        if complete(key, days, out):
            return
        fetch(archive, [(local, 0, total)], pool)
        source = open(local, "rb")
    with source as src:
        chunks = xz_chunks(src)
        buf = bytearray()

        def take(n, sink=None, h=None):
            while n:
                if not buf:
                    buf.extend(next(chunks, b""))
                    if not buf:
                        sys.exit(f"{key}: archive ends inside a member")
                k = min(n, len(buf))
                if sink:
                    chunk = buf[:k]
                    sink.write(chunk)
                    h.update(chunk)
                del buf[:k]
                n -= k

        last = max(days)
        while True:
            while len(buf) < 512:
                chunk = next(chunks, None)
                if chunk is None:
                    break
                buf.extend(chunk)
            if not buf:
                break
            if len(buf) < 512:
                sys.exit(f"{key}: archive ends inside a tar header")
            m, size = header(bytes(buf[:512]))
            del buf[:512]
            if not m:
                break
            padded = (size + 511) // 512 * 512
            date, _, base = m.partition("/")
            if date > last:
                break  # members come day by day, in date order
            if base and date in days and "_rejected" not in base:
                if size <= 0 or m in saved or m not in expected_members(key, [date]):
                    sys.exit(f"{key}: unexpected or duplicate order member {m!r}")
                path = out / "orders" / m
                path.parent.mkdir(parents=True, exist_ok=True)
                h = hashlib.sha256()
                with staged(path) as part:
                    with open(part, "wb") as fh:
                        take(size, fh, h)
                    take(padded - size)
                saved[m] = {"bytes": size, "sha256": h.hexdigest()}
            else:
                take(padded)
    finish(key, archive, days, saved, out)
    local.unlink(missing_ok=True)


def xz_chunks(src):
    """Follow even padded XZ streams, bounding the decoded bytes per read."""
    decoder = lzma.LZMADecompressor()
    padding = 0
    for chunk in iter(lambda: src.read(1 << 16), b""):
        while chunk:
            if decoder.eof:
                rest = chunk.lstrip(b"\0")
                padding += len(chunk) - len(rest)
                if not rest:
                    break
                if padding % 4:
                    sys.exit("invalid XZ stream padding")
                padding = 0
                chunk = rest
                decoder = lzma.LZMADecompressor()
            while True:
                out = decoder.decompress(chunk, max_length=1 << 18)
                if out:
                    yield out
                if decoder.eof or decoder.needs_input:
                    break
                chunk = b""
            chunk = decoder.unused_data
    if not decoder.eof or padding % 4:
        sys.exit("incomplete XZ stream")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--days", help="comma-separated YYYYMMDD")
    ap.add_argument("--plan", action="store_true", help="the M9 sample days")
    ap.add_argument("--only", help="comma-separated: " + ",".join([*TARS, *XZ]))
    ap.add_argument("--connections", type=int, default=24)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()
    if a.only is not None:
        for key in a.only.split(","):
            if key not in TARS and key not in XZ:
                ap.error(f"unknown archive {key!r} in --only")
    if bool(a.days) == a.plan:
        sys.exit("give exactly one of --days and --plan")
    days = sorted(PLAN_DAYS if a.plan else a.days.split(","))
    keys = a.only.split(",") if a.only else [*TARS, *XZ]
    a.out.mkdir(parents=True, exist_ok=True)
    keys = [k for k in dict.fromkeys(keys) if not complete(k, days, a.out)]
    total = sizes() if any(k in XZ for k in keys) else {}
    with ThreadPoolExecutor(a.connections) as pool:
        # The tar header walks are slow but light: they run beside the xz
        # downloads, which go one archive at a time.
        walkers = [threading.Thread(target=tar_index, args=(TARS[k], a.out))
                   for k in keys if k in TARS]
        for w in walkers:
            w.start()
        for k in keys:
            if k in XZ:
                mirror_xz(k, days, a.out, pool, total[XZ[k]])
        for w in walkers:
            w.join()
        for k in keys:
            if k in TARS:
                mirror_tar(k, days, a.out, pool)


if __name__ == "__main__":
    main()
