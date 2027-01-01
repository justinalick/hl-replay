"""Findings of the audit of the Python research tools (2026-12-24), each
pinned by a test that failed before its fix."""

import json
import shutil
from pathlib import Path

import polars as pl
import pytest

import hyperghost
from hyperghost import data, kit, metrics

SEED, END = 1_260_150_000, 1_260_160_000


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


# --- kit.PassiveThenCross ---------------------------------------------------


@pytest.mark.parametrize("latency", [1, 2, 3])
def test_passive_then_cross_crosses_at_any_latency(sol, latency):
    """A bid far under the market never fills passively, so after `patience`
    blocks the whole size must go out as one IOC. At latency 2 or more the
    cancel had not landed one block later, and the IOC was never sent."""
    top = sol.top_of_book()
    limit = round(top["ask_px_0"].max() + 0.5, 3)

    class FarBid(kit.PassiveThenCross):
        def on_block(self, ctx):
            if self.calls == 0 and ctx.best_bid is not None:
                # Rest one dollar under the touch instead of at it.
                self.calls += 1
                ctx.submit("bid", round(ctx.best_bid - 1, 3), self.size, "alo")
                return
            super().on_block(ctx)

    s = FarBid("buy", 5.0, limit, patience=50)
    sim = sol.simulate(s, latency=latency)
    assert s.crossed
    assert sim.pnl["position"] == pytest.approx(5.0)
    assert sim.fills["liquidity"].to_list() == ["taker"] * sim.fills.height
    assert sim.orders["tif"].to_list() == ["alo", "ioc"]


# --- kit.InventorySkew ------------------------------------------------------


class _Ctx:
    """The part of a Context that `quotes` reads."""

    def __init__(self, bid, ask):
        self.best_bid, self.best_ask = bid, ask


def test_inventory_skew_moves_both_quotes_against_the_position():
    """Documented as moving both quotes by `skew` per unit held. The quote
    that reduces the position stayed at the touch whatever the spread."""
    s = kit.InventorySkew(size=1, skew=0.002, tick=0.001)
    s.position = 2.0  # long: both quotes 0.004 lower
    assert s.quotes(_Ctx(100.000, 100.010)) == (pytest.approx(99.996), pytest.approx(100.006))
    s.position = -2.0  # short: both 0.004 higher
    assert s.quotes(_Ctx(100.000, 100.010)) == (pytest.approx(100.004), pytest.approx(100.014))


def test_inventory_skew_never_quotes_through_the_other_side():
    """Post-only quotes must not cross: the reducing quote stops one tick
    inside the opposite touch, and stays at the touch on a one-tick spread."""
    s = kit.InventorySkew(size=1, skew=0.002, tick=0.001)
    s.position = 50.0  # a 0.1 shift on a 0.01 spread
    bid, ask = s.quotes(_Ctx(100.000, 100.010))
    assert ask == pytest.approx(100.001) and bid == pytest.approx(99.900)
    s.position = -50.0
    bid, ask = s.quotes(_Ctx(100.000, 100.010))
    assert bid == pytest.approx(100.009) and ask == pytest.approx(100.110)
    s.position = 50.0
    assert s.quotes(_Ctx(100.000, 100.001))[1] == pytest.approx(100.001)


def test_inventory_skew_runs_on_real_data_and_only_makes(sol):
    """Every skewed quote is on the price grid (an off-grid price raises)
    and post-only: the baseline never takes."""
    s = kit.InventorySkew(size=0.5, skew=0.004, max_position=50)
    sim = sol.simulate(s, latency=1)
    assert sim.fills.height > 0
    assert set(sim.fills["liquidity"].to_list()) == {"maker"}


def test_passive_then_cross_with_patience_one(sol):
    """`patience=1` never cancelled and never crossed: the first block only
    places the passive order."""
    limit = round(sol.top_of_book()["ask_px_0"].max() + 0.5, 3)
    s = kit.PassiveThenCross("buy", 500.0, limit, patience=1)
    sim = sol.simulate(s, latency=2)
    assert s.crossed and sim.pnl["position"] == pytest.approx(500.0)
    assert "taker" in set(sim.fills["liquidity"].to_list())


# --- kit.sweep --------------------------------------------------------------

_SWEEP = {
    "strategy": "join_touch",
    "grid": {"size": [0.2]},
    "train": [{"label": "SOL", "fixture": "SOL"}],
    "test": [{"label": "GOLD", "fixture": "xyz:GOLD"}],
}


