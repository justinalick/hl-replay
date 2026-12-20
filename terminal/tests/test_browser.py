"""Run with Playwright Chromium installed, or set HL_CHROMIUM."""

import os
import threading
import time
from contextlib import closing

import pytest
from hl_market import store, web

pw = pytest.importorskip("playwright.sync_api")


@pytest.fixture
def browser_page():
    with pw.sync_playwright() as api:
        browser = api.chromium.launch(executable_path=os.getenv("HL_CHROMIUM"))
        page = browser.new_page()
        page.set_default_timeout(5000)
        errors = []
        page.on("pageerror", lambda error: errors.append(str(error)))
        try:
            yield page
            assert not errors
        finally:
            browser.close()


def display(page, tape):
    server = web.server(tape, 0)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    page.goto(f"http://127.0.0.1:{server.server_port}")
    return server


def book(c, t, px):
    return c, "book", t, t - 10, {"bids": [[px, 1]], "asks": [[px + 1, 1]]}


def test_failed_switch_clears_prices(tmp_path, browser_page):
    path = tmp_path / "data"
    now = int(time.time() * 1000)
    with closing(store.open_db(path, True)) as db:
        store.append(db, [book("BTC", now, 99000), book("ETH", now, 3000)])
    page = browser_page
    page.route("**/data?coin=ETH*", lambda route: route.abort())
    with display(page, web.Tape(path)) as server:
        try:
            page.wait_for_selector("#book div")
            assert "99000" in page.inner_text("#book")
            assert "ingestion lag" in page.inner_text("#health")
            page.select_option("#coin", "ETH")
            page.get_by_text("DISCONNECTED", exact=True).wait_for()
            for name in ["book", "stats", "foot", "alerts", "trades"]:
                assert not page.inner_text("#" + name)
            page.select_option("#coin", "BTC")
            page.wait_for_selector("#book div")
        finally:
            server.shutdown()


def test_replay_switch_as_of_and_equal_timestamps(tmp_path, browser_page):
    from hl_market.replay import Replay

    path = tmp_path / "data"
    with closing(store.open_db(path, True)) as db:
        store.append(
            db,
            [
                book("BTC", 100, 99000),
                book("ETH", 200, 3000),
                book("BTC", 300, 98000),
                book("ETH", 300, 3500),
                book("SOL", 400, 50),
            ],
        )
    page = browser_page
    with display(page, Replay(path, at=1)) as server:
        try:
            page.get_by_text("#1 · book", exact=False).wait_for()
            page.click("#next")
            page.get_by_text("#3 · book", exact=False).wait_for()
            page.select_option("#coin", "ETH")
            page.get_by_text("#2 · book", exact=False).wait_for()
            assert "3000" in page.inner_text("#book")
            assert "3500" not in page.inner_text("#book")
            page.select_option("#coin", "SOL")
            page.get_by_text("No earlier observation", exact=False).wait_for()
            assert not page.inner_text("#book")
            page.select_option("#coin", "BTC")
            page.get_by_text("#3 · book", exact=False).wait_for()
        finally:
            server.shutdown()


def test_analysis_pins_and_rewinds(tmp_path, browser_page):
    from hl_market.replay import Replay

    path = tmp_path / "data"
    with closing(store.open_db(path, True)) as db:
        store.append(db, [book("BTC", 100, 100), book("BTC", 200, 110)])
    page = browser_page
    with display(page, Replay(path, at=2)) as server:
        try:
            page.get_by_text("#2 · book", exact=False).wait_for()
            page.click("#lab summary")
            page.click("#sweep button")
            page.get_by_text("VWAP 111", exact=False).wait_for()
            page.click("#prev")
            page.get_by_text("#1 · book", exact=False).wait_for()
            assert not page.inner_text("#analysis")
        finally:
            server.shutdown()


def test_invalid_top_and_equivalent_price_strings(tmp_path, browser_page):
    path = tmp_path / "data"
    now = int(time.time() * 1000)
    with closing(store.open_db(path, True)) as db:
        store.append(
            db,
            [
                ("BTC", "book", now, now, {"bids": [[101, 1]], "asks": [[99, 1]]}),
                *[
                    (
                        "BTC",
                        "trade",
                        now,
                        now,
                        {"px": px, "sz": 1, "side": "B", "tid": n},
                    )
                    for n, px in enumerate(["100.0", "100.00"])
                ],
            ],
        )
    with display(browser_page, web.Tape(path)) as server:
        try:
            browser_page.wait_for_selector("#foot div")
            assert browser_page.locator("#foot div").count() == 1
            assert "STALE" in browser_page.inner_text("#health")
            assert not browser_page.inner_text("#book")
        finally:
            server.shutdown()


def test_export_stays_in_visible_session(tmp_path, browser_page):
    import json

    from hl_market.replay import Replay

    path = tmp_path / "data"
    with closing(store.open_db(path, True)) as db:
        store.append(
            db, [book("BTC", 1, 90), ("BTC", "gap", 2, None, {}), book("BTC", 3, 100)]
        )
    page = browser_page
    with display(page, Replay(path, at=3)) as server:
        try:
            page.get_by_text("#3 · book", exact=False).wait_for()
            with page.expect_download() as download:
                page.click("#save")
            data = json.loads(download.value.path().read_text())
            assert [e["seq"] for e in data["events"]] == [2, 3]
            assert [a["seq"] for a in data["alerts"]] == [3]
        finally:
            server.shutdown()


def test_reconnect_resumes_after_last_published_block(tmp_path, browser_page):
    path = tmp_path / "data"
    now = int(time.time() * 1000)
    row = book("BTC", now, 100)
    row[-1].update(source="node-live", block=10, orders=1, executions=0)
    with closing(store.open_db(path, True)) as db:
        store.append(db, [row])
    page = browser_page
    requests = []

    def intercept(route):
        requests.append(route.request.url)
        if len(requests) == 2:
            route.abort()
        else:
            route.continue_()

    page.route("**/data?*", intercept)
    with web.server(web.Tape(path), 0) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with page.expect_response(
                lambda r: "/data?" in r.url and len(requests) >= 3
            ):
                page.goto(f"http://127.0.0.1:{server.server_port}")
            assert "after=1" in requests[2]
            page.wait_for_selector("#book div")
        finally:
            server.shutdown()
