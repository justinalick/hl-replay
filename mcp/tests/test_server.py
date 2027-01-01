import asyncio
import gzip
import shutil
from itertools import pairwise
from pathlib import Path

import pytest
from mcp import Client

from hyperghost_mcp import server
from hyperghost_mcp.core import CAVEATS, SUFFIXES, Refused, Store

FIX = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "oxford"
STEM = str(FIX / "btc_20251201_00")


@pytest.fixture(scope="module")
def store():
    s = Store()
    s.load(STEM)
    return s


def test_load_reports_a_verified_window(store):
    w = store.load(STEM)  # cached: same window back
    assert w["window"] == "btc_20251201_00"
    assert w["verified"] is True
    assert w["blocks"] == 1_776
    assert w["reconciliation"]["fills"] == 3_253


def test_load_accepts_a_full_path(store):
    assert store.load(STEM + "_trades.jsonl.gz")["window"] == "btc_20251201_00"


def test_refuses_data_that_does_not_reconcile(tmp_path):
    for suffix in ("_book_diffs.jsonl.gz", "_order_statuses.bin.gz"):
        shutil.copy(STEM + suffix, tmp_path / ("btc_20251201_00" + suffix))
    with gzip.open(STEM + "_trades.jsonl.gz") as f:
        lines = f.read().splitlines(keepends=True)
    del lines[99]  # one trade gone: its fill no longer matches
    with gzip.open(tmp_path / "btc_20251201_00_trades.jsonl.gz", "wb") as f:
        f.writelines(lines)
    s = Store()
    with pytest.raises(Refused, match="did not reconcile"):
        s.load(str(tmp_path / "btc_20251201_00"))
    with pytest.raises(Refused, match="load_window first"):
        s.book("btc_20251201_00")


def test_refuses_missing_files(tmp_path):
    with pytest.raises(Refused, match="missing files"):
        Store().load(str(tmp_path / "btc_20251201_00"))


def test_fixture_keyword(monkeypatch):
    import hyperghost

    monkeypatch.setattr(hyperghost, "fixture_paths", lambda: tuple(STEM + s for s in SUFFIXES.values()), raising=False)
    assert Store().load("fixture")["window"] == "btc_20251201_00"
    monkeypatch.delattr(hyperghost, "fixture_paths")
    with pytest.raises(Refused, match="upgrade it"):
        Store().load("fixture")


def test_book(store):
    b = store.book("btc_20251201_00", start_block=100, n_blocks=2, depth=2)
    assert [r["block"] for r in b["blocks"]] == [100, 101]
    top = b["blocks"][0]
    assert top["bids"][0][0] < top["asks"][0][0]
    assert len(top["bids"]) == 2


def test_simulate_joins_the_bid_and_fills(store):
    r = store.simulate_order("btc_20251201_00", side="bid", size=0.001, after_block=100)
    o = r["order"]
    assert o["price"] == r["book_at_decision"]["best_bid"]
    assert o["live_block"] == 101
    assert o["status"] == "filled" and o["filled"] == pytest.approx(0.001)
    queue = r["queue"]
    assert queue["first_close_block"] == 101
    assert queue["ahead_at_first_close"] == queue["ahead_at_entry"]
    assert r["queue"]["ahead_at_entry"] == pytest.approx(r["book_at_decision"]["bid_size"])
    assert sum(f["size"] for f in r["fills"]) == pytest.approx(0.001)
    assert all(f["liquidity"] == "maker" for f in r["fills"])
    assert r["caveats"] == CAVEATS


def test_cancel_after_blocks_cancels(store):
    r = store.simulate_order("btc_20251201_00", side="bid", size=0.001, after_block=100, cancel_after_blocks=2)
    assert r["order"]["status"] == "canceled"
    assert r["fills"] == []


def test_rejects_what_hyperliquid_rejects(store):
    # 0.0001 BTC at ~90,000 is about $9, under the $10 minimum.
    r = store.simulate_order("btc_20251201_00", side="bid", size=0.0001, after_block=100)
    assert r["order"]["status"] == "rejected"
    assert r["queue"]["first_close_block"] is None
    assert r["queue"]["ahead_at_first_close"] is None
    with pytest.raises(Refused, match="multiple"):
        store.simulate_order("btc_20251201_00", side="bid", size=0.001, price=90291.05, after_block=100)


def test_queue_position_never_rises_for_a_resting_order(store):
    q = store.queue_position("btc_20251201_00", side="bid", size=0.001, after_block=100, horizon_blocks=500)
    ahead = [x["ahead"] for x in q["trajectory"]]
    assert ahead and all(b <= a for a, b in pairwise(ahead))
    assert q["order"]["final_status"] == "filled"


def test_after_block_must_leave_room_for_latency(store):
    with pytest.raises(Refused, match="after_block"):
        store.simulate_order("btc_20251201_00", side="bid", size=0.001, after_block=1_775)


def test_over_mcp():
    async def run():
        async with Client(server.mcp) as c:
            tools = {t.name: t for t in (await c.list_tools()).tools}
            assert set(tools) == {"load_window", "book", "simulate_order", "queue_position"}
            for name in ("simulate_order", "queue_position"):
                d = tools[name].description.lower()
                assert "invisible" in d and "docs/fidelity.md" in d
            assert "docs/sorted-labels.md" in tools["simulate_order"].description
            bad = await c.call_tool("book", {"window": "nope"})
            assert bad.is_error
            ok = await c.call_tool("load_window", {"stem": STEM})
            assert not ok.is_error and ok.structured_content["verified"] is True
            sim = await c.call_tool(
                "simulate_order", {"window": "btc_20251201_00", "side": "ask", "size": 0.001, "after_block": 50}
            )
            assert not sim.is_error
            assert sim.structured_content["order"]["side"] == "ask"

    asyncio.run(run())


def test_window_id_collision_preserves_existing_windows(tmp_path):
    store = Store()
    stems = [tmp_path / name / stem for name, stem in (("a", "btc_x"), ("b", "btc_x-2"), ("c", "btc_x"))]
    for stem in stems:
        stem.parent.mkdir()
        for suffix in SUFFIXES.values():
            shutil.copy(STEM + suffix, str(stem) + suffix)
    ids = [store.load(str(stem))["window"] for stem in stems]
    assert len(set(ids)) == len(stems)
    for stem, wid in zip(stems, ids, strict=True):
        assert store.load(str(stem))["window"] == wid
        assert store.get(wid).stem == stem.name


def test_runs_on_the_bindings_in_this_repository():
    # The requirement once capped hyperghost below the current release, so
    # installing this package replaced the build under test with an old one.
    import re
    from importlib.metadata import version

    cargo = (Path(__file__).resolve().parents[2] / "python/Cargo.toml").read_text()
    here = re.search(r'^version = "([^"]+)"', cargo, re.M).group(1)
    assert version("hyperghost") == here


def test_caveats_do_not_contradict_each_other():
    # Withdrawn in 0.5.0 (docs/corrections.md): an order the data never
    # touches cannot make a resting order fill too early.
    text = " ".join(CAVEATS)
    assert "too early" not in text
    assert "not high" not in text
