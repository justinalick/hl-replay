#!/usr/bin/env python3
"""Rerun the cancel-first and priority-rule studies over the M9 sample with
every block taken as one sorted run (docs/sorted-labels-plan.md), from the
mirror written by scripts/mirror_oxford.py, at the lowest CPU priority.

    python3 scripts/sorted_labels_run.py <mirror dir> <out dir> [--jobs 4]

Each coin-hour of docs/m9-hours.tsv with status ok is extracted once into a
temporary directory, its SHA-256 values are checked against the ones M9
recorded, and the sums of examples/study_sums and examples/priority_sums,
both with --one-run, are written to <out>/m9/<name>.json and
<out>/m16/<name>.json. A result is written only when its program succeeds.
An hour that fails is appended to <out>/failed.txt with its error; run the
script again to retry it. Hours already done are skipped, but only when
<out>/run_manifest.json matches this commit, these binaries and this mirror.
"""

import argparse
import csv
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
STUDIES = {"m9": "study_sums", "m16": "priority_sums"}
PARTS = {"book_diffs_sha256": "book_diffs.jsonl.gz", "order_statuses_sha256": "order_statuses.bin.gz",
         "trades_sha256": "trades.jsonl.gz"}


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def git(*args):
    return subprocess.check_output(["git", "-C", str(REPO), *args], text=True).strip()


def tail(text):
    lines = [x for x in text.strip().splitlines() if x.strip()]
    return lines[-1] if lines else "no message"


def write(path, text):
    """Put a whole file in place, or none."""
    part = path.with_suffix(".part")
    part.write_text(text)
    os.replace(part, path)


def one(row, bins, a):
    coin, day, hour = row["coin"], row["date"], int(row["hour"])
    name = f"{coin}_{day}_{hour:02d}"
    todo = {d: b for d, b in STUDIES.items() if not (a.out / d / f"{name}.json").exists()}
    if not todo:
        return name, None
    with tempfile.TemporaryDirectory(dir=a.out, prefix="tmp_") as tmp:
        r = subprocess.run(
            [sys.executable, str(REPO / "scripts/extract_oxford_fixture.py"), "--fast", "--mirror", str(a.mirror),
             "--coin", coin, "--date", day, "--hour", str(hour), "--seconds", "3590", "--out", tmp],
            capture_output=True, text=True, check=False)
        if r.returncode:
            return name, "extract: " + tail(r.stderr)
        files = {k: Path(tmp) / f"{coin.lower()}_{day}_{hour:02d}_{v}" for k, v in PARTS.items()}
        for k, p in files.items():
            if sha256(p) != row[k]:
                return name, f"{p.name}: not the file the first run read"
        for d, b in todo.items():
            r = subprocess.run([str(bins / b), *map(str, files.values()), coin, name, "--one-run"],
                               capture_output=True, text=True, check=False)
            if r.returncode:
                return name, f"{b}: " + tail(r.stderr)
            write(a.out / d / f"{name}.json", r.stdout)
    return name, None


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("mirror", type=Path)
    ap.add_argument("out", type=Path)
    ap.add_argument("--jobs", type=int, default=4)
    ap.add_argument("--limit", type=int, help="stop after this many hours of the list (a trial run)")
    a = ap.parse_args()
    os.nice(19)
    a.mirror, a.out = a.mirror.resolve(), a.out.resolve()
    if git("status", "--porcelain", "--untracked-files=no"):
        sys.exit("refusing to run: the work tree has uncommitted changes")
    subprocess.run(["cargo", "build", "--release", "--manifest-path", str(REPO / "Cargo.toml"),
                    *(x for b in STUDIES.values() for x in ("--example", b))], check=True)
    bins = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target")) / "release/examples"
    manifest = json.dumps({
        "git_commit": git("rev-parse", "HEAD"),
        "git_tree": git("rev-parse", "HEAD^{tree}"),
        "binaries_sha256": {b: sha256(bins / b) for b in STUDIES.values()},
        "mirror_manifest_sha256": sha256(a.mirror / "book_diffs.manifest.json"),
        "options": "--one-run",
    }, indent=1, sort_keys=True) + "\n"
    for d in STUDIES:
        (a.out / d).mkdir(parents=True, exist_ok=True)
    m = a.out / "run_manifest.json"
    if m.exists():
        if m.read_text() != manifest:
            sys.exit(f"refusing to resume: {m} was written by other code or inputs; use a fresh out dir")
    elif any(p.suffix == ".json" for d in STUDIES for p in (a.out / d).iterdir()):
        sys.exit(f"refusing to run: {a.out} holds results but no run_manifest.json")
    else:
        write(m, manifest)
    with open(REPO / "docs/m9-hours.tsv") as fh:
        # BTC hours are the largest and come first, so the tail is short.
        rows = [r for r in csv.DictReader(fh, delimiter="\t") if r["status"] == "ok"][:a.limit]
    t0, failed = time.time(), 0
    with ThreadPoolExecutor(a.jobs) as pool:
        for n, f in enumerate(as_completed([pool.submit(one, r, bins, a) for r in rows]), 1):
            name, error = f.result()
            if error:
                failed += 1
                with open(a.out / "failed.txt", "a") as fh:
                    fh.write(f"{name} {error}\n")
            print(f"{n}/{len(rows)} {name} {error or 'done'} ({time.time() - t0:.0f} s)", flush=True)
    print(f"finished: {len(rows) - failed} of {len(rows)} hours, {failed} failed")
    sys.exit(failed > 0)


if __name__ == "__main__":
    main()
