"""Inclusive depth and movement thresholds at exact decimal boundaries."""

import json

import pytest

from hl_market.scanner import Scanner, book_values


def update(scanner, t, p, q):
    return scanner.step({
        "kind": "book", "coin": "SOL", "seq": t, "recv": t,
        "data": {"bids": [[p, q]], "asks": [["100.01", "1"]]},
    })


@pytest.mark.parametrize(
    ("size", "expected"),
    [("0.281", []), ("0.28", ["bid_thinning"]), ("0.279", ["bid_thinning"])],
)
def test_bid_thinning(size, expected):
    scanner = Scanner()
    assert not update(scanner, 1, "99.99", "0.7")
    alerts = update(scanner, 2, "99.99", size)
    assert [a["rule"] for a in alerts] == expected
    if size == "0.28":
        assert alerts[0]["values"]["bid_drop_pct"] == 60
        json.dumps(alerts, allow_nan=False)


def test_visible_depth_rounds_only_at_output():
    book = {"bids": [["99.99", "0.3"]], "asks": [["100.01", "1"]]}
    assert book_values(book)["bid_usd"] == 29.997
    scanner = Scanner([{"name": "rise", "all": [["move_bps", ">=", 1]]}])
    assert not update(scanner, 1, "99.99", "1")
    alerts = update(scanner, 2, "100.01", "1")
    assert alerts == []  # locked book resets the preceding quote
    assert not update(scanner, 3, "99.99", "1")
    event = {
        "kind": "book", "coin": "SOL", "seq": 4, "recv": 4,
        "data": {"bids": [["100", "1"]], "asks": [["100.02", "1"]]},
    }
    assert scanner.step(event)[0]["values"]["move_bps"] == 1


@pytest.mark.parametrize("bad", ["NaN", "Infinity", "1e1000000", "0"])
def test_invalid_ask_does_not_publish_depth(bad):
    assert book_values({"bids": [[1, 1]], "asks": [[bad, 1]]}) is None


def test_depth_just_above_threshold_survives_comparison():
    s = Scanner([{"name": "size", "all": [["bid_usd", ">", 100]]}])
    assert not update(s, 1, "100", "1")
    assert update(s, 2, "100", "1.0000000000000000001")


@pytest.mark.parametrize("zeros", [51, 120])
def test_long_size_cannot_round_onto_the_threshold(zeros):
    s = Scanner([{"name": "size", "all": [["bid_usd", ">", 100]]}])
    assert not update(s, 1, "100", "1")
    assert update(s, 2, "100", "1." + "0" * zeros + "1")
