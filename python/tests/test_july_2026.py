"""hl_replay.data.fetch_july_2026, offline.

Synthetic archives in the layout of Zenodo record 24563234 on a local
server, rebuilt from the bundled Oxford fixture moved to July 2026: 70-byte
status records, block numbers, times and addresses put back, another coin
mixed in, and a decoy hour ahead of the wanted one.
"""

import functools
import gzip
import json
import lzma
import struct
import warnings
from datetime import datetime, timezone
from pathlib import Path

import pytest
from test_data import RECORD, Server, sha, tar_bytes

import hl_replay
from hl_replay import _july2026, data

START = "2026-07-01T00:00Z"
pytestmark = pytest.mark.filterwarnings("ignore:before 2026-07-18")
DAY = "20260701"
MOVE_NS = int((datetime(2026, 7, 1, tzinfo=timezone.utc) - datetime(2025, 12, 1, tzinfo=timezone.utc))
              .total_seconds()) * 10**9
OPEN, FILLED, POST_ONLY_REJECTED = 1, 2, 3
HOUR = datetime(2026, 7, 1, tzinfo=timezone.utc)


def iso(ns):
    return f"{datetime.fromtimestamp(ns // 10**9, timezone.utc):%Y-%m-%dT%H:%M:%S}.{ns % 10**9:09d}"


@functools.lru_cache(maxsize=None)
def members():
    """(statuses, rejected, diffs, trades) of the hour, uncompressed."""
    diffs_p, stat_p, trades_p = (gzip.decompress(Path(p).read_bytes()) for p in hl_replay.fixture_paths())
    statuses, rejected, opened, ended = [], [], {}, {}
    for i, f in enumerate(RECORD.iter_unpack(stat_p)):
        ts = f[0] + MOVE_NS
        tail = struct.pack("<QQ", 700_000_000 + i, ts)
        statuses.append(RECORD.pack(ts, *f[1:]) + tail)
        if i % 50 == 0:
            rejected.append(RECORD.pack(ts, *f[1:3], POST_ONLY_REJECTED, *f[4:]) + tail)
        (opened if f[3] == OPEN else ended)[f[7]] = ts
    lines, now = [], 0
    for i, line in enumerate(diffs_p.splitlines()):
        d = json.loads(line)
        known = (opened if d["raw_book_diff"] != "remove" else ended).get(d["oid"], 0)
        now = max(now, known)
        head = b'{"block_number":%d,"block_time":"%s","user":"0x%040x",' % (700_000_000 + i, iso(now).encode(), i % 997)
        lines.append(head + line[1:])
        if i % 7 == 0:
            lines.append(lines[-1].replace(b'"coin":"BTC"', b'"coin":"ETH"'))
    trades = []
    for line in trades_p.splitlines():
        r = json.loads(line)
        r["time"] = iso(data._time_ns(r["time"]) + MOVE_NS)
        r["side_info"] = [dict(s, user="0x" + "ab" * 20, start_pos="1.5", cloid=None) for s in r["side_info"]]
        for coin in ("BTC", "ETH"):
            trades.append(json.dumps(dict(r, coin=coin, hash="0x" + "00" * 32), separators=(",", ":")).encode())
    return b"".join(statuses), b"".join(rejected), b"\n".join(lines) + b"\n", b"\n".join(trades) + b"\n"


@pytest.fixture(scope="module")
def zenodo(tmp_path_factory):
    """(server root, its index), with hour 10 stored ahead of hour 0."""
    root = tmp_path_factory.mktemp("july")
    index = {"record": _july2026.RECORD, "truncated": {f"{DAY}_10": ["book diffs"]}, "archives": {}}
    where = _july2026.members("BTC", HOUR) | _july2026.members("BTC", HOUR, rejected=True)
    kinds = ("order_statuses", "rejected_statuses", "book_diffs", "trades")
    for kind, content in zip(kinds, members()):
        archive, name = where[kind]
        decoy, body = lzma.compress(b"decoy"), lzma.compress(content, preset=0)
        p = root / "files" / archive / "content"
        p.parent.mkdir(parents=True)
        p.write_bytes(tar_bytes([(f"./{DAY}/decoy", decoy), (name, body)]))
        sizes = [None] * 24
        sizes[10], sizes[0] = len(decoy), len(body)
        index["archives"][archive] = {"order": [10, 0, *range(1, 10), *range(11, 24)], "sizes": {DAY: sizes}}
    return root, index


@pytest.fixture
def server(zenodo, monkeypatch):
    root, index = zenodo
    monkeypatch.setattr(_july2026, "index", lambda: index)
    s = Server(root)
    yield s
    s.close()


