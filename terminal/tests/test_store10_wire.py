"""Prices and quantities must not lose decimal digits during JSON parsing."""

import io
from contextlib import closing, nullcontext
from unittest.mock import Mock

import pytest
from hl_market import feed, store


@pytest.mark.parametrize("channel, field", [("trades", "px"), ("activeAssetCtx", "markPx")])
def test_websocket_price_preserves_decimal_value(channel, field, tmp_path, monkeypatch):
    number = "100.000000000000001"
    if channel == "trades":
        data = '[{"coin":"BTC","px":%s,"sz":1.25,"side":"B","tid":8,"time":1}]' % number
    else:
        data = '{"coin":"BTC","ctx":{"markPx":%s}}' % number
    ws = Mock()
    ws.recv.return_value = '{"channel":"%s","data":%s}' % (channel, data)
    monkeypatch.setattr(feed, "connect", lambda *a, **k: nullcontext(ws))
    with closing(store.open_db(tmp_path / "db", True)) as db:
        feed.capture(db, ["BTC"], stop=lambda: ws.recv.called)
        row = store.read(db)[1]
        assert str(row["data"][field]) == number


def test_http_book_preserves_distinct_quotes(tmp_path, monkeypatch):
    raw = b'{"coin":"BTC","time":1,"levels":[[{"px":1.0000000000000001,"sz":0.5}],[]]}'
    monkeypatch.setattr(feed, "urlopen", lambda *a, **k: io.BytesIO(raw))
    with closing(store.open_db(tmp_path / "db", True)) as db:
        feed.snapshot(db, ["BTC"])
        assert store.read(db)[1]["data"]["bids"] == [["1.0000000000000001", "0.5"]]


@pytest.mark.parametrize("amount, expected", [("1e-400", None), ("1.25", 1.25)])
def test_context_rejects_underflow_and_keeps_ordinary_numbers(
    tmp_path, monkeypatch, amount, expected
):
    ws = Mock()
    ws.recv.return_value = (
        '{"channel":"activeAssetCtx","data":{"coin":"BTC","ctx":{"funding":%s}}}'
        % amount
    )
    monkeypatch.setattr(feed, "connect", lambda *a, **k: nullcontext(ws))
    with closing(store.open_db(tmp_path / "db", True)) as db:
        feed.capture(db, ["BTC"], stop=lambda: ws.recv.called)
        events = store.read(db)
        if expected is None:
            assert [r["kind"] for r in events] == ["gap", "gap"]
        else:
            assert events[1]["data"]["funding"] == expected
