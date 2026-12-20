"""Reduce M14 twin CSVs in two passes, with a reproducible input inventory.

See docs/queue-value.md. The original reducer remains the numeric reference.
"""

import argparse
from array import array
from bisect import bisect_right
from collections import Counter, defaultdict
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile

import numpy as np

import queue_value as reference
from queue_value_inputs import inventory, read_hour


def sha(data):
    return hashlib.sha256(data).hexdigest()


def identifier(key):
    return "{}_{}_{:02d}".format(*key)


def measure(files):
    depths = defaultdict(lambda: array("q"))
    inputs = {}
    for key in sorted(files):
        rows, _, _, digest = read_hour(key, files[key])
        depths[key[0]].extend(int(row["total"]) for row in rows)
        inputs[identifier(key)] = {"sha256": digest, "twins": len(rows)}
        del rows

    cuts = {}
    for coin, sizes in depths.items():
        if not sizes:
            raise ValueError(f"{coin}: cannot estimate depth terciles without twins")
        # The buffer is no longer needed in its original order. Let NumPy
        # partition it in place using the reference's linear interpolation.
        values = np.frombuffer(sizes, dtype=np.int64)
        cuts[coin] = np.quantile(values, [1 / 3, 2 / 3], overwrite_input=True).tolist()
    return cuts, inputs


def summarize(rows, pxd, szd, cuts):
    """Same cell layout, denominator and accumulation order as queue_value.cmd_sums."""
    cells = np.zeros((2, 3, reference.NB, 3, reference.NF))
    dollars = np.zeros((2, 4, 3, reference.NF))
    # Include missing follow-up in the denominator before dropping unmarked twins.
    counts = Counter((t["instant_ns"], t["side"], reference.band(t)) for t in rows)
    anomalies = dropped = 0
    for t in rows:
        anomalies += int(t["anomalies"])
        outcomes = reference.outcomes(t)
        if outcomes is None:
            dropped += 1
            continue
        side = 0 if t["side"] == "b" else 1
        total = int(t["total"])
        tercile = int(total > cuts[0]) + int(total > cuts[1])
        usd = int(t["ahead"]) * 10.0**-szd * int(t["px"]) * 10.0**-pxd
        bucket = bisect_right(reference.DOLLAR_EDGES, usd)
        band = reference.band(t)
        weight = 1.0 / counts[t["instant_ns"], t["side"], band]
        cell = cells[side, tercile, band]
        dollar = dollars[side, bucket]
        for h, (filled, value) in enumerate(outcomes):
            cell[h] += (weight, weight * filled, weight * value)
            dollar[h] += (1, filled, value)
    return {
        "cells": cells.round(9).tolist(),
        "dollars": dollars.round(9).tolist(),
        "anomalies": anomalies,
        "twins_without_mid": dropped,
    }


def encode(value):
    return json.dumps(value, separators=(",", ":"), sort_keys=True, allow_nan=False).encode()


def write_sums(output, files, cuts, inputs):
    # Stream sorted hour keys directly, retaining only one hour's cell arrays.
    output.write(b'{"hours":{')
    for i, key in enumerate(sorted(files)):
        name = identifier(key)
        rows, pxd, szd, digest = read_hour(key, files[key])
        entry = inputs[name]
        if entry["sha256"] != digest or entry["twins"] != len(rows):
            raise ValueError(f"{files[key]} changed between passes")
        result = summarize(rows, pxd, szd, cuts[key[0]])
        del rows
        entry["twins_without_mid"] = result["twins_without_mid"]
        entry["anomalies"] = result["anomalies"]
        if i:
            output.write(b",")
        output.write(encode(name) + b":" + encode(result))
    output.write(b'},"terciles_lots":' + encode(cuts) + b"}")


def script_hashes():
    names = ("queue_value_stream.py", "queue_value_inputs.py", "queue_value.py", "m9_pooled.py")
    return {name: sha(Path(__file__).with_name(name).read_bytes()) for name in names}


def run(directory, hours, out):
    if os.path.lexists(out):
        raise ValueError(f"{out} already exists, choose a fresh directory")
    scripts = script_hashes()
    sample = hours.read_bytes()
    files = inventory(directory, sample)
    cuts, inputs = measure(files)
    with tempfile.TemporaryDirectory(dir=out.parent, prefix=".queue-value-") as tmp:
        stage = Path(tmp)
        with (stage / "sums.json").open("w+b") as f:
            write_sums(f, files, cuts, inputs)
            f.seek(0)
            sums_digest = hashlib.file_digest(f, "sha256").hexdigest()
        if script_hashes() != scripts or hours.read_bytes() != sample:
            raise ValueError("sample TSV or reducer scripts changed during reduction")
        audit = {
            "version": 1,
            "numpy": np.__version__,
            "python": sys.version.split()[0],
            "hours_sha256": sha(sample),
            "sums_sha256": sums_digest,
            "scripts_sha256": scripts,
            "inputs": inputs,
        }
        (stage / "audit.json").write_bytes(encode(audit))
        if os.path.lexists(out):
            raise ValueError(f"{out} appeared during reduction")
        stage.rename(out)
    return len(inputs)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--hours", type=Path, required=True, help="M9 sample TSV")
    parser.add_argument("--out", type=Path, required=True, help="new directory for sums.json and audit.json")
    args = parser.parse_args()
    try:
        count = run(args.directory, args.hours, args.out)
    except (OSError, ValueError, EOFError) as exc:
        parser.error(str(exc))
    print(f"{count} hours written to {args.out}", file=sys.stderr)


if __name__ == "__main__":
    main()