def test_a_window_replays_and_holds_no_address(server, tmp_path):
    paths = data.fetch_july_2026("btc", START, minutes=2, dest=tmp_path, base_url=server.base)
    final = tmp_path / "btc_20260701_00_120s"
    assert [p.name for p in tmp_path.iterdir()] == [final.name]
    assert [Path(p).name for p in paths] == [
        f"btc_20260701_00_{s}" for s in ("book_diffs.jsonl.gz", "order_statuses.bin.gz", "trades.jsonl.gz")]
    assert len(server.requests) == 3 and all(r for _, r in server.requests)

    report = hl_replay.OxfordReplay(*paths, coin="BTC").report
    assert report["events"] > 0 and report["fills"] > 0 and report["seeds_moved_ahead"] == 0

    diffs, statuses, trades = (gzip.decompress(Path(p).read_bytes()) for p in paths)
    assert b"0x" not in diffs + trades and b"ETH" not in diffs + trades
    # Every kept line and record is the fixture's own, in order.
    fixture = [gzip.decompress(Path(p).read_bytes()) for p in hl_replay.fixture_paths()]
    assert fixture[0].startswith(diffs) and len(diffs) < len(fixture[0])
    moved = [(f[0] - MOVE_NS, *f[1:]) for f in RECORD.iter_unpack(statuses)]
    assert moved == list(RECORD.iter_unpack(fixture[1]))[:len(moved)]
    assert moved[-1][0] < moved[0][0] + 120 * 10**9 <= RECORD.unpack(fixture[1][-RECORD.size:])[0]

    m = json.loads((final / "btc_20260701_00_manifest.json").read_text())
    assert m["source"]["doi"] == data.JULY_2026_DOI and "Zhai" in m["source"]["attribution"]
    assert m["window_seconds"] == 120 and m["transformations"]
    for key, p in zip(("book_diffs", "order_statuses", "trades"), paths):
        assert m[key]["sha256"] == sha(p)

    # A second call reuses the files; a changed file is refused.
    assert data.fetch_july_2026("BTC", START, minutes=2, dest=tmp_path, base_url=server.base) == paths
    assert len(server.requests) == 3
    Path(paths[2]).write_bytes(b"x")
    with pytest.raises(data.FetchError):
        data.fetch_july_2026("BTC", START, minutes=2, dest=tmp_path, base_url=server.base)


@pytest.mark.parametrize("start, warned", [("2026-07-18T07:00Z", 1), ("2026-07-18T08:00Z", 0)])
def test_hours_that_do_not_name_paid_places_warn(tmp_path, monkeypatch, start, warned):
    def refuse(*_):
        raise data.FetchError("stop here")
    monkeypatch.setattr(data, "_Http", refuse)
    with warnings.catch_warnings(record=True) as seen, pytest.raises(data.FetchError):
        warnings.simplefilter("always")
        data.fetch_july_2026("BTC", start, dest=tmp_path)
    assert len(seen) == warned


def test_rejected_orders_are_a_separate_file(server, tmp_path):
    path = data.fetch_july_2026_rejected("BTC", START, dest=tmp_path, base_url=server.base)
    assert Path(path).name == "btc_20260701_00_rejected_statuses.bin.gz" and len(server.requests) == 1
    raw, want = gzip.decompress(Path(path).read_bytes()), members()[1]
    assert raw == b"".join(want[i:i + RECORD.size] for i in range(0, len(want), RECORD.size + 16))
    assert {f[3] for f in RECORD.iter_unpack(raw)} == {POST_ONLY_REJECTED}


def test_an_hour_the_files_do_not_cover_is_refused(server, tmp_path):
    # The synthetic hour stops after three minutes.
    for minutes in (60, 5):
        with pytest.raises(data.FetchError, match="do not cover the window"):
            data.fetch_july_2026("BTC", START, minutes=minutes, dest=tmp_path, base_url=server.base)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize("mode", ["truncate", "ignore_range", "cr_start"])
def test_a_faulty_server_leaves_nothing(server, tmp_path, mode):
    server.mode = mode
    with pytest.raises(data.FetchError):
        data.fetch_july_2026("BTC", START, minutes=2, dest=tmp_path, base_url=server.base, timeout=5)
    assert not list(tmp_path.iterdir())


def test_an_archive_that_moved_is_refused(server, zenodo, tmp_path, monkeypatch):
    other = json.loads(json.dumps(zenodo[1]))
    other["archives"]["btc_orders_202607.tar"]["sizes"][DAY][10] += 512
    monkeypatch.setattr(_july2026, "index", lambda: other)
    with pytest.raises(data.FetchError, match="not the version"):
        data.fetch_july_2026("BTC", START, minutes=2, dest=tmp_path, base_url=server.base)
    with pytest.raises(data.FetchError):
        data.fetch_july_2026_rejected("BTC", START, dest=tmp_path, base_url=server.base, max_bytes=600)
    assert not list(tmp_path.iterdir())


@pytest.mark.parametrize("coin, start, minutes, match", [
    ("DOGE", START, 60, "no July 2026 data for coin"),
    ("BTC", "2026-07-01T00:30Z", 60, "start of a UTC hour"),
    ("BTC", "2026-06-30T23:00Z", 60, "outside the data"),
    ("BTC", "2026-07-31T07:00Z", 60, "outside the data"),
    ("BTC", START, 0, "minutes must be"),
    ("BTC", "2026-07-28T12:00Z", 60, "no files"),
    ("BTC", "2026-07-05T17:00Z", 60, "ends early"),
])
def test_bad_requests_fail_before_any_download(tmp_path, monkeypatch, coin, start, minutes, match):
    """Against the real index."""
    monkeypatch.setattr(data, "_Http", None)
    with pytest.raises(ValueError, match=match):
        data.fetch_july_2026(coin, start, minutes=minutes, dest=tmp_path)


def test_the_shipped_index_covers_the_month():
    archives = _july2026.index()["archives"]
    assert len(archives) == 2 + 2 * len(data.JULY_2026_COINS)
    for name, a in archives.items():
        assert sorted(a["order"]) == list(range(24)), name
        assert sum(size is not None for day in a["sizes"].values() for size in day) == 706, name
    july = next(c for c in data.coverage() if c["source"] == "july_2026")
    assert july["license"] == "CC-BY-4.0" and july["unavailable_hours"]
    json.dumps(july, allow_nan=False)
