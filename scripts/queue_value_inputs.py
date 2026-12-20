"""Validate M14 sample keys and the exact twin CSV emitted by queue_value_twins."""

from __future__ import annotations

import gzip
import hashlib
import io
import math
import re
import zlib
from datetime import date
from pathlib import Path

Key = tuple[str, str, int]
_SCALES = {"BTC": (1, 5), "ETH": (2, 4), "SOL": (4, 2)}
_NAME = re.compile(r"(BTC|ETH|SOL)_([0-9]{8})_([0-9]{1,2})\.csv\.gz")
_META = re.compile(
    r"# coin=(BTC|ETH|SOL) date=([0-9]{8}) hour=([0-9]{1,2}) "
    r"px_decimals=([0-6]) sz_decimals=([0-6])"
)
_COLUMNS = "instant_ns,side,px,ahead,total,back,fill_ns,mid_1s,mid_10s,mid_60s,anomalies"
_FIELDS = _COLUMNS.split(",")
_I64 = 2**63 - 1
_U64 = 2**64 - 1


def inventory(directory: Path, sample: bytes) -> dict[Key, Path]:
    """Match only selected hours, rejecting duplicate keys even across statuses."""
    try:
        lines = sample.decode("utf-8").splitlines()
    except UnicodeDecodeError as exc:
        line = sample.count(b"\n", 0, exc.start) + 1
        raise ValueError(f"sample TSV:{line}: invalid UTF-8") from exc
    fields = lines[0].split("\t") if lines else []
    if len(set(fields)) != len(fields) or not {"coin", "date", "hour", "status"} <= set(fields):
        raise ValueError("sample TSV:1: need distinct columns including coin, date, hour, status")

    seen = {}
    selected = {}
    for line, text in enumerate(lines[1:], 2):
        where = f"sample TSV:{line}"
        values = text.split("\t")
        if len(values) != len(fields):
            raise ValueError(f"{where}: expected {len(fields)} columns")
        row = dict(zip(fields, values))
        coin, day, hour = row["coin"], row["date"], row["hour"]
        if coin not in _SCALES or not re.fullmatch("[0-9]{8}", day):
            raise ValueError(f"{where}: invalid coin or date {coin!r} {day!r}")
        try:
            date(int(day[:4]), int(day[4:6]), int(day[6:]))
        except ValueError as exc:
            raise ValueError(f"{where}: invalid date {day}") from exc
        if not re.fullmatch("[0-9]{1,2}", hour) or int(hour) > 23:
            raise ValueError(f"{where}: invalid hour {hour!r}")
        key = coin, day, int(hour)
        if key in seen:
            raise ValueError(f"{where}: duplicate {key}, first on line {seen[key]}")
        seen[key] = line
        if row["status"] == "ok":
            selected[key] = line
        elif not re.fullmatch(r"excluded(?::\S+)?", row["status"]):
            raise ValueError(f"{where}: invalid status {row['status']!r}")
    if not selected:
        raise ValueError("sample TSV: no selected hours with status ok")

    files = {}
    for path in directory.iterdir():
        match = _NAME.fullmatch(path.name)
        if not match:
            continue
        key = match[1], match[2], int(match[3])
        if key not in selected:
            continue
        if len(match[3]) != 2:
            raise ValueError(f"{path}: expected a two-digit hour in the filename")
        if key in files:
            raise ValueError(f"{path}: duplicate twin file for {key}, also {files[key]}")
        if not path.is_file():
            raise ValueError(f"{path}: expected a regular twin file")
        files[key] = path
    for key, line in selected.items():
        if key not in files:
            raise ValueError(f"sample TSV:{line}: missing twin file for {key} in {directory}")
    return {key: files[key] for key in sorted(selected)}


def _uint(row, field, maximum=_U64):
    text = row[field]
    # Canonical decimal matters because the reducer groups by instant_ns as text.
    if (
        not text.isascii()
        or not text.isdigit()
        or len(text) > 20
        or (len(text) > 1 and text.startswith("0"))
    ):
        raise ValueError(f"invalid {field} {text!r}")
    value = int(text)
    if value > maximum:
        raise ValueError(f"{field} exceeds {maximum}")
    return value


def _validate(row):
    if row["side"] not in ("a", "b"):
        raise ValueError("expected side a or b")
    total = _uint(row, "total", _I64)
    if total == 0 or _uint(row, "px", _I64) == 0:
        raise ValueError("total and px must be positive")
    ahead = _uint(row, "ahead")
    if ahead > total:
        raise ValueError("ahead exceeds total")
    # Historical places are before positive-size orders. Only the back
    # twin has the whole displayed level ahead of it.
    if row["back"] != ("1" if ahead == total else "0"):
        raise ValueError("invalid back flag for ahead and total")
    # Config::plan schedules 353 placements at ten-second intervals.
    instant = _uint(row, "instant_ns")
    if instant % 10_000_000_000 or instant > 3_520_000_000_000:
        raise ValueError("instant_ns outside the M14 schedule")
    if row["fill_ns"] and not instant <= _uint(row, "fill_ns") < 3_600_000_000_000:
        raise ValueError("fill_ns precedes instant_ns or falls outside the hour")
    _uint(row, "anomalies")
    for field in ("mid_1s", "mid_10s", "mid_60s"):
        text = row[field]
        if text:
            if not text.replace(".", "", 1).isdigit():
                raise ValueError(f"invalid {field} {text!r}")
            mid = float(text)
            if not math.isfinite(mid) or mid <= 0:
                raise ValueError(f"invalid {field} {text!r}")


def read_hour(key: Key, path: Path) -> tuple[list[dict[str, str]], int, int, str]:
    """Read through gzip EOF, hashing the same compressed bytes that were decoded."""
    line = 1
    try:
        data = path.read_bytes()
        rows = []
        with gzip.GzipFile(fileobj=io.BytesIO(data), mode="rb") as stream:
            meta = _META.fullmatch(stream.readline().decode("ascii").rstrip("\r\n"))
            if not meta or (meta[1], meta[2], int(meta[3])) != key:
                raise ValueError(f"expected metadata for {key}")
            scale = int(meta[4]), int(meta[5])
            if scale != _SCALES[key[0]]:
                raise ValueError(f"invalid scale {scale} for {key[0]}")
            line = 2
            if stream.readline().decode("ascii").rstrip("\r\n") != _COLUMNS:
                raise ValueError(f"expected CSV header {_COLUMNS}")
            # The producer emits only bare numeric fields and one side letter.
            for raw in stream:
                line += 1
                values = raw.decode("ascii").rstrip("\r\n").split(",")
                if len(values) != len(_FIELDS):
                    raise ValueError(f"expected {len(_FIELDS)} CSV fields")
                row = dict(zip(_FIELDS, values))
                _validate(row)
                rows.append(row)
    except (OSError, EOFError, zlib.error, ValueError) as exc:
        raise ValueError(f"{path}:{line}: {exc}") from exc
    if not rows:
        raise ValueError(f"{path}: selected hour contains no twins")
    return rows, scale[0], scale[1], hashlib.sha256(data).hexdigest()
