"""Build one shareable archive from a private node recording.

    python3 scripts/build_dataset.py RECORDING OUT --market BTC --market ETH \
        --from 1260140000 --to 1260230000 --day 2026-12-16

RECORDING is a node recording directory: the node's hourly files compressed
with zstd (`diffs_*.jsonl.zst`, `fills_*.jsonl.zst`, `statuses_*.jsonl.zst`)
and its L4 checkpoints `l4_abci_<height>.json.zst`. For each market it writes
`OUT/<slug>-<day>/` in the layout `hyperghost.NodeReplay.from_node_dir` reads:
one file per stream per checkpoint interval and one file per checkpoint,
gzip -9 with no timestamps so a rebuild is byte-identical.

Every address becomes a pseudonym `0x000...N`, numbered by first appearance,
with one numbering per archive (market and day), so the same pseudonym in two
archives is not the same trader (matching fills to public trades still links
them: docs/dataset.md). The fields `hash`, `cloid` and `builder` are
dropped everywhere; `startPosition`, `closedPnl`, `dir` and `builderFee` are
dropped from fills, because a position history fingerprints its owner. The
script then refuses to finish if any 40-hex address or 64-hex hash is left.
It refuses to start without two private lists, kept out of git: markets
never to publish (`HL_DATASET_EXCLUDE`, matched ignoring case; a name
without a dex prefix matches it in every dex) and addresses never to
publish (`HL_DATASET_EXCLUDE_ADDRESSES`): any event of one of them, in any
market, fails the build.
Pseudonymized is not anonymized: see docs/dataset.md.

It needs the `zstd` command. It never reads the network.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ADDR = re.compile(r"^0x[0-9a-fA-F]{40}$")
LEAK = re.compile(rb"0x[0-9a-fA-F]{40}")
HASH = re.compile(rb"[0-9a-fA-F]{64}")
DROP = {"hash", "cloid", "builder"}
DROP_FILL = {"startPosition", "closedPnl", "dir", "builderFee"}
STREAMS = (
    ("diffs", "node_raw_book_diffs"),
    ("fills", "node_fills"),
    ("statuses", "node_order_statuses"),
)
INTERVAL = 10_000
# Markets that must never be published: a private list, kept out of git,
# because naming them would say which markets the maintainer trades.
EXCLUDE_ENV = "HL_DATASET_EXCLUDE"
# Addresses whose orders must never be published, in any market: a private
# list, kept out of git. Any event of one of them fails the build.
EXCLUDE_ADDR_ENV = "HL_DATASET_EXCLUDE_ADDRESSES"


def _env_list(name: str, what: str) -> set[str]:
    raw = os.environ.get(name)
    if raw is None:
        raise SystemExit(f"set {name} to the comma-separated {what} that must never be "
                         f"published (an empty string if there are none): docs/dataset.md")
    return {m.strip().casefold() for m in raw.split(",") if m.strip()}


def excluded() -> set[str]:
    return _env_list(EXCLUDE_ENV, "markets")


def excluded_addresses() -> set[str]:
    out = _env_list(EXCLUDE_ADDR_ENV, "addresses")
    bad = sorted(a for a in out if not ADDR.match(a))
    if bad:
        raise SystemExit(f"{EXCLUDE_ADDR_ENV}: {len(bad)} entries are not 0x addresses of 40 hex digits")
    return out


def market_excluded(coin: str, never: set[str]) -> bool:
    """Whether ``coin`` is on the list, ignoring case. An entry without a
    dex prefix matches the market in every dex (``token`` matches
    ``dex:TOKEN``); an entry with one matches only that dex."""
    c = coin.casefold()
    return c in never or c.rsplit(":", 1)[-1] in {m for m in never if ":" not in m}


class Pseudonyms:
    def __init__(self, never: frozenset[str] = frozenset()):
        self.map: dict[str, str] = {}
        self.never = never

    def __call__(self, a: str) -> str:
        a = a.lower()
        if a in self.never:
            raise SystemExit(f"an address on the {EXCLUDE_ADDR_ENV} list appears in the recording "
                             "window: this archive is never published")
        p = self.map.get(a)
        if p is None:
            p = self.map[a] = "0x%040x" % (len(self.map) + 1)
        return p


def scrub(x, ps, drop=DROP):
    if isinstance(x, dict):
        return {k: scrub(v, ps) for k, v in x.items() if k not in drop}
    if isinstance(x, list):
        return [scrub(v, ps) for v in x]
    if isinstance(x, str) and ADDR.match(x):
        return ps(x)
    return x


def coin_of(stream, e):
    if stream == "diffs":
        return e["coin"]
    if stream == "fills":
        return e[1]["coin"]
    return e["order"]["coin"]


def scrub_event(stream, e, ps):
    if stream == "fills":
        user, body = e
        return [scrub(user, ps), scrub(body, ps, DROP | DROP_FILL)]
    return scrub(e, ps)


def slug(coin):
    return coin.replace(":", "")


class GzOut:
    def __init__(self, path: Path):
        self.path = path
        self.raw = open(path, "wb")
        self.gz = gzip.GzipFile(filename="", mode="wb", fileobj=self.raw, compresslevel=9, mtime=0)
        self.blocks = 0
        self.events = 0

    def line(self, s: bytes):
        self.gz.write(s + b"\n")

    def close(self):
        self.gz.close()
        self.raw.close()


def hour_files(rec: Path, stream: str):
    def key(p):
        m = re.search(r"_(\d{8})_(\d+)\.jsonl\.zst$", p.name)
        return (m.group(1), int(m.group(2))) if m else (p.name, 0)

    return sorted(rec.glob(f"{stream}_*.jsonl.zst"), key=key)


# Standard node header. Fall back to parsing other layouts in full.
_BLOCK_HEADER = re.compile(
    rb'^\{\s*"local_time":\s*"[^"\\]*",\s*"block_time":\s*"[^"\\]*",\s*"block_number":\s*(\d+)\s*,'
)


def lines(rec, stream, lo, hi):
    """Yield parsed lines with lo < block_number <= hi, in order, once each."""
    last = lo
    stamps = bytearray()
    for f in hour_files(rec, stream):
        p = subprocess.Popen(["zstd", "-dcq", str(f)], stdout=subprocess.PIPE)
        try:
            for raw in p.stdout:
                header = _BLOCK_HEADER.match(raw)
                if header and not lo < int(header[1]) <= hi and raw.endswith(b"\n"):
                    continue
                try:
                    d = json.loads(raw)
                except (json.JSONDecodeError, UnicodeDecodeError) as exc:
                    # A snapshot of a live hour can end mid-write. Only a
                    # trailing fragment after the requested window is optional.
                    if last == hi and not raw.endswith(b"\n"):
                        continue
                    raise SystemExit(f"{f.name}: incomplete or invalid JSON row") from exc
                b = d["block_number"]
                if not lo < b <= hi:
                    continue
                # Restart copies can have different local receipt times. Check even
                # later hour files for rewinds without retaining whole event lists.
                payload = json.dumps([d["block_time"], d["events"]], sort_keys=True, separators=(",", ":"))
                stamp = hashlib.sha256(payload.encode()).digest()
                if b <= last:
                    offset = (b - lo - 1) * len(stamp)
                    if stamps[offset:offset + len(stamp)] != stamp:
                        raise SystemExit(f"{f.name}: conflicting {stream} copies of block {b}")
                    continue
                if b != last + 1:
                    raise SystemExit(f"{f.name}: block {b} follows {last}: a gap, not publishable")
                stamps.extend(stamp)
                last = b
                yield d
            if p.wait() != 0:
                raise SystemExit(f"{f.name}: zstd decompression failed")
        finally:
            p.stdout.close()
            if p.poll() is None:
                p.kill()
                p.wait()
    if last != hi:
        raise SystemExit(f"{stream}: the recording stops at block {last}, before {hi}")


def build(rec: Path, out: Path, coins, lo, hi, day):
    never = excluded()
    never_addr = frozenset(excluded_addresses())
    for c in coins:
        if market_excluded(c, never):
            raise SystemExit(f"{c} is on the {EXCLUDE_ENV} list and is never published")
    if lo % INTERVAL or hi % INTERVAL or hi <= lo:
        raise SystemExit("--from and --to must be checkpoint heights (multiples of 10000), from < to")
    dirs = {c: out / f"{slug(c).lower()}-{day}" for c in coins}
    for d in dirs.values():
        d.mkdir(parents=True, exist_ok=False)
    ps = {c: Pseudonyms(never_addr) for c in coins}
    files = {c: [] for c in coins}
    have = {s for s, _ in STREAMS if hour_files(rec, s)}
    for stream, name in STREAMS:
        if stream not in have:
            continue
        writers, start = None, None
        for d in lines(rec, stream, lo, hi):
            b = d["block_number"]
            if writers is None:
                start = b
                end = start + INTERVAL - 1
                writers = {
                    c: GzOut(dirs[c] / f"{slug(c).lower()}_{start}_{end}_{name}.jsonl.gz") for c in coins
                }
            by = {c: [] for c in coins}
            for e in d["events"]:
                c = coin_of(stream, e)
                if c in by:
                    by[c].append(scrub_event(stream, e, ps[c]))
            for c, w in writers.items():
                row = {"local_time": d["local_time"], "block_time": d["block_time"], "block_number": b, "events": by[c]}
                w.line(json.dumps(row, separators=(",", ":")).encode())
                w.blocks += 1
                w.events += len(by[c])
            if b == end:
                for c, w in writers.items():
                    w.close()
                    files[c].append({"stream": stream, "path": w.path.name, "from": start, "to": end,
                                     "blocks": w.blocks, "events": w.events})
                writers = None
        assert writers is None, (stream, "interval left open")
    for h in range(lo, hi + 1, INTERVAL):
        src = rec / f"l4_abci_{h}.json.zst"
        if not src.exists():
            raise SystemExit(f"missing checkpoint {src.name}")
        books = json.loads(subprocess.run(["zstd", "-dcq", str(src)], capture_output=True, check=True).stdout)
        for c in coins:
            keep = [[k, scrub(sides, ps[c])] for k, sides in books if k == c]
            if not keep:
                raise SystemExit(f"checkpoint {h} has no book for {c}")
            p = dirs[c] / f"{slug(c).lower()}_{h}_l4_checkpoint.json.gz"
            w = GzOut(p)
            w.line(json.dumps(keep, separators=(",", ":")).encode())
            w.close()
            files[c].append({"stream": "checkpoint", "path": p.name, "height": h,
                             "orders": sum(len(s) for s in keep[0][1])})
    return dirs, files, ps


def sha256(p: Path):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def leak_scan(path: Path, pseudonyms: int):
    """Fail on any 40-hex address that is not a pseudonym, or any 64-hex string."""
    with gzip.open(path, "rb") as f:
        for no, line in enumerate(f, 1):
            for m in LEAK.finditer(line):
                v = int(m.group(0), 16)
                if not 1 <= v <= pseudonyms:
                    raise SystemExit(f"{path.name} line {no}: an address is left: not publishable")
            if HASH.search(line):
                raise SystemExit(f"{path.name} line {no}: a 64-hex string is left: not publishable")


SZ_DECIMALS = {"BTC": 5, "ETH": 4, "SOL": 2, "xyz:GOLD": 4}


def verify(d: Path, coin: str, files):
    """Replay the archive with hyperghost: every checkpoint must match."""
    import hyperghost

    by = {s: [str(d / f["path"]) for f in files if f["stream"] == s] for s, _ in STREAMS}
    cks = [str(d / f["path"]) for f in files if f["stream"] == "checkpoint"]
    r = hyperghost.NodeReplay(by["diffs"], by["fills"], cks, coin, SZ_DECIMALS[coin],
                             statuses=by["statuses"] or None)
    return {"report": r.report, "checkpoints": len(cks), "hyperghost": hyperghost.__version__}


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("recording", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--market", action="append", required=True)
    ap.add_argument("--from", dest="lo", type=int, required=True)
    ap.add_argument("--to", dest="hi", type=int, required=True)
    ap.add_argument("--day", required=True, help="UTC date of the window, for the directory name")
    ap.add_argument("--no-verify", action="store_true")
    a = ap.parse_args(argv)
    dirs, files, ps = build(a.recording, a.out, a.market, a.lo, a.hi, a.day)
    for c, d in dirs.items():
        n = len(ps[c].map)
        for f in files[c]:
            p = d / f["path"]
            leak_scan(p, n)
            f["bytes"] = p.stat().st_size
            f["sha256"] = sha256(p)
        m = {
            "format": "hyperghost-dataset",
            "version": 1,
            "market": c,
            "day": a.day,
            "from_block": a.lo + 1,
            "to_block": a.hi,
            "sz_decimals": SZ_DECIMALS.get(c),
            "pseudonyms": n,
            "dropped_fields": sorted(DROP) + [f"fills.{k}" for k in sorted(DROP_FILL)],
            "files": files[c],
        }
        if not a.no_verify:
            m["verified"] = verify(d, c, files[c])
        (d / "manifest.json").write_text(json.dumps(m, indent=1) + "\n")
        print(f"{d}: {len(files[c])} files, {n} pseudonyms" + ("" if a.no_verify else ", verified"))


if __name__ == "__main__":
    sys.exit(main())
