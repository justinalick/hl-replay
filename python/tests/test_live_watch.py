"""The external watcher must survive outages of the process it measures."""

import http.client
from pathlib import Path
from unittest.mock import patch

import pytest


@pytest.fixture
def watch(monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts"))
    import live_watch

    return live_watch


@pytest.mark.parametrize("response", [
    (0, "<urlopen error [Errno 111] Connection refused>"),
    (503, "proxy error 123"),
    (200, "# empty"),
    (200, "hyperghost_serving 1\nbroken"),
    (200, "hyperghost_serving 1\nx NaN"),
    (200, "hyperghost_serving 1\nx Inf"),
    (200, "hyperghost_serving 1\nhyperghost_serving 0"),
])
def test_failure_then_recovery(watch, response):
    rows = []
    good = (200, '# HELP example\nhyperghost_serving 1\nx{part="a b"} 1e3\n')
    with patch.object(watch, "get", side_effect=[(503, "down"), response, (200, "ok"), good]):
        for _ in range(2):
            watch.sample("base", lambda kind, **row: rows.append(row))
    assert rows[0]["values"] == {} and rows[0]["metrics_error"]
    assert rows[0]["health"] == 503
    assert rows[1] == dict(health=200, why=None,
                           values={"hyperghost_serving": 1, 'x{part="a b"}': 1000})


def test_short_response(watch):
    with patch("urllib.request.urlopen", side_effect=http.client.IncompleteRead(b"partial")):
        assert watch.get("base")[0] == 0


def test_unhealthy_reason(watch):
    import io
    import urllib.error

    error = urllib.error.HTTPError("base", 503, "busy", {}, io.BytesIO(b"stale"))
    with patch("urllib.request.urlopen", side_effect=error):
        assert watch.get("base") == (503, "stale")


def test_duplicate_snapshot_order_cannot_collapse_into_a_valid_book(watch):
    order = dict(side="B", limitPx="100", oid=1, sz="3")
    with pytest.raises(ValueError, match="duplicate"):
        watch.Book(dict(height=1, levels=[[order, order], []]))


def test_readding_a_live_order_cannot_leave_an_orphan_level(watch):
    order = dict(side="B", limitPx="100", oid=1, sz="3")
    book = watch.Book(dict(height=1, levels=[[order], []]))
    add = dict(side="B", px="99", oid=1, raw_book_diff={"new": {"sz": "2"}})
    with pytest.raises(ValueError, match="duplicate"):
        book.apply(dict(height=2, book_diffs=[add]))
    assert book.levels["B"] == {"100": {1: "3"}}
    book.apply(dict(height=2, book_diffs=[dict(oid=1, raw_book_diff="remove"), add]))
    assert book.levels["B"] == {"99": {1: "2"}}
