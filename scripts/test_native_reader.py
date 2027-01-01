"""Check a Rust HGB1 stream against raw SOL maker rows and the C++ reader."""

import gzip
import json
import struct
import subprocess
import sys
from decimal import Decimal
from pathlib import Path


def check_reader(reader, wire, expected):
    # Even a complete stream ends with a terminal EOF, never a clean resume.
    result = subprocess.run(
        [reader], input=wire, capture_output=True, timeout=30, check=False
    )
    assert result.returncode == 1, result.stderr
    assert result.stdout == expected


def main(producer, reader):
    wire = subprocess.check_output([producer, "--stream"], timeout=90)
    root = Path(__file__).resolve().parents[1] / "tests/fixtures/node"
    output = bytearray()
    offset = 0
    executions = 0
    with gzip.open(root / "sol_1260150001_1260160000_node_fills.jsonl.gz") as rows:
        for height, line in enumerate(rows, 1260150001):
            row = json.loads(line)
            header = struct.unpack_from("<I4sQQQQIIBBBBI", wire, offset)
            size, magic, rev, h, _, verified, px, sz, name, bids, asks, flags, count = header
            assert (magic, rev, px, sz, name, flags) == (b"HGB1", 1, 4, 2, 3, 0)
            assert h == row["block_number"] == height and verified <= h
            assert size == 52 + name + 20 * (bids + asks) + 25 * count
            assert wire[offset + 56 : offset + 59] == b"SOL"
            offset += 4 + size
            actual = list(struct.iter_unpack("<QBqQ", wire[offset - 25 * count : offset]))
            expected = [
                (f["oid"], f["side"] == "A", Decimal(f["px"]) * 10000, Decimal(f["sz"]) * 100)
                for _, f in row["events"]
                if f["coin"] == "SOL" and not f["crossed"]
            ]
            assert actual == expected, (h, actual, expected)
            executions += count
            output.extend(f"SOL {h} {bids} {asks} {count}\n".encode())
    assert (height, executions, offset) == (1260160000, 931, len(wire))
    check_reader(reader, wire, output)

    def frame(height, time=100, checkpoint=8, symbol=b"SOL", lots=1, bids=(), asks=(), orders=1):
        header = struct.pack(
            "<4sQQQQIIBBBBI", b"HGB1", 1, height, time, checkpoint, 4, 2,
            len(symbol), len(bids), len(asks), 0, 1,
        )
        depth = b"".join(struct.pack("<qQI", price, 2, orders) for price in bids + asks)
        body = header + symbol + depth + struct.pack("<QBqQ", 42, 1, 10, lots)
        return struct.pack("<I", len(body)) + body

    # Both ladders must be strictly best first, including signed prices.
    valid = frame(10, bids=(-1, -(1 << 63)), asks=(0, (1 << 63) - 1))
    check_reader(reader, valid, b"SOL 10 2 2 1\n")
    for bad in [
        frame(11, bids=(2,), orders=0), frame(11, asks=(2,), orders=0),
        frame(11, bids=(2, 3)), frame(11, bids=(2, 2)),
        frame(11, asks=(2, 1)), frame(11, asks=(2, 2)),
        frame(12), frame(11, time=99), frame(11, checkpoint=7),
        frame(11, checkpoint=12), frame(11, lots=0), frame(11)[:-1],
    ]:
        check_reader(reader, frame(10) + bad, b"SOL 10 0 0 1\n")
    for symbol in [b"\xff", b"\xe0\x80\x80", b"\xed\xa0\x80", b"\xf4\x90\x80\x80", b"\xc2"]:
        check_reader(reader, frame(10, symbol=symbol), b"")
    print("10,000 blocks, 931 maker executions and invalid-stream checks passed")


if __name__ == "__main__":
    main(*sys.argv[1:])
