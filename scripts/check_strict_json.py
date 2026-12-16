#!/usr/bin/env python3
"""Fail if any committed JSON under docs/ holds NaN or Infinity.

Python's json module writes and reads them by default; strict JSON has
neither, and a NaN interval hides that no inference was possible.
"""
import json
import sys
from pathlib import Path


def reject(value):
    raise ValueError(f"non-finite value {value}")


bad = 0
for path in sorted(Path(sys.argv[1] if len(sys.argv) > 1 else "docs").rglob("*.json")):
    try:
        json.loads(path.read_text(), parse_constant=reject)
    except ValueError as e:
        print(f"{path}: {e}")
        bad += 1
sys.exit(1 if bad else 0)
