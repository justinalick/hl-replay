from pathlib import Path

import polars as pl
import pytest

import hl_replay

FIX = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "oxford"


@pytest.fixture(scope="module")
def replay():
    return hl_replay.OxfordReplay(
        FIX / "btc_20251201_00_book_diffs.jsonl.gz",
        FIX / "btc_20251201_00_order_statuses.bin.gz",
        FIX / "btc_20251201_00_trades.jsonl.gz",
        coin="BTC",
    )


def test_report(replay):
    assert replay.report["events"] == 173_367
    assert replay.report["ts_groups"] == 1_776
    assert replay.report["fills"] == 3_253
    assert replay.report["resizes"] == 9


def test_events(replay):
    ev = replay.events()
    assert ev.height == 173_367
    assert ev["ts_ns"].is_sorted()
    counts = dict(ev.group_by("kind").len().iter_rows())
    assert counts["fill"] == 3_253
    assert counts["resize"] == 9
    assert ev.filter(pl.col("kind") == "add")["size_after"].min() > 0


def test_batches(replay):
    chunks = list(replay.batches(depth=2, chunk_batches=1_000))
    assert [c.height for c in chunks] == [1_000, 1_000, 727]
    top = pl.concat(chunks)
    assert top["batch"].to_list() == list(range(2_727))
    assert (top["bid_px_0"] < top["ask_px_0"]).all()
    assert (top["bid_px_1"] < top["bid_px_0"]).all()
    assert top.equals(replay.top_of_book(depth=2))


def test_bad_coin():
    with pytest.raises(ValueError):
        hl_replay.OxfordReplay(
            FIX / "btc_20251201_00_book_diffs.jsonl.gz",
            FIX / "btc_20251201_00_order_statuses.bin.gz",
            FIX / "btc_20251201_00_trades.jsonl.gz",
            coin="DOGE",
        )
