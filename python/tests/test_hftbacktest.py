"""M32: export to hftbacktest's L3 feed, from a replay and from a node
data directory."""

import json
import shutil
import struct
from pathlib import Path

import pytest

import hyperghost


def _records(path):
    """The records of an hftbacktest .npy file, as raw bytes, and its
    declared count."""
    b = Path(path).read_bytes()
    assert b[:8] == b"\x93NUMPY\x01\x00"
    hlen = struct.unpack("<H", b[8:10])[0]
    start = 10 + hlen
    assert start % 64 == 0, "hftbacktest needs 64-byte alignment"
    header = b[10:start].decode()
    n = int(header.split("'shape': (")[1].split(",")[0])
    data = b[start:]
    assert len(data) == 64 * n
    return n, data


@pytest.fixture(scope="module")
def paths():
    return hyperghost.node_fixture_paths()


def test_replay_saves_an_hftbacktest_feed(paths, tmp_path):
    r = hyperghost.NodeReplay(**paths)
    rep = r.save_hftbacktest(tmp_path / "sol.npy")
    assert rep == {
        "records": 276_584,
        "seeded_orders": 11_891,
        "events": 264_238,
        "insert_before_adds": 16_451,
        "orders_jumped": 55_385,
    }
    n, data = _records(tmp_path / "sol.npy")
    assert n == rep["records"]
    # First record: an exchange+local add (code 10) of a seeded order.
    ev, exch_ts, local_ts = struct.unpack("<Qqq", data[:24])
    assert ev & 0xFF == 10 and ev & (1 << 31) and ev & (1 << 30)
    assert local_ts == exch_ts
    np = pytest.importorskip("numpy")
    arr = np.load(tmp_path / "sol.npy")
    assert arr.dtype.names == ("ev", "exch_ts", "local_ts", "px", "qty", "order_id", "ival", "fval")
    assert len(arr) == n

    ox = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    rep = ox.save_hftbacktest(tmp_path / "btc.npy", feed_latency_ns=5)
    assert rep["insert_before_adds"] == 0
    _, data = _records(tmp_path / "btc.npy")
    _, exch_ts, local_ts = struct.unpack("<Qqq", data[:24])
    assert local_ts == exch_ts + 5


def test_export_from_a_node_dir_matches_the_replay(paths, tmp_path):
    data, cks = tmp_path / "data", tmp_path / "cks"
    for stream, src in (("raw_book_diffs", paths["diffs"]), ("fills", paths["fills"])):
        d = data / f"node_{stream}_by_block" / "hourly" / "20261216"
        d.mkdir(parents=True)
        shutil.copy(src, d / "19.gz")
    cks.mkdir()
    for c in paths["checkpoints"]:
        shutil.copy(c, cks / Path(c).name)
    out = hyperghost.export_hftbacktest(data, cks, {"SOL": 2}, tmp_path / "out")
    assert out["SOL"]["file"].endswith("SOL.npy")
    assert out["SOL"]["insert_before_adds"] == 16_451

    hyperghost.NodeReplay(**paths).save_hftbacktest(tmp_path / "same.npy")
    assert _records(out["SOL"]["file"]) == _records(tmp_path / "same.npy")

    # No checkpoint after the seed: refused, and no file left.
    first = int(str(paths["checkpoints"][0]).split("_")[-3])
    with pytest.raises(RuntimeError, match="fewer than two checkpoints"):
        hyperghost.export_hftbacktest(data, cks, {"SOL": 2}, tmp_path / "short", to_block=first + 10)
    assert not (tmp_path / "short" / "SOL.npy").exists()


def _tiny_recording(root, time="2026-12-16T00:00:00.1", *, bad_end=False):
    """One bid at height 101. A bad closing checkpoint drops it at 102."""
    data, cks = root / "data", root / "checkpoints"
    data.mkdir()
    cks.mkdir()
    bid = dict(coin="SOL", side="B", limitPx="10.0", sz="1.0", oid=1, isTrigger=False)
    add = dict(
        user="u",
        oid=1,
        coin="SOL",
        side="B",
        px="10.0",
        raw_book_diff={"new": {"sz": "1.0"}},
    )
    for height, bids in [(100, []), (101, [bid]), (102, [] if bad_end else [bid])]:
        (cks / f"{height:06}.json").write_text(json.dumps([["SOL", [bids, []]]]))
    for stream, events in [("node_raw_book_diffs", [add]), ("node_fills", [])]:
        with (data / f"{stream}.jsonl").open("w") as out:
            for height in (101, 102):
                row = dict(
                    local_time="x",
                    block_number=height,
                    block_time=time,
                    events=events if height == 101 else [],
                )
                print(json.dumps(row), file=out)
    return data, cks


