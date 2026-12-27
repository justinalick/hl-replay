#!/usr/bin/env python3
"""Time a one-interval load from an hourly node directory, on synthetic data.

    python3 scripts/bench_window_load.py <work dir> <hyperghost binary>...

Builds a three-hour, three-coin node directory from the public SOL fixture
(tests/fixtures/node), as plain, .gz and .zst files (.zst needs the
`zstandard` module), then times `hyperghost export hftbacktest` of the
fixture's 10,000 blocks with each binary and prints the median and a hash of
the output, which must be the same for every binary.

The data is synthetic. The fixture's blocks sit unchanged in the middle of
the second hour, each with its events repeated as two more coins. Every
other block is a fixture line with a new height and time, and the digits 1-9
of its events permuted, so that the files compress less. An hour is 50,000
blocks and about 570 MB of book diffs. Real hours hold more coins.
"""

import datetime as dt
import gzip
import hashlib
import os
import random
import shutil
import subprocess
import sys
import time

FIXTURE = os.path.join(os.path.dirname(__file__), "..", "tests", "fixtures", "node")
PER_HOUR = 50_000
F0, F1 = 1260150001, 1260160000
H19 = F0 - 25_000
HOURS = {18: H19 - PER_HOUR, 19: H19, 20: H19 + PER_HOUR}
T0 = dt.datetime(2026, 12, 16, 19, 16, 30, 966113)
REPS = 7


def stamp(block, lag=0.0):
    t = T0 + dt.timedelta(seconds=(block - F0) * 0.0708 + lag)
    return t.strftime("%Y-%m-%dT%H:%M:%S.%f") + "000"


def writer(path, ext):
    if ext == ".gz":
        return gzip.open(path, "wb", compresslevel=6)
    if ext == ".zst":
        import zstandard

        return zstandard.ZstdCompressor(level=3, write_checksum=True).stream_writer(open(path, "wb"))
    return open(path, "wb")


def generate(out, ext):
    rng, perm = random.Random(), list("123456789")
    for stream in ("raw_book_diffs", "fills"):
        with gzip.open(f"{FIXTURE}/sol_{F0}_{F1}_node_{stream}.jsonl.gz", "rt") as f:
            src = f.read().splitlines()
        events = []
        for line in src:
            e = line[line.index(',"events":[') + len(',"events":[') : -2]
            if e:
                e = ",".join(e.replace('"coin":"SOL"', f'"coin":"{c}"') for c in ("SOL", "BTC", "ETH"))
            events.append(e)
        day = f"{out}/node_{stream}_by_block/hourly/20261216"
        os.makedirs(day, exist_ok=True)
        for hour, first in HOURS.items():
            with writer(f"{day}/{hour}{ext}", ext) as f:
                for b in range(first, first + PER_HOUR):
                    j = (b - F0) % 10_000
                    if F0 <= b <= F1:
                        head, ev = src[j][: src[j].index(',"events":[')], events[j]
                    else:
                        head = f'{{"local_time":"{stamp(b, 0.21)}","block_time":"{stamp(b)}","block_number":{b}'
                        rng.seed(b)
                        rng.shuffle(perm)
                        ev = events[j].translate(str.maketrans("123456789", "".join(perm)))
                    f.write(f'{head},"events":[{ev}]}}\n'.encode())
    os.makedirs(f"{out}/checkpoints", exist_ok=True)
    for h in (F0 - 1, F1):
        shutil.copy(f"{FIXTURE}/sol_{h}_l4_checkpoint.json.gz", f"{out}/checkpoints/{h}.json.gz")


def run(binary, data, out):
    times, digest = [], None
    for _ in range(REPS):
        shutil.rmtree(out, ignore_errors=True)
        start = time.perf_counter()
        subprocess.run(
            [binary, "export", "hftbacktest", data, "--checkpoints", f"{data}/checkpoints",
             "--market", "SOL=2", "--from", str(F0), "--to", str(F1), "--out", out],
            check=True,
            capture_output=True,
        )
        times.append(time.perf_counter() - start)
        h = hashlib.sha256()
        for name in sorted(os.listdir(out)):
            if name.endswith(".npy"):
                with open(os.path.join(out, name), "rb") as f:
                    h.update(f.read())
        digest = h.hexdigest()[:16]
    times.sort()
    return times[len(times) // 2], times[0], times[-1], digest


def main():
    if len(sys.argv) < 3:
        sys.exit(__doc__)
    work, binaries = sys.argv[1], sys.argv[2:]
    kinds = [("plain", ""), ("gz", ".gz")]
    try:
        import zstandard  # noqa: F401

        kinds.append(("zst", ".zst"))
    except ImportError:
        print("no zstandard module: skipping .zst", file=sys.stderr)
    for name, ext in kinds:
        data = os.path.join(work, name)
        if not os.path.isdir(data):
            generate(data, ext)
        for binary in binaries:
            median, low, high, digest = run(binary, data, os.path.join(work, "out"))
            print(f"{name:5} {binary:40} median {median:5.2f} s  (min {low:.2f}, max {high:.2f})  output {digest}")


if __name__ == "__main__":
    main()
