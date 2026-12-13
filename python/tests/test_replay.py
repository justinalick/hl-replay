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
    assert replay.report["blocks"] == 1_776
    assert replay.report["blocks_with_several_batches"] == 6
    assert replay.report["modifies"] == 933
    assert replay.report["fills"] == 3_253
    # 175 fills were taken by TWAP slices, which have no order status. 60 of
    # them leave the resting order on the book, so only the trade file dates
    # them.
    assert replay.report["fills_time_confirmed"] == 3_253 - 60
    assert replay.report["fills_size_confirmed"] == 2_504
    assert replay.report["resizes"] == 9


def test_events(replay):
    ev = replay.events()
    assert ev.height == 173_367
    assert ev["ts_ns"].is_sorted()
    counts = dict(ev.group_by("kind").len().iter_rows())
    assert counts["fill"] == 3_253
    assert counts["resize"] == 9
    assert ev.filter(pl.col("kind") == "add")["size_after"].min() > 0


def test_events_have_a_class(replay):
    ev = replay.events()
    counts = dict(ev.group_by("class").len().iter_rows())
    assert set(counts) == {"lead", "maker", "cancel", "taker"}
    assert sum(counts.values()) == 173_367
    # A modify is sorted by the order it places: 889 cancels run as makers.
    cancels = ev.filter(pl.col("remove_reason") == "cancel")
    assert cancels.filter(pl.col("class") == "maker").height == 889


def test_blocks(replay):
    chunks = list(replay.blocks(depth=2, chunk_blocks=1_000))
    assert [c.height for c in chunks] == [1_000, 776]
    top = pl.concat(chunks)
    assert top["block"].to_list() == list(range(1_776))
    assert top["ts_ns"].is_sorted() and top["ts_ns"].n_unique() == 1_776
    assert top["batches"].sum() == 1_782
    n_events = sum(top[c].sum() for c in ("n_lead", "n_maker", "n_cancel", "n_taker"))
    assert n_events == 173_367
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
