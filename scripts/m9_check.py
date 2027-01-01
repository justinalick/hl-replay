#!/usr/bin/env python3
"""Check an M9 rerun against the committed record.

    m9_check.py <hours.tsv> <manifests dir> <expected results.json> <new results.json>
    m9_check.py --results <expected results.json> <new results.json>     # check 2 only

1. Every coin-hour that docs/m9-hours.tsv marks `ok` has a manifest whose three
   extract SHA-256s match the list, and no other hour has one.
2. Every number in the new results equals the committed one to 1e-9 relative
   (the bootstrap is seeded, so only floating-point summation order differs).
Exits non-zero on the first difference.
"""

import json
import math
import sys
from pathlib import Path


def check_hours(tsv, manifests):
    rows = [line.split("\t") for line in Path(tsv).read_text().splitlines()[1:]]
    ok = {f"{r[0]}_{r[1]}_{int(r[2]):02d}": r[4:7] for r in rows if r[3] == "ok"}
    have = {p.stem: p for p in Path(manifests).glob("*.json")}
    extra = sorted(set(have) - set(ok))
    missing = sorted(set(ok) - set(have))
    if extra or missing:
        sys.exit(f"hours differ from the list: extra {extra[:5]}, missing {missing[:5]}")
    for name, want in ok.items():
        m = json.loads(have[name].read_text())
        got = [m[k]["sha256"] for k in ("book_diffs", "order_statuses", "trades")]
        if got != want:
            sys.exit(f"{name}: extract SHA-256 differs from docs/m9-hours.tsv")
    print(f"{len(ok)} coin-hours: every extract SHA-256 matches")


def same(a, b, path="$"):
    if isinstance(a, dict) and isinstance(b, dict):
        if a.keys() != b.keys():
            sys.exit(f"{path}: keys differ")
        for k in a:
            same(a[k], b[k], f"{path}.{k}")
    elif isinstance(a, list) and isinstance(b, list):
        if len(a) != len(b):
            sys.exit(f"{path}: lengths differ")
        for i, (x, y) in enumerate(zip(a, b)):
            same(x, y, f"{path}[{i}]")
    elif type(a) is bool or type(b) is bool:
        if a is not b:
            sys.exit(f"{path}: {a!r} != {b!r}")
    elif isinstance(a, float) or isinstance(b, float):
        if not all(isinstance(v, (int, float)) and math.isfinite(v) for v in (a, b)):
            sys.exit(f"{path}: expected finite numbers, got {a!r} and {b!r}")
        if not math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-12):
            sys.exit(f"{path}: {a} != {b}")
    elif a != b:
        sys.exit(f"{path}: {a!r} != {b!r}")


def main():
    if sys.argv[1] == "--results":
        expected, new = sys.argv[2:4]
    else:
        tsv, manifests, expected, new = sys.argv[1:5]
        check_hours(tsv, manifests)
    same(json.loads(Path(expected).read_text()), json.loads(Path(new).read_text()))
    print(f"results match {expected}")


if __name__ == "__main__":
    main()
