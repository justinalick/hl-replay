"""hyperghost.data.fetch_july_2026, offline.

Synthetic archives in the layout of Zenodo record 24563234 on a local
server, rebuilt from the bundled Oxford fixture moved to July 2026: 70-byte
status records, block numbers, times and addresses put back, another coin
mixed in, and a decoy hour ahead of the wanted one.
"""

import functools
import gzip
import io
import json
import lzma
import struct
import warnings
from datetime import datetime, timezone
from pathlib import Path

import pytest
from test_data import RECORD, Server, sha, tar_bytes

import hyperghost
from hyperghost import _july2026, data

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
def members(late_ns=0):
    """(statuses, rejected, diffs, trades) of the hour, uncompressed, with
    every time `late_ns` later."""
    move = MOVE_NS + late_ns
    diffs_p, stat_p, trades_p = (gzip.decompress(Path(p).read_bytes()) for p in hyperghost.fixture_paths())
    statuses, rejected, opened, ended = [], [], {}, {}
    for i, f in enumerate(RECORD.iter_unpack(stat_p)):
        ts = f[0] + move
        tail = struct.pack("<QQ", 700_000_000 + i, ts)
        statuses.append(RECORD.pack(ts, *f[1:]) + tail)
        if i % 50 == 0:
            rejected.append(RECORD.pack(ts, *f[1:3], POST_ONLY_REJECTED, *f[4:]) + tail)
        (opened if f[3] == OPEN else ended)[f[7]] = ts
    traded = {}
    for line in trades_p.splitlines():
        r = json.loads(line)
        for side in r["side_info"]:
            traded.setdefault(side["oid"], []).append(data._time_ns(r["time"]) + move)
    lines, now = [], 0
    for i, line in enumerate(diffs_p.splitlines()):
        d = json.loads(line)
        known = (opened if d["raw_book_diff"] != "remove" else ended).get(d["oid"], 0)
        if "update" in d["raw_book_diff"] and traded.get(d["oid"]):
            known = traded[d["oid"]].pop(0)
        now = max(now, known)
        head = b'{"block_number":%d,"block_time":"%s","user":"0x%040x",' % (700_000_000 + i, iso(now).encode(), i % 997)
        lines.append(head + line[1:])
        if i % 7 == 0:
            lines.append(lines[-1].replace(b'"coin":"BTC"', b'"coin":"ETH"'))
    trades = []
    for line in trades_p.splitlines():
        r = json.loads(line)
        r["time"] = iso(data._time_ns(r["time"]) + move)
        r["side_info"] = [dict(s, user="0x" + "ab" * 20, start_pos="1.5", cloid=None, dir="Open Long") for s in r["side_info"]]
        for coin in ("BTC", "ETH"):
            trades.append(json.dumps(dict(r, coin=coin, hash="0x" + "00" * 32), separators=(",", ":")).encode())
    return b"".join(statuses), b"".join(rejected), b"\n".join(lines) + b"\n", b"\n".join(trades) + b"\n"


@pytest.fixture(scope="module")
def zenodo(tmp_path_factory):
    """(server root, its index), with hour 10 stored ahead of hour 0."""
    root = tmp_path_factory.mktemp("july")
    index = {"record": _july2026.RECORD, "truncated": {f"{DAY}_10": ["book diffs"]}, "archives": {},
             "starts": {DAY: [0.0] + [None] * 23}}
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
        if kind == "order_statuses":  # the same records again, as another coin's
            archive, name = _july2026.members("ETH", HOUR)[kind]
            p = root / "files" / archive / "content"
            p.parent.mkdir(parents=True)
            p.write_bytes(tar_bytes([(f"./{DAY}/decoy", decoy), (name, body)]))
            index["archives"][archive] = index["archives"][where[kind][0]]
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

    report = hyperghost.OxfordReplay(*paths, coin="BTC").report
    assert report["events"] > 0 and report["fills"] > 0 and report["seeds_moved_ahead"] == 0

    diffs, statuses, trades = (gzip.decompress(Path(p).read_bytes()) for p in paths)
    assert b"0x" not in diffs + trades and b"ETH" not in diffs + trades
    # Every kept line and record is the fixture's own, in order.
    fixture = [gzip.decompress(Path(p).read_bytes()) for p in hyperghost.fixture_paths()]
    assert fixture[0].startswith(diffs) and len(diffs) < len(fixture[0])
    moved = [(f[0] - MOVE_NS, *f[1:]) for f in RECORD.iter_unpack(statuses)]
    assert moved == list(RECORD.iter_unpack(fixture[1]))[:len(moved)]
    end = int(HOUR.timestamp()) * 10**9 - MOVE_NS + 120 * 10**9
    assert moved[-1][0] < end <= RECORD.unpack(fixture[1][-RECORD.size:])[0]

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


