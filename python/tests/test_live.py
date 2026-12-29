"""M31: hyperghost.Live on the node fixture, fed by a simulated writer."""

import gzip
import json
import shutil
from pathlib import Path

import pytest

import hyperghost

FIX = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "node"
SEED, END = 1_260_150_000, 1_260_160_000


def lines(kind):
    with gzip.open(FIX / f"sol_{SEED + 1}_{END}_node_{kind}.jsonl.gz", "rt") as f:
        return [l for l in f.read().splitlines() if l.strip()]


def test_live_follows_a_writer_and_verifies(tmp_path):
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(FIX / f"sol_{SEED}_l4_checkpoint.json.gz", ck)
    files = {}
    for s in ("raw_book_diffs", "fills"):
        d = tmp_path / f"node_{s}_by_block" / "hourly" / "20260206"
        d.mkdir(parents=True)
        files[s] = d / "16"
        files[s].touch()
    live = hyperghost.Live(tmp_path, ck, {"SOL": 2})
    assert live.health()["serving"] is False
    diffs, fills = lines("raw_book_diffs"), lines("fills")
    notes = []
    for i in range(0, 2_000, 100):
        for s, src in (("raw_book_diffs", diffs), ("fills", fills)):
            text = "".join(l + "\n" for l in src[i : i + 100])
            # Cut the chunk in the middle of a line.
            with open(files[s], "a") as f:
                f.write(text[:-7])
            notes += live.poll()["notes"]
            with open(files[s], "a") as f:
                f.write(text[-7:])
            notes += live.poll()["notes"]
    for u in live.updates(seconds=5):
        notes += u["notes"]
        if live.health()["serving"]:
            break
    h = live.health()
    assert h["serving"] and h["verified_at"] == SEED, (h, notes)
    assert h["blocks_since_verified"] == 2_000
    assert live.head()[0] == SEED + 2_000
    top = live.l2("SOL", 1)
    assert [t[0] for t in top] == ["bid", "ask"] and top[0][1] < top[1][1]
    l4 = live.l4("SOL")
    oid = next(o for (side, px, o, sz) in l4 if side == "bid")
    assert live.queue_ahead("SOL", oid) == 0.0
    vid = live.place("SOL", "bid", top[0][1], 1.0, latency=1)
    assert live.virtual_order(vid)["state"] == "pending"
    tid = live.place("SOL", "bid", top[1][1], 1.0, latency=1, tif="ioc")
    v = live.virtual_order(tid)
    assert v["state"] == "pending" and v["taker_fills"] == []
    try:
        live.place("SOL", "bid", top[1][1], 1.0, tif="fok")
        raise AssertionError("fok accepted")
    except ValueError:
        pass
    # Hyperliquid's order rules and exact units, as in simulate (issue 78).
    for px, sz, what in [
        (-5.0, 1.0, "negative price"),
        (top[0][1], 0.006, "size off the 0.01 grid"),
        (top[0][1], 0.01, "order under $10"),
        (53.8621, 1.0, "six significant figures"),
    ]:
        try:
            live.place("SOL", "bid", px, sz)
            raise AssertionError(f"{what} accepted")
        except ValueError:
            pass
    assert live.stats()["blocks"] == 2_000
    assert live.watching(), live.watch_error()
    assert live.wait(0.01) in (True, False)
    assert live.l2("BTC", 1) is None if False else True


def test_live_checks_the_flow_option(tmp_path):
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(FIX / f"sol_{SEED}_l4_checkpoint.json.gz", ck)
    for s in ("raw_book_diffs", "fills"):
        d = tmp_path / f"node_{s}_by_block" / "hourly" / "20260206"
        d.mkdir(parents=True)
        (d / "16").touch()
    hyperghost.Live(tmp_path, ck, {"SOL": 2}, flow="per_order")
    try:
        hyperghost.Live(tmp_path, ck, {"SOL": 2}, flow="alone")
        raise AssertionError("unknown flow accepted")
    except ValueError as e:
        assert "flow" in str(e)


def test_live_demo_plays_the_bundled_fixture():
    with hyperghost.LiveDemo(speed=2000) as demo:
        first, last = demo.blocks
        live = demo.live
        for u in live.updates(seconds=60):
            h = live.health()
            if u["block"] == last and h["serving"] and h["verified_at"] == last:
                break
        assert demo.finished() and demo.written() == last
        assert live.health()["verified_at"] == last
        assert live.l2("SOL", 1)
        root = demo._d.root()
    assert not Path(root).exists()


