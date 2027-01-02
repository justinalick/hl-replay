"""Concurrent book requests should not repeat a full replay."""

from concurrent.futures import ThreadPoolExecutor
from threading import Event

import pytest

from hyperghost_mcp.core import Store


@pytest.mark.parametrize("second", [4, 10])
def test_coalesce_parallel_requests(monkeypatch, second):
    store = Store()
    name = store.load("fixture")["window"]
    window = store.get(name)
    top = type(window.replay).top_of_book
    calls = []
    started, repeated = Event(), Event()

    def slow(self, depth):
        calls.append(depth)
        if len(calls) == 1:
            started.set()
            repeated.wait(timeout=0.25)
        else:
            repeated.set()
        return top(self, depth=depth)

    monkeypatch.setattr(type(window.replay), "top_of_book", slow)
    with ThreadPoolExecutor(max_workers=2) as pool:
        a = pool.submit(store.book, name, depth=10)
        assert started.wait(timeout=5)
        b = pool.submit(store.book, name, depth=second)
        assert a.result() == store.book(name, depth=10)
        assert b.result() == store.book(name, depth=second)
    assert calls == [10]
    assert store.book(name, depth=4)["blocks"][0]["bids"] == a.result()["blocks"][0]["bids"][:4]
    assert calls == [10]
