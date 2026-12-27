#!/usr/bin/env python3
"""Build python/hl_replay/july2026_index.json from Zenodo record 24563234.

A tar has no index, so finding an hour means walking its headers, one HTTP
request each. This walks them once (about 15,600 requests, two hours at
Zenodo's guest limit of 133 a minute) and keeps the member sizes, from which
hl_replay._july2026 works out the offsets. The hours whose source files end
early come from the dataset's census.json.

    index_july_2026.py WORKDIR            # resumes from WORKDIR/*.tsv
    index_july_2026.py WORKDIR --write    # and writes the index
"""

import json
import re
import sys
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "python" / "hl_replay"))
from _july2026 import BASE, COINS, RECORD, locate  # noqa: E402

ARCHIVES = ["book_diffs_202607.tar", "trades_202607.tar"] + [
    f"{c.lower()}_{kind}_202607.tar" for kind in ("orders", "rejected") for c in COINS]
HOUR = re.compile(r"\./(\d{8})/(?:ex|[a-z]+_)?(\d+)(?:_rejected)?\.(?:data|jsonl)\.xz")


def get(name, byte_range=None):
    headers = {"User-Agent": "hl-replay-data/1"}
    if byte_range:
        headers["Range"] = "bytes=%d-%d" % byte_range
    for _ in range(20):
        try:
            with urllib.request.urlopen(urllib.request.Request(f"{BASE}{name}/content", headers=headers), timeout=60) as r:
                if byte_range and r.status != 206:
                    raise SystemExit(f"{name}: no range support")
                return r.read()
        except urllib.error.HTTPError as e:
            time.sleep(int(e.headers.get("Retry-After") or 15) + 1)
        except OSError:
            time.sleep(5)
    raise SystemExit(f"{name}: gave up")


def walk(name, work):
    """Append `member offset size` lines to work/<name>.tsv until the end."""
    path = work / f"{name}.tsv"
    rows = [ln.split("\t") for ln in path.read_text().splitlines()] if path.exists() else []
    if rows and rows[-1][0] == "end":
        return
    off = 0
    if rows:
        off = int(rows[-1][1]) + 512 + (int(rows[-1][2]) + 511) // 512 * 512
    with path.open("a") as out:
        while True:
            h = get(name, (off, off + 511))
            if not h.strip(b"\0"):
                print("end", off, 0, sep="\t", file=out)
                return
            size = int(h[124:136].rstrip(b"\0 "), 8)
            print(h[:100].rstrip(b"\0").decode(), off, size, sep="\t", file=out, flush=True)
            off += 512 + (size + 511) // 512 * 512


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
        from datetime import datetime
        for day, hour, off, size in found:
            t = datetime.strptime(f"{day}{hour:02d}", "%Y%m%d%H")
            if locate(name, t, idx) != (off, size):
                raise SystemExit(f"{name} {day} {hour}: offset does not follow from the sizes")
    return idx


if __name__ == "__main__":
    work = Path(sys.argv[1])
    work.mkdir(parents=True, exist_ok=True)
    with ThreadPoolExecutor(5) as pool:
        list(pool.map(lambda n: walk(n, work), ARCHIVES))
    if "--write" in sys.argv[2:]:
        out = ROOT / "python" / "hl_replay" / "july2026_index.json"
        out.write_text(json.dumps(build(work), separators=(",", ":")) + "\n")
        print(out, out.stat().st_size, "bytes")
