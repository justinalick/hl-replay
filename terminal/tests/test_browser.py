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