def test_a_window_is_found_in_files_written_late(tmp_path, monkeypatch):
    """The author's node was behind: the data of 01:00 to 01:01 starts in the
    middle of the file named 01 and ends in the middle of the file named 02."""
    late, ns = 59 * 60 * 10**9, int(HOUR.timestamp()) * 10**9
    begin, split, end = ns + 3600 * 10**9, ns + 3630 * 10**9, ns + 3660 * 10**9
    statuses, _, diffs, trades = members(late)
    size = RECORD.size + 16
    records = [statuses[i:i + size] for i in range(0, len(statuses), size)]

    def time_of(row):
        if not row.endswith(b"}\n"):
            return RECORD.unpack(row[:RECORD.size])[0]
        r = json.loads(row)
        return data._time_ns(r.get("block_time") or r["time"])

    rows = {"order_statuses": records, "book_diffs": diffs.splitlines(keepends=True),
            "trades": trades.splitlines(keepends=True)}
    index = {"record": _july2026.RECORD, "truncated": {}, "archives": {},
             "starts": {DAY: [None, -60.0, -3570.0] + [None] * 21}}
    for kind, kept in rows.items():
        parts = [b"".join(r for r in kept if (time_of(r) >= split) == second) for second in (False, True)]
        packed = [lzma.compress(p, preset=0) for p in parts]
        names = [_july2026.members("BTC", HOUR.replace(hour=h))[kind] for h in (1, 2)]
        p = tmp_path / "server" / "files" / names[0][0] / "content"
        p.parent.mkdir(parents=True)
        p.write_bytes(tar_bytes([(n, b) for (_, n), b in zip(names, packed)]))
        index["archives"][names[0][0]] = {"order": list(range(24)),
                                          "sizes": {DAY: [None, *map(len, packed)] + [None] * 21}}
    monkeypatch.setattr(_july2026, "index", lambda: index)
    s = Server(tmp_path / "server")
    try:
        paths = data.fetch_july_2026("BTC", "2026-07-01T01:00Z", minutes=1, dest=tmp_path / "out", base_url=s.base)
        assert len(s.requests) == 6
    finally:
        s.close()
    got = RECORD.iter_unpack(gzip.decompress(Path(paths[1]).read_bytes()))
    assert [f[0] for f in got] == [time_of(r) for r in records if begin <= time_of(r) < end]
    times = [data._time_ns(json.loads(line)["time"]) for line in gzip.decompress(Path(paths[2]).read_bytes()).splitlines()]
    assert times and all(begin <= x < end for x in times)
    report = hyperghost.OxfordReplay(*paths, coin="BTC").report
    assert report["events"] > 0 and report["fills"] > 0


def test_the_files_of_an_hour_are_picked_by_block_time(monkeypatch):
    H = [HOUR.replace(hour=h) for h in range(24)]
    ns = [int(h.timestamp()) * 10**9 for h in H]
    starts = [-0.2, -0.2, -600.0, -4000.0, -4500.0, -0.2, None, -0.2, None, -30.0, 500.0]
    monkeypatch.setattr(_july2026, "index", lambda: {"starts": {DAY: starts + [None] * 13}, "truncated": {}})
    assert _july2026.pick(H[0], 3600) == ([H[0]], None, None)
    assert _july2026.pick(H[0], 60) == ([H[0]], None, ns[0] + 60 * 10**9)
    assert _july2026.pick(H[1], 3600) == (H[1:4], None, ns[2])  # 03 starts at 01:53, 04 at 02:45
    assert _july2026.pick(H[2], 3600) == (H[3:5], ns[2], ns[3])
    assert _july2026.pick(H[4], 3600) == ([H[4]], ns[4], None)
    assert _july2026.pick(H[5], 3600) == ([H[5]], None, ns[6])
    assert _july2026.pick(H[6], 3600)[0] == [] == _july2026.pick(H[10], 3600)[0]


def test_blocks_lost_in_a_restart_are_refused():
    def line(block, coin="BTC"):
        return (f'{{"block_number":{block},"block_time":"2026-07-27T15:00:00","user":"0x00","oid":1,'
                f'"coin":"{coin}","side":"A","px":"1","raw_book_diff":"remove"}}\n').encode()
    out = io.BytesIO()
    assert _july2026._diffs([line(1) + line(90, "ETH"), line(190)], {"BTC": out}, data.FetchError) == ({"BTC": 2}, 1, 190)
    with pytest.raises(data.FetchError, match="no blocks from 191 to 290"):
        _july2026._diffs([line(190), line(291)], {"BTC": out}, data.FetchError)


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


def test_rejected_orders_already_fetched_are_not_fetched_again(server, tmp_path):
    first = data.fetch_july_2026_rejected("BTC", START, dest=tmp_path, base_url=server.base)
    again = data.fetch_july_2026_rejected("BTC", START, dest=tmp_path, base_url=server.base)
    assert again == first and len(server.requests) == 1
    # What is there is checked as this request's own file: one that changed is refused.
    Path(first).write_bytes(gzip.compress(bytes(RECORD.size)))
    with pytest.raises(data.FetchError, match="do not match the SHA-256"):
        data.fetch_july_2026_rejected("BTC", START, dest=tmp_path, base_url=server.base)
    assert len(server.requests) == 1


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
    ("BTC", "2026-07-05T17:00Z", 60, "end early"),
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