@pytest.mark.parametrize("change, message", [
    ({"train": []}, "training window"),
    ({"select": "sharpe"}, "select"),
    ({"select": "window"}, "select"),
])
def test_sweep_checks_its_config_before_running(monkeypatch, change, message):
    """An empty training list died with a KeyError, and an unknown or
    non-numeric `select` only after every training run had finished."""
    def unexpected(*a, **k):
        raise AssertionError("ran a simulation before checking the config")

    monkeypatch.setattr(kit, "_map", unexpected)
    with pytest.raises(ValueError, match=message):
        kit.sweep({**_SWEEP, **change})


# --- kit.decompose ----------------------------------------------------------


class _Top:
    def __init__(self, mids):
        self._m = mids

    def top_of_book(self):
        return pl.DataFrame({"bid_px_0": [m - 1.0 for m in self._m], "ask_px_0": [m + 1.0 for m in self._m]})


class _Sim:
    def __init__(self, fills, mark):
        self.fills = pl.DataFrame(fills, schema={"block": pl.Int64, "side": pl.String, "px": pl.Float64,
                                                 "sz": pl.Float64}, orient="row")
        pos = sum(sz if side == "bid" else -sz for _, side, _, sz in fills)
        cash = sum(-px * sz if side == "bid" else px * sz for _, side, px, sz in fills)
        self.pnl = {"mark": mark, "fees": 0.0, "net": cash + pos * mark, "position": pos}


def test_decompose_counts_fills_whose_horizon_runs_past_the_end():
    """A fill fewer than `horizon_blocks` blocks before the end has its
    markout measured to the last block instead: a shorter horizon. The
    split reported nothing about it."""
    mids = [100.0, 101.0, 102.0, 103.0, 104.0, 105.0]
    sim = _Sim([(1, "bid", 100.0, 1.0), (4, "bid", 104.0, 1.0)], mark=105.0)
    d = kit.decompose(_Top(mids), sim, horizon_blocks=3)
    assert d["horizon_truncated"] == 1  # the fill in block 4: 4 + 3 > 5
    assert d["markout"] == pytest.approx((104.0 - 100.0) + (105.0 - 103.0))
    assert kit.decompose(_Top(mids), sim, horizon_blocks=1)["horizon_truncated"] == 0


# --- metrics.queue_fill_curve ----------------------------------------------


def _tape(rows):
    return pl.DataFrame(rows, schema={"ts_ns": pl.Int64, "seq": pl.Int64, "oid": pl.Int64, "side": pl.String,
                                      "px": pl.Float64, "kind": pl.String, "size_before": pl.Float64,
                                      "size_after": pl.Float64, "remove_reason": pl.String}, orient="row")


SEED_BOOK = pl.DataFrame(schema={"side": pl.String, "px": pl.Float64, "sz": pl.Float64, "oid": pl.Int64})


def _four_orders(filled_oid):
    """Four adds, each alone at its price (nothing ahead), then two more
    behind them; one of the first four trades."""
    ms = 1_000_000
    rows = [(i * ms, i, 10 + i, "bid", 100.0 - i, "add", None, 1.0, None) for i in range(4)]
    rows += [(4 * ms, 4, 20, "bid", 100.0, "add", None, 1.0, None),
             (5 * ms, 5, 21, "bid", 99.0, "add", None, 1.0, None)]
    px = 100.0 - (filled_oid - 10)
    rows += [(6 * ms, 6, filled_oid, "bid", px, "fill", 1.0, 0.5, None),
             (100 * ms, 7, 999, "ask", 200.0, "add", None, 1.0, None)]
    return _tape(rows)


def test_queue_fill_curve_keeps_tied_orders_in_one_bin():
    """Four orders join with nothing ahead and two with 1.0 ahead. With
    three bins, the four tied orders were cut two and two by row order, so
    which bin showed the fill depended on which of the four traded."""
    curves = [metrics._curve(_four_orders(oid), SEED_BOOK, 10 * 1_000_000, 3) for oid in (10, 11, 12, 13)]
    for c in curves:
        zero = c.filter(pl.col("ahead_min") == 0.0)
        assert zero.height == 1, "orders with the same size ahead are in one bin"
        assert zero["orders"][0] == 4 and zero["filled"][0] == 1
        spans = c.select("ahead_min", "ahead_max").rows()
        assert all(a_max < b_min for (_, a_max), (b_min, _) in zip(spans, spans[1:]))
    assert all(c.equals(curves[0]) for c in curves)


