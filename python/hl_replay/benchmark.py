"""Explore historical volumes or verify a local Oxford inventory."""

import argparse
import csv
import hashlib
import io
import json
import sys
from collections import Counter
from pathlib import Path


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for data in iter(lambda: stream.read(1048576), b""):
            sha.update(data)
    return sha.hexdigest()


def benchmark(kind="csv", *, directory=None):
    """Return embedded reports as text, or a dictionary of verified labels and gaps."""
    files = {"csv": "hourly.csv", "html": "index.html", "inputs": "inputs.csv"}
    if kind in files and directory is None:
        return (Path(__file__).parent / "public_data" / files[kind]).read_text(
            encoding="utf-8"
        )
    if kind != "verify" or not directory or not Path(directory).is_dir():
        raise ValueError("use csv, inputs, html or verify with a directory")
    counts = Counter()
    missing = []
    mismatches = []
    for row in csv.DictReader(io.StringIO(benchmark("inputs"))):
        name = row["extract"]
        try:
            actual = digest(Path(directory) / name)
        except FileNotFoundError:
            missing.append(name)
            continue
        if actual == row["sha256_of_extract"]:
            counts[row["label"]] += 1
        else:
            mismatches.append(name)
    return {
        "schema": 1,
        "expected_hours": 120,
        "complete": sorted(k for k, n in counts.items() if n == 3),
        "missing": missing,
        "mismatches": mismatches,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group(required=True)
    for key in ("html", "csv", "inputs"):
        modes.add_argument("--" + key, action="store_const", const=key, dest="kind")
    modes.add_argument("--verify", type=Path)
    args = parser.parse_args()
    try:
        if args.verify:
            result = benchmark("verify", directory=args.verify)
            print(json.dumps(result))
            return int(bool(result["missing"] or result["mismatches"]))
        sys.stdout.buffer.write(benchmark(args.kind).encode("utf-8"))
        return 0
    except (ValueError, OSError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    sys.exit(main())
