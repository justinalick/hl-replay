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


def test_missing_priority_target_cannot_create_a_phantom_order(watch):
    orders = [dict(side="B", limitPx="100", oid=1, sz="3"),
              dict(side="B", limitPx="99", oid=2, sz="2")]
    book = watch.Book(dict(height=1, levels=[orders, []]))

    def insert_at(px, target):
        add = dict(side="B", px=px, oid=3, raw_book_diff={"new": {"sz": "1", "insertBefore": target}})
        book.apply(dict(height=2, book_diffs=[add]))

    # A target at another price is just as unusable as an unknown ID.
    for px, target in [("100", 2), ("100", 7), ("98", 1)]:
        with pytest.raises(ValueError, match="insertBefore"):
            insert_at(px, target)
        assert book.levels["B"] == {"100": {1: "3"}, "99": {2: "2"}}
        assert 3 not in book.where
        assert book.at == 1
    insert_at("100", 1)
    assert list(book.levels["B"]["100"]) == [3, 1]
    assert book.where[3] == ("B", "100")


def test_short_response(watch):
    with patch("urllib.request.urlopen", side_effect=http.client.IncompleteRead(b"partial")):
        assert watch.get("base")[0] == 0


def test_unhealthy_reason(watch):
    import io
    import urllib.error

    error = urllib.error.HTTPError("base", 503, "busy", {}, io.BytesIO(b"stale"))
    with patch("urllib.request.urlopen", side_effect=error):
        assert watch.get("base") == (503, "stale")


@pytest.mark.parametrize("what", ["remove", {"update": {"origSz": "3", "newSz": "2"}}])
@pytest.mark.parametrize("wrong", [dict(side="A"), dict(px="99")])
def test_existing_order_diffs_must_match_the_resting_level(watch, what, wrong):
    order = dict(side="B", limitPx="100", oid=1, sz="3")
    book = watch.Book(dict(height=1, levels=[[order], []]))
    change = dict(side="B", px="100", oid=1, raw_book_diff=what)
    with pytest.raises(ValueError, match="resting"):
        book.apply(dict(height=2, book_diffs=[dict(change, **wrong)]))
    assert book.levels["B"] == {"100": {1: "3"}}
    assert book.where == {1: ("B", "100")}
    assert book.at == 1
    book.apply(dict(height=2, book_diffs=[change]))
    assert book.levels["B"] == ({} if what == "remove" else {"100": {1: "2"}})


def test_soak_client_reports_an_inconsistent_removal(watch, monkeypatch):
    import json
    from contextlib import nullcontext
    from queue import SimpleQueue

    import live_soak

    class Stream(list):
        s = nullcontext()

        def send(self, *args):
            pass

    order = dict(side="B", limitPx="100", oid=1, sz="3")
    snapshot = dict(height=1, levels=[[order], []])
    change = dict(side="A", px="100", oid=1, raw_book_diff="remove")
    update = dict(height=2, book_diffs=[change])
    ws = Stream([json.dumps(dict(channel="l4Book", data=d))
                 for d in (dict(Snapshot=snapshot), dict(Updates=update))])
    monkeypatch.setattr(live_soak.signal, "signal", lambda *args: None)
    out = SimpleQueue()
    # A second connection would mean the first one silently accepted the diff.
    with patch.object(live_soak, "WebSocket", side_effect=[ws]), patch.object(live_soak.time, "sleep"):
        with pytest.raises(ValueError, match="resting"):
            live_soak.client(0, out)
    assert [out.get_nowait()[0] for _ in range(3)] == ["snapshot", "digest", "broken"]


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


@pytest.mark.parametrize("first, late", [("update", 12), ("update", 11), ("status", 11)])
def test_watcher_refuses_changes_to_a_completed_height(watch, first, late):
    import json

    class Stream(list):
        def send(self, *args):
            pass

    def update(h):
        changes = dict(coin="SOL", height=h, book_diffs=[])
        return json.dumps(dict(channel="l4Book", data=dict(Updates=changes)))

    snapshot = dict(coin="SOL", height=10, levels=[[], []])
    start = json.dumps(dict(channel="l4Book", data=dict(Snapshot=snapshot)))
    status = json.dumps(dict(channel="status", data=dict(head=12)))
    initial = [start, status if first == "status" else update(12)]
    marks = []
    with pytest.raises(ValueError, match="height"):
        watch.books_of(Stream(initial + [update(late)]), ["SOL"],
                       mark=lambda c, book, h: marks.append(h))
    assert len(marks) == 1
    # Quiet blocks need no update, and status can repeat the same head.
    watch.books_of(Stream(initial + [status, status, update(20)]), ["SOL"])
    with pytest.raises(ValueError, match="height"):
        watch.books_of(Stream(initial + [update(20), status]), ["SOL"])