def test_queue_fill_curve_bins_do_not_overlap_on_the_fixtures():
    for market in ("SOL", "xyz:GOLD"):
        r = hyperghost.NodeReplay(**hyperghost.node_fixture_paths(market))
        c = metrics.queue_fill_curve(r, horizon_ms=5000, bins=10)
        spans = c.select("ahead_min", "ahead_max").rows()
        assert all(a_max < b_min for (_, a_max), (b_min, _) in zip(spans, spans[1:]))
        assert c["bin"].to_list() == sorted(c["bin"].to_list())


# --- NodeReplay lookups outside the verified range --------------------------


@pytest.mark.parametrize("block", [SEED - 1, END + 1, 5])
def test_block_lookups_outside_the_verified_range_raise(sol, block, tmp_path):
    """A height before the seed checkpoint or after the last one gave the
    seed or the last book under the requested height: `cost` with a
    warning only, `book_at`, `l2_at` and `save_l4` with none.
    `cost_series` already raised."""
    with pytest.raises(ValueError, match="outside the verified range"):
        sol.book_at(block=block)
    with pytest.raises(ValueError, match="outside the verified range"):
        sol.l2_at(block=block)
    with pytest.raises(ValueError, match="outside the verified range"):
        sol.cost("buy", block=block, size=1)
    out = tmp_path / "book.json"
    with pytest.raises(ValueError, match="outside the verified range"):
        sol.save_l4(str(out), "SOL", block=block)
    assert not out.exists()


def test_block_lookups_inside_the_verified_range_still_work(sol):
    assert sol.book_at(block=SEED).height == 11891  # the seed checkpoint itself
    assert sol.book_at(block=END).height == 11939
    assert sol.l2_at(1, block=SEED + 1).height == 2
    assert sol.cost("buy", block=END, size=1)["block"] == END


# --- data.fetch_node ----------------------------------------------------------


def test_a_failed_fetch_leaves_no_part_file(tmp_path):
    """`fetch_node` says nothing is left half-written, but a file missing
    from the mirror left an empty `.<name>.part` in the destination."""
    fx = hyperghost.node_fixture_paths()
    d = tmp_path / "mirror" / "sol-2026-12-16"
    d.mkdir(parents=True)
    p = Path(fx["diffs"])
    shutil.copy(p, d / p.name)
    files = [{"stream": "diffs", "path": p.name, "from": SEED + 1, "to": END, "bytes": p.stat().st_size,
              "sha256": data._sha256(p)},
             {"stream": "fills", "path": "missing.jsonl.gz", "from": SEED + 1, "to": END, "bytes": 1,
              "sha256": "0" * 64}]
    # Supply a complete interval so this reaches the missing fills file.
    for height, checkpoint in zip((SEED, END), fx["checkpoints"]):
        cp = Path(checkpoint)
        files.append({"stream": "checkpoint", "path": cp.name, "height": height,
                      "bytes": cp.stat().st_size, "sha256": data._sha256(cp)})
    (d / "manifest.json").write_text(json.dumps(
        {"format": "hyperghost-dataset", "version": 1, "market": "SOL", "day": "2026-12-16",
         "from_block": SEED + 1, "to_block": END, "sz_decimals": 2, "files": files}))
    dest = tmp_path / "dest"
    with pytest.raises(data.FetchError):
        data.fetch_node("SOL", "2026-12-16", dest, base_url=tmp_path / "mirror")
    left = sorted(x.name for x in (dest / "sol-2026-12-16").iterdir())
    assert left == [p.name]


def test_sweep_rows_say_how_many_fills_had_a_short_markout_horizon():
    # A horizon longer than the window truncates every fill's markout, and a short
    # held-out window is where a reader most needs to see that in the row itself.
    config = {
        "strategy": "join_touch",
        "grid": {"size": [0.3]},
        "simulate": {"latency": 2},
        "horizon_blocks": 10**6,
        "train": [{"label": "SOL", "fixture": "SOL"}],
        "test": [{"label": "GOLD", "fixture": "xyz:GOLD"}],
    }
    result = kit.sweep(config, workers=1)
    for row in result["train"] + result["test"]:
        assert row["fills"] > 0 and row["horizon_truncated"] == row["fills"]
    config["horizon_blocks"] = 1
    for row in kit.sweep(config, workers=1)["train"]:
        assert 0 <= row["horizon_truncated"] < row["fills"]
    with pytest.raises(ValueError, match="select"):
        kit.sweep({**config, "select": "horizon_truncated"}, workers=1)
