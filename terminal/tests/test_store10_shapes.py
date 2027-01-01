"""Malformed collections cannot masquerade as empty feed updates."""

import json
from contextlib import closing, nullcontext
from unittest.mock import Mock

import pytest
from hl_market import feed, store


@pytest.mark.parametrize(
    "frame",
    [
        {"channel": "trades", "data": {}},
        {"channel": "trades", "data": ""},
        *[
            {"channel": "l2Book", "data": {"time": 1, "coin": "BTC", "levels": levels}}
            for levels in [[{}, []], [[], ""], [[], {}]]
        ],
    ],
)
def test_malformed_array_interrupts_capture(tmp_path, monkeypatch, frame):
    ws = Mock()
    ws.recv.side_effect = [json.dumps(frame), json.dumps({"channel": "pong"})]
    monkeypatch.setattr(feed, "connect", lambda *a, **k: nullcontext(ws))
    with closing(store.open_db(tmp_path / "db", True)) as db:
        feed.capture(
            db, ["BTC"], stop=lambda: ws.recv.call_count >= 2,
            pause=lambda delay: None,
        )
        assert [r["kind"] for r in store.read(db)] == ["gap"] * 4


def test_empty_feed_arrays_are_valid():
    assert not feed.decode({"channel": "trades", "data": []}, 1, ["BTC"])
    book = {"coin": "BTC", "time": 1, "levels": [[], []]}
    rows = feed.decode({"channel": "l2Book", "data": book}, 1, ["BTC"])
    assert rows[0][-1] == {"bids": [], "asks": []}
