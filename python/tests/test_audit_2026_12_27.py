"""Findings of the 2026-12-27 audit, each reproduced before it was fixed."""

from __future__ import annotations

import json
import re
from pathlib import Path

import pytest

import hyperghost
from hyperghost import kit

ROOT = Path(__file__).resolve().parents[2]


class Bids(hyperghost.Strategy):
    """``n`` equal bids at one price, 5 cents under the first best bid."""

    def __init__(self, n):
        self.n = n

    def on_start(self, ctx):
        for _ in range(self.n):
            ctx.submit("bid", round(ctx.best_bid - 0.05, 3), 500, "alo")


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


def bought(replay, n, **options):
    return replay.simulate(Bids(n), latency=2, **options).fills["sz"].sum()


def test_open_orders_share_what_traded_unless_told_otherwise(sol):
    # One order: the modes agree. Fifty: the recorded flow could give them
    # 6,721.81 SOL. Up to 0.13.0 the default gave each order the same lots.
    for options in ({}, {"impact": True}, {"flow": "per_order"}):
        assert bought(sol, 1, **options) == pytest.approx(500)
    assert bought(sol, 50) == pytest.approx(6721.81)
    assert bought(sol, 50, impact=True) == pytest.approx(6721.81)
    assert bought(sol, 50, flow="per_order") == pytest.approx(25_000)


def test_the_caveat_follows_the_flow_option(sol):
    def text(**options):
        sim = sol.simulate(hyperghost.Strategy(), **options)
        return " ".join(c["text"] for c in sim.caveats)

    assert "Open orders share what traded" in text()
    assert "same traded size" not in text() + text(impact=True)
    assert "same traded size" in text(flow="per_order")
    for doc in ("docs/limits.md", "docs/fidelity.md", "docs/index.md", "docs/kit.md"):
        page = " ".join((ROOT / doc).read_text(encoding="utf-8").split())
        assert "share what traded" in page, doc
        if doc != "docs/fidelity.md":  # quotes the old line as withdrawn
            assert "never high" not in page, doc


def test_no_rust_doc_says_oxford_fill_rates_are_an_upper_bound():
    # Withdrawn in 0.5.0 (docs/corrections.md, row 0.4.1).
    for path in sorted((ROOT / "src").rglob("*.rs")):
        words = re.sub(r"\s*\n\s*//[/!]\s*", " ", path.read_text(encoding="utf-8"))
        assert not re.search(r"fill rates? (are|is) an upper bound", words), path.name


def test_an_archive_without_statuses_loads(tmp_path):
    files = [{"stream": s, "path": p, "from": 1, "to": 2}
             for s, p in (("diffs", "d"), ("fills", "f"), ("checkpoint", "c0"), ("checkpoint", "c1"))]
    for f in files:
        (tmp_path / f["path"]).write_text("")
    (tmp_path / "manifest.json").write_text(
        json.dumps({"market": "SOL", "sz_decimals": 2, "files": files}))
    _, paths = kit._archive_paths(tmp_path)
    assert paths["statuses"] is None
    assert len(paths["checkpoints"]) == 2
