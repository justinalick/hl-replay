"""A shared July archive can cover an hour without a diff for every coin."""

import json
import lzma
import struct
from pathlib import Path

import pytest
from test_data import RECORD, Server, tar_bytes
from test_july_2026 import iso

import hyperghost
from hyperghost import _july2026, data

START = "2026-07-19T00:00Z"


@pytest.fixture
def server(tmp_path, monkeypatch):
    t = data._parse_start(START)
    day = f"{t:%Y%m%d}"
    index = {"truncated": {}, "archives": {}, "starts": {day: [0.0] + [None] * 23}}

    def store(coin, kind, raw):
        archive, name = _july2026.members(coin, t)[kind]
        packed = lzma.compress(raw, preset=0)
        index["archives"][archive] = {"order": list(range(24)), "sizes": {day: [len(packed)] + [None] * 23}}
        p = tmp_path / "files" / archive / "content"
        p.parent.mkdir(parents=True)
        p.write_bytes(tar_bytes([(name, packed)]))

    statuses, diffs = [], []
    for oid, sec in [(1, 0), (2, 3599)]:
        ns = (int(t.timestamp()) + sec) * 10**9
        record = RECORD.pack(ns, 1, 0, 1, 1, 100, 1, oid, *([0] * 10), 1)
        statuses.append(record + struct.pack("<QQ", oid, ns))
        diff = {"block_number": oid, "block_time": iso(ns), "user": "0x01", "oid": oid, "coin": "BTC",
                "side": "A", "px": "100", "raw_book_diff": {"new": {"sz": "1"}}}
        diffs.append(json.dumps(diff, separators=(",", ":")).encode() + b"\n")
    for coin in ("BTC", "ETH"):
        store(coin, "order_statuses", b"".join(statuses))
    store("BTC", "book_diffs", b"".join(diffs))
    store("BTC", "trades", b"")
    monkeypatch.setattr(_july2026, "index", lambda: index)
    s = Server(tmp_path)
    try:
        yield s
    finally:
        s.close()


def test_missing_diffs_only_omit_the_affected_coin(server, tmp_path):
    dest = tmp_path / "batch"
    alone = data.fetch_july_2026("BTC", START, dest=tmp_path / "btc", base_url=server.base)
    assert hyperghost.OxfordReplay(*alone, coin="BTC").report["events"] == 2
    with pytest.raises(data.DatasetError, match="no ETH book diff"):
        data.fetch_july_2026("ETH", START, dest=tmp_path / "eth", base_url=server.base)

    def fetch():
        return data.fetch_july_2026_hours(["ETH", "BTC"], START, 1, dest=dest, base_url=server.base)

    before = len(server.requests)
    got = fetch()
    assert len(server.requests) == before + 4
    assert got["left_out"] == [{"hour": START, "coin": "ETH", "reason": "no ETH book diff in the window"}]
    assert sorted(p.name for p in dest.iterdir()) == ["btc_20260719_00_3600s", "eth_20260719_00_3600s_missing.json"]
    manifest = json.loads(next(dest.glob("*/*manifest.json")).read_text())
    assert manifest["downloaded_with"] == ["ETH", "BTC"] and manifest["requests"] == 4
    for p in map(Path, alone):
        assert (dest / p.parent.name / p.name).read_bytes() == p.read_bytes()
    assert fetch() == {**got, "fetched": 0}
    assert len(server.requests) == before + 4