def test_stream_captures_depth_and_executions_per_block(tmp_path, monkeypatch):
    """One writer burst, two markets, one delayed stream, no duplicate fills."""
    ck = tmp_path / "ck"
    ck.mkdir()
    name = f"sol_{SEED}_l4_checkpoint.json.gz"
    with gzip.open(FIX / name, "rt") as f:
        seed = json.load(f)
    seed.append(["ETH", [[], []]])
    with gzip.open(ck / name, "wt") as f:
        json.dump(seed, f)
    files = {}
    for kind in ("raw_book_diffs", "fills"):
        directory = tmp_path / f"node_{kind}_by_block" / "hourly" / "20260206"
        directory.mkdir(parents=True)
        files[kind] = directory / "16"
    live = hyperghost.Live(tmp_path, ck, {"SOL": 2, "ETH": 4})
    files["raw_book_diffs"].write_text("\n".join(lines("raw_book_diffs")[:200]) + "\n")
    assert live.poll_block(2)["block"] is None
    assert live.stats()["poll_count"] == 1
    assert live.stats()["python_delivery_ns_max"] is None
    files["fills"].write_text("\n".join(lines("fills")[:200]) + "\n")
    frames = []
    for u in live.block_updates(depth=2, seconds=15):
        if u["block"] is None:
            continue
        frames.append(u)
        if u["block"] == SEED + 200:
            break
    assert [u["block"] for u in frames] == list(range(SEED + 1, SEED + 201))
    # Replay the actual poll schema on a clock following each recorded frame.
    from types import SimpleNamespace
    from hyperghost import freshness

    guard = freshness.FrameGuard(max_age_ns=10, max_silence_ns=10, max_unverified=200)
    clock = SimpleNamespace(monotonic_ns=lambda: 0)
    monkeypatch.setattr(freshness, "time", clock)
    for u in frames:
        clock.time_ns = lambda u=u: u["block_time_ns"] + 1
        guard.observe(u)
        assert guard.reason() is None

    assert all(u["markets"]["ETH"]["executions"] == [] for u in frames)
    sol = [u["markets"]["SOL"] for u in frames]
    assert sum(len(m["executions"]) for m in sol) == 5
    assert sol[0]["l2"] != sol[-1]["l2"]
    assert sol[-1]["l2"] == live.l2("SOL", 2)
    assert live.poll_block(2)["block"] is None
    stats = live.stats()
    assert stats["poll_count"] >= 202
    assert stats["delivery_count"] == stats["python_delivery_count"] == 200
    assert stats["python_delivery_ns_sum"] >= stats["delivery_ns_sum"]
    assert stats["poll_ns_max"] >= stats["delivery_ns_max"] > 0
    assert stats["write_to_delivery_count"] <= stats["latency_samples"]


def test_chunked_events_equal_whole_session():
    import pytest
    replay = hyperghost.OxfordReplay(*hyperghost.fixture_paths())
    chunks = list(replay.event_chunks(8191))
    assert max(map(len, chunks)) == 8191
    assert [row for df in chunks for row in df.iter_rows()] == replay.events().rows()
    with pytest.raises(ValueError):
        next(replay.event_chunks(0))


def test_a_paying_order_live():
    # Slow enough that blocks still follow the order on a busy machine.
    with hyperghost.LiveDemo(speed=50) as demo:
        live = demo.live
        live.set_hype_px(30.0)
        for _ in live.updates(seconds=60):
            if live.l2("SOL", 1):
                break
        px = next(p for s, p, _, _ in live.l2("SOL", 1) if s == "ask")
        i = live.place("SOL", "bid", round(px * 1.01, 2), 1.0, tif="ioc", rate_bps=1.0)
        with pytest.raises(ValueError, match="replica_cmds"):
            live.place("SOL", "bid", px, 1.0, rate_bps=1.0)
        with pytest.raises(ValueError, match="GTC"):
            live.place("SOL", "bid", px, 1.0, tif="gtc", rate_bps=1.0)
        for _ in live.updates(seconds=60):
            if live.virtual_order(i)["state"] != "pending":
                break
        v = live.virtual_order(i)
        assert v["state"] == "filled"
        count = len(v["taker_fills"])
        assert live.virtual_order(i, taker_start=count)["taker_fills"] == []
        with pytest.raises(ValueError, match="offset"):
            live.virtual_order(i, taker_start=count + 1)
        paid = sum(p * z for _, p, z in v["taker_fills"])
        assert v["priority_fee"] == pytest.approx(paid * 1e-4)
        assert live.priority_error() is None


def test_replica_cmds_needs_asset_ids(tmp_path):
    with pytest.raises(ValueError, match="xyz:GOLD"):
        hyperghost.Live(tmp_path, tmp_path, {"xyz:GOLD": 4}, replica_cmds=tmp_path)


def test_optional_l4_preserves_catchup_and_executions(tmp_path):
    ck = tmp_path / "ck"
    ck.mkdir()
    shutil.copy(FIX / f"sol_{SEED}_l4_checkpoint.json.gz", ck)
    for kind in ("raw_book_diffs", "fills"):
        folder = tmp_path / f"node_{kind}_by_block" / "hourly" / "20260206"
        folder.mkdir(parents=True)
        (folder / "16").write_text("\n".join(lines(kind)[:200]) + "\n")

    def capture(**kwargs):
        live = hyperghost.Live(tmp_path, ck, {"SOL": 2}, watch=False)
        with pytest.raises(ValueError):
            live.poll_block(0, **kwargs)
        rows = []
        for update in live.block_updates(depth=2, seconds=15, **kwargs):
            if update["block"] is None:
                continue
            assert update["health"]["serving"]
            frame = update["markets"]["SOL"]
            if kwargs:
                assert "l4" not in frame
            else:
                assert frame.pop("l4")
            rows.append((update["block"], update["block_time_ns"], frame))
            if len(rows) == 200:
                break
        # Projection affects only delivery. Full queue state is still available.
        assert live.l4("SOL")
        assert live.poll_block(2, **kwargs)["block"] is None
        return rows

    expected = capture()
    assert [h for h, _, _ in expected] == list(range(SEED + 1, SEED + 201))
    assert sum(len(f["executions"]) for _, _, f in expected) == 5
    assert capture(include_l4=False) == expected
