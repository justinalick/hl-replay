#!/usr/bin/env python3
"""Copy the Oxford L4 members for chosen days to a local directory, one pass per archive.

Source: Albers, Cucuringu, Howison, Shestopaloff, Zenodo record 18184441,
doi:10.5281/zenodo.18184441, CC BY 4.0. The members are saved byte for byte,
unchanged; nothing here is meant to be committed or redistributed.

Zenodo is slow to seek (a range request can wait most of a minute before its
first byte), and the order status archives are xz streams that cannot be
seeked at all. So each archive is read once, front to back, and every member
whose name starts with a chosen date is written out:

    <out>/book_diffs/<date>/ex<H>.gz        all coins, as in the archive
    <out>/orders/<date>/<coin>_<HH>.data.gz  accepted orders only
    <out>/trades/<date>/<H>.gz               all coins, as in the archive

Every saved member's SHA-256 goes into <out>/<archive>.manifest.json, which
is written last, so an archive with a manifest is complete and is skipped on
a rerun. Streams that fail are retried from the start (there is no resume
inside an xz stream). Requires Python 3.9+ and curl.

    scripts/mirror_oxford.py --days 20251202,20251209 --out /data/oxford
    scripts/mirror_oxford.py --plan --out /data/oxford     # the M9 sample
"""

import argparse
import hashlib
import json
import lzma
import os
import subprocess
import sys
import threading
import time
from pathlib import Path

BASE = "https://zenodo.org/api/records/18184441/files/"
# docs/m9-analysis-plan.md, section 2: the 10 lowest SHA-256 ranks.
PLAN_DAYS = [
    "20251202", "20251209", "20251211", "20251212", "20251214",
    "20251218", "20251221", "20251226", "20251230", "20251231",
]
ARCHIVES = {
    "book_diffs": "book_diffs_202512.tar",
    "btc_orders": "btc_orders_202512.tar.xz",
    "eth_orders": "eth_orders_202512.tar.xz",
    "sol_orders": "sol_orders_202512.tar.xz",
    "trades": "trades_2025_12.tar",
}
CHUNK = 1 << 20


class Stream:
    """A whole remote file as a byte stream, xz-decoded if it ends in .xz."""

    def __init__(self, name, limit_rate=None):
        cmd = ["curl", "-sSfL", "--retry", "5", "--speed-limit", "1000", "--speed-time", "300"]
        if limit_rate:
            cmd += ["--limit-rate", limit_rate]
        self.p = subprocess.Popen(
            cmd + [BASE + name + "/content"],
            stdout=subprocess.PIPE,
        )
        self.xz = lzma.LZMADecompressor() if name.endswith(".xz") else None
        self.buf = bytearray()
        self.raw_bytes = 0

    def _fill(self, n):
        while len(self.buf) < n:
            chunk = self.p.stdout.read(CHUNK)
            if not chunk:
                return False
            self.raw_bytes += len(chunk)
            self.buf += self.xz.decompress(chunk) if self.xz else chunk
        return True

    def read(self, n):
        if not self._fill(n):
            raise EOFError(f"stream ended {n - len(self.buf)} bytes short")
        out = bytes(self.buf[:n])
        del self.buf[:n]
        return out

    def skip(self, n):
        while n:
            if not self.buf and not self._fill(1):
                raise EOFError("stream ended inside a member")
            k = min(n, len(self.buf))
            del self.buf[:k]
            n -= k

    def close(self):
        self.p.kill()
        self.p.wait()


def header(h):
    name = h[:100].rstrip(b"\0").decode()
    size = int(h[124:136].rstrip(b"\0 ") or b"0", 8)
    return name, size


def wanted(key, name, days):
    date, _, base = name.partition("/")
    if date not in days or not base:
        return False
    if key.endswith("_orders"):
        return "_rejected" not in base
    return True


def mirror(key, days, out, log, limit_rate=None):
    archive = ARCHIVES[key]
    manifest = out / f"{key}.manifest.json"
    if manifest.exists():
        log(f"{key}: already complete")
        return
    subdir = "orders" if key.endswith("_orders") else key
    last = max(days)
    for attempt in range(1, 6):
        s = Stream(archive, limit_rate)
        saved = {}
        try:
            seen_last = False
            while True:
                name, size = header(s.read(512))
                if not name:
                    break
                padded = (size + 511) // 512 * 512
                date = name.partition("/")[0]
                # Archives are grouped by day in date order; past the last
                # chosen day there is nothing left to keep.
                if seen_last and date > last:
                    break
                seen_last |= date == last
                if size and wanted(key, name, days):
                    path = out / subdir / name
                    path.parent.mkdir(parents=True, exist_ok=True)
                    h = hashlib.sha256()
                    tmp = path.with_suffix(path.suffix + ".part")
                    with open(tmp, "wb") as fh:
                        left = size
                        while left:
                            block = s.read(min(left, CHUNK))
                            fh.write(block)
                            h.update(block)
                            left -= len(block)
                    os.replace(tmp, path)
                    s.skip(padded - size)
                    saved[name] = {"bytes": size, "sha256": h.hexdigest()}
                    log(f"{key}: {name} {size} bytes ({s.raw_bytes / 1e9:.1f} GB read)")
                else:
                    s.skip(padded)
            s.close()
        except (EOFError, lzma.LZMAError) as e:
            s.close()
            log(f"{key}: attempt {attempt} failed after {s.raw_bytes / 1e9:.1f} GB: {e}")
            time.sleep(60 * attempt)
            continue
        # 24 hourly members per day in every archive (dataset README).
        short = {d: n for d in days
                 if (n := sum(m.startswith(d + "/") for m in saved)) != 24}
        if short:
            sys.exit(f"{key}: members per day are not 24: {short}")
        manifest.write_text(json.dumps({
            "source": {"doi": "10.5281/zenodo.18184441", "license": "CC-BY-4.0", "archive": archive},
            "days": days,
            "members": saved,
        }, indent=1, sort_keys=True) + "\n")
        log(f"{key}: done, {len(saved)} members")
        return
    sys.exit(f"{key}: gave up after 5 attempts")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--days", help="comma-separated YYYYMMDD")
    ap.add_argument("--plan", action="store_true", help="the M9 sample days")
    ap.add_argument("--only", help="comma-separated archive keys: " + ",".join(ARCHIVES))
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--limit-rate", help="per-archive curl --limit-rate, e.g. 2M")
    a = ap.parse_args()
    if bool(a.days) == a.plan:
        sys.exit("give exactly one of --days and --plan")
    days = sorted(PLAN_DAYS if a.plan else a.days.split(","))
    keys = a.only.split(",") if a.only else list(ARCHIVES)
    a.out.mkdir(parents=True, exist_ok=True)
    lock = threading.Lock()

    def log(msg):
        with lock:
            print(time.strftime("%H:%M:%S"), msg, flush=True)

    errors = []

    def run(key):
        try:
            mirror(key, days, a.out, log, a.limit_rate)
        except SystemExit as e:
            errors.append(str(e))
            log(str(e))

    threads = [threading.Thread(target=run, args=(k,)) for k in keys]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    if errors:
        sys.exit("; ".join(errors))


if __name__ == "__main__":
    main()