def _prior_feed(root):
    out = root / "out"
    out.mkdir()
    feed = out / "SOL.npy"
    feed.write_bytes(b"previous feed")
    return feed


def _assert_untouched(feed):
    assert list(feed.parent.iterdir()) == [feed]
    assert feed.read_bytes() == b"previous feed"


def test_second_segment_failure_preserves_previous_feed(tmp_path):
    data, cks = _tiny_recording(tmp_path, bad_end=True)
    feed = _prior_feed(tmp_path)
    # Verify that the first segment actually exports a record.
    first = hyperghost.export_hftbacktest(
        data, cks, {"SOL": 2}, tmp_path / "first", to_block=101
    )
    assert first["SOL"]["records"] == 1
    with pytest.raises(RuntimeError, match="102"):
        hyperghost.export_hftbacktest(data, cks, {"SOL": 2}, feed.parent)
    _assert_untouched(feed)
    empty = tmp_path / "empty"
    empty.mkdir()
    with pytest.raises(RuntimeError, match="102"):
        hyperghost.export_hftbacktest(data, cks, {"SOL": 2}, empty)
    assert list(empty.iterdir()) == []


def test_duplicate_sanitized_destinations_fail_before_writing(tmp_path):
    data, cks = _tiny_recording(tmp_path)
    markets = {"xyz:GOLD": 4, "xyz_GOLD": 4}
    for path in cks.iterdir():
        path.write_text(json.dumps([[coin, [[], []]] for coin in markets]))
    out = tmp_path / "out"
    out.mkdir()
    feed = out / "xyz_GOLD.npy"
    feed.write_bytes(b"previous feed")
    with pytest.raises((ValueError, RuntimeError), match="duplicate"):
        hyperghost.export_hftbacktest(data, cks, markets, out)
    _assert_untouched(feed)


@pytest.mark.parametrize("segmented", [False, True])
@pytest.mark.parametrize(
    "time, latency",
    [
        ("1970-01-01T00:00:00.000000005", -10),
        ("2262-04-11T23:47:16.854775807", 0),  # i64::MAX is end-of-stream
        ("2262-04-11T23:47:16.854775808", 0),  # exchange time out of range
        ("2262-04-11T23:47:16.854775806", 1),  # local time hits sentinel
        ("2262-04-11T23:47:16.854775806", 2),  # local time overflows
    ],
)
def test_unsafe_feed_clocks_preserve_output(tmp_path, time, latency, segmented):
    data, cks = _tiny_recording(tmp_path, time)
    feed = _prior_feed(tmp_path)
    if segmented:
        with pytest.raises((ValueError, RuntimeError)):
            hyperghost.export_hftbacktest(
                data, cks, {"SOL": 2}, feed.parent, feed_latency_ns=latency
            )
    else:
        replay = hyperghost.NodeReplay.from_node_dir(data, cks, "SOL", 2)
        with pytest.raises((ValueError, RuntimeError)):
            replay.save_hftbacktest(feed, feed_latency_ns=latency)
    _assert_untouched(feed)


def test_last_usable_local_timestamp_is_exact(tmp_path):
    data, cks = _tiny_recording(tmp_path, "2262-04-11T23:47:16.854775805")
    replay = hyperghost.NodeReplay.from_node_dir(data, cks, "SOL", 2)
    feed = _prior_feed(tmp_path)
    replay.save_hftbacktest(feed, feed_latency_ns=1)
    count, records = _records(feed)
    assert count == 1
    assert struct.unpack_from("<qq", records, 8) == (2**63 - 3, 2**63 - 2)
    assert list(feed.parent.iterdir()) == [feed]
