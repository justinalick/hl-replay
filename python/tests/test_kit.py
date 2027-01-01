"""hyperghost.kit: baselines, the PnL split (checked by hand on one fill),
and sweeps that reproduce from their saved config and report held-out
windows only."""

import json
from pathlib import Path

import polars as pl
import pytest

import hyperghost
from hyperghost import kit


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


@pytest.mark.parametrize("strategy", [
    kit.JoinTouch(size=0.5),
    kit.InventorySkew(size=0.5, skew=0.002, max_position=5),
    kit.PassiveThenCross("buy", 20, 54.5, patience=300),
])
def test_the_split_adds_up_to_net(sol, strategy):
    sim = sol.simulate(strategy, latency=2, maker_fee=0.00015, taker_fee=0.00045)
    d = kit.decompose(sol, sim)
    assert sim.fills.height > 0
    assert abs(d["check"]) < 1e-9
    assert d["spread"] + d["markout"] + d["inventory"] - d["fees"] == pytest.approx(sim.pnl["net"])


class _Recorder(kit.JoinTouch):
    """JoinTouch that also notes the mid it sees after each block."""

    def __init__(self, **kw):
        super().__init__(**kw)
        self.seen = {}

    def on_block(self, ctx):
        b, a = ctx.best_bid, ctx.best_ask
        self.seen[ctx.block] = (b + a) / 2 if b and a and b < a else None
        super().on_block(ctx)


def test_the_split_uses_the_mids_the_strategy_saw(sol):
    """The split's terms add up to net whatever mids go in, so the sum
    cannot catch misaligned mids. Pin them: rebuild spread and markout
    from the mids the strategy itself saw in on_block."""
    s = _Recorder(size=0.5)
    sim = sol.simulate(s, latency=2, maker_fee=0.00015)
    assert sim.fills.height > 0
    mids, last = [], None
    for k in range(max(s.seen) + 1):
        last = s.seen.get(k) if s.seen.get(k) is not None else last
        mids.append(last)
    assert kit._mids(sol) == mids
    h = 10
    spread = markout = 0.0
    for i, side, px, sz in zip(sim.fills["block"], sim.fills["side"], sim.fills["px"], sim.fills["sz"]):
        sg = 1.0 if side == "bid" else -1.0
        m0 = mids[i - 1] if i >= 1 and mids[i - 1] is not None else mids[i]
        spread += sg * (m0 - px) * sz
        markout += sg * (mids[min(i + h, len(mids) - 1)] - m0) * sz
    d = kit.decompose(sol, sim, horizon_blocks=h)
    assert d["spread"] == pytest.approx(spread, abs=1e-9)
    assert d["markout"] == pytest.approx(markout, abs=1e-9)


def test_one_fill_by_hand():
    """A fake simulation with one bid fill of 2 at 99 in block 1: mids are
    100 before it, 98 two blocks later, and the final mark is 97."""

    class Book:
        def top_of_book(self):
            return pl.DataFrame({"bid_px_0": [99.0, 99.0, 98.5, 97.5], "ask_px_0": [101.0, 101.0, 99.5, 98.5]})

    class Sim:
        fills = pl.DataFrame({"block": [1], "side": ["bid"], "px": [99.0], "sz": [2.0]})
        pnl = {"mark": 97.0, "fees": 0.03, "net": 2 * (97.0 - 99.0) - 0.03, "position": 2.0}

    d = kit.decompose(Book(), Sim(), horizon_blocks=2)
    assert d["spread"] == pytest.approx(2 * (100 - 99))   # +2: bought 1 under the mid
    assert d["markout"] == pytest.approx(2 * (98 - 100))  # -4: the mid fell 2 after
    assert d["inventory"] == pytest.approx(2 * (97 - 98))  # -2: and 1 more by the end
    assert d["net"] == pytest.approx(-4.03) and abs(d["check"]) < 1e-12


def test_inventory_skew_stops_adding_at_the_limit(sol):
    s = kit.InventorySkew(size=1, max_position=1)
    sol.simulate(s, latency=1)
    assert abs(s.position) <= 3 + 1e-9  # the limit, plus fills of orders still being cancelled


CONFIG = {
    "strategy": "inventory_skew",
    "grid": {"size": [0.3, 0.6], "skew": [0, 0.002]},
    "simulate": {"latency": 2, "maker_fee": 0.00015},
    "train": [{"label": "SOL 2026-12-16", "fixture": "SOL"}],
    "test": [{"label": "xyz:GOLD 2026-12-17", "fixture": "xyz:GOLD"}],
}


def test_sweep_reproduces_from_its_saved_config(tmp_path):
    out = tmp_path / "sweep.json"
    a = kit.sweep(CONFIG, out=out, workers=2)
    assert a["variants_tried"] == 4 and len(a["train"]) == 4
    assert len(a["test"]) == 1 and a["test"][0]["params"] == a["chosen"]
    assert a["chosen"] == max(a["train"], key=lambda r: r["net"])["params"]
    b = kit.sweep(json.loads(out.read_text())["config"], workers=1)
    assert a["train"] == b["train"] and a["test"] == b["test"]
    assert a["config_sha256"] == b["config_sha256"]
    assert a["windows"] == b["windows"]
    assert [(w["role"], w["market"]) for w in a["windows"]] == [("train", "SOL"), ("test", "xyz:GOLD")]
    assert all(w["seed_block"] < w["to_block"] for w in a["windows"])


def test_sweep_breaks_ties_in_grid_order_even_for_equal_python_values(monkeypatch):
    # A strategy can treat False as disabled and 0 as a numeric setting.
    # JSON keeps those variants distinct, though Python considers them equal.
    def score(jobs, workers):
        return [{"params": j["params"], "net": int(j["params"]["setting"] is not False)}
                for j in jobs]

    monkeypatch.setattr(kit, "_map", score)
    result = kit.sweep({**CONFIG, "grid": {"setting": [False, 2, 0]}}, workers=1)
    assert result["variants_tried"] == 3
    assert result["chosen"] == result["test"][0]["params"] == {"setting": 2}


def test_a_sweep_saves_only_what_strict_json_can_hold(tmp_path, monkeypatch):
    """`float("inf")` is how "no position limit" is said in Python, and it
    is the default of `InventorySkew`. In a grid it went into the result
    file as `Infinity`, which is not JSON: jq and JavaScript refuse the
    whole file. Refused before the first run, as walk_forward refuses it;
    kept in memory, the same sweep still runs."""
    unlimited = {**CONFIG, "grid": {"size": [0.3], "max_position": [1, float("inf")]}}
    kept = kit.sweep(unlimited, workers=1)
    assert kept["variants_tried"] == 2 and len(kept["test"]) == 1

    def unexpected(*a, **k):
        raise AssertionError("ran a simulation before checking the config")

    monkeypatch.setattr(kit, "_map", unexpected)
    out = tmp_path / "sweep.json"
    for config in (unlimited, {**CONFIG, "simulate": {"latency": 2, "maker_fee": float("nan")}}):
        with pytest.raises(ValueError, match="not finite"):
            kit.sweep(config, out=out)
    assert not out.exists()


def test_sweep_needs_held_out_windows():
    with pytest.raises(ValueError, match="held-out"):
        kit.sweep({**CONFIG, "test": []})
    with pytest.raises(ValueError, match="overlaps"):
        kit.sweep({**CONFIG, "test": [{"label": "same", "fixture": "SOL"}]})


def test_sweep_test_windows_come_after_training_in_any_market():
    # GOLD's blocks come after SOL's: training on GOLD and testing on SOL
    # would choose on later data than the test, and is refused.
    swapped = {**CONFIG, "train": CONFIG["test"], "test": CONFIG["train"]}
    with pytest.raises(ValueError, match="after every training window"):
        kit.sweep(swapped)


def _two_interval_archive(d, on_disk):
    """A manifest of two intervals, 101..200 and 201..300, with only the
    files of the intervals in ``on_disk`` written."""
    d.mkdir()
    files = []
    for i, (lo, hi) in enumerate(((101, 200), (201, 300))):
        for s in ("diffs", "fills", "statuses"):
            files.append({"stream": s, "path": f"{s}_{lo}.gz", "from": lo, "to": hi})
            if i in on_disk:
                (d / f"{s}_{lo}.gz").write_bytes(b"")
    for h in (100, 200, 300):
        files.append({"stream": "checkpoint", "path": f"ck_{h}.gz", "height": h})
    (d / "manifest.json").write_text(json.dumps({"market": "SOL", "sz_decimals": 2, "from_block": 101,
                                                 "to_block": 300, "files": files}))
    return d


def test_an_archive_window_covers_only_the_intervals_it_holds(tmp_path):
    part = _two_interval_archive(tmp_path / "part", on_disk={1})
    m, p = kit._archive_paths(part)
    assert (m["from_block"], m["to_block"]) == (201, 300)
    assert [Path(x).name for x in p["checkpoints"]] == ["ck_200.gz", "ck_300.gz"]
    full = _two_interval_archive(tmp_path / "full", on_disk={0, 1})
    m, p = kit._archive_paths(full, [150, 160])
    assert (m["from_block"], m["to_block"]) == (101, 200) and len(p["diffs"]) == 1
    # One day split by blocks gives a training and a test window that do not overlap.
    assert kit._bounds({"archive": str(full), "blocks": [101, 200]})[2] <= \
        kit._bounds({"archive": str(full), "blocks": [201, 300]})[1]
    with pytest.raises(FileNotFoundError, match="fetch_node"):
        kit._archive_paths(tmp_path / "missing")


def test_a_sweep_records_what_each_archive_window_read(tmp_path):
    full = _two_interval_archive(tmp_path / "full", on_disk={0, 1})
    a = kit._resolved({"archive": str(full), "blocks": [101, 200]}, "train")
    b = kit._resolved({"archive": str(full), "blocks": [201, 300]}, "test")
    assert (a["seed_block"], a["to_block"], b["seed_block"], b["to_block"]) == (100, 200, 200, 300)
    assert a["files_sha256"] and a["files_sha256"] != b["files_sha256"]
    # The same config over a partial download reads other files: the record says so.
    part = _two_interval_archive(tmp_path / "part", on_disk={1})
    assert kit._resolved({"archive": str(part)}, "test")["files_sha256"] == b["files_sha256"]
    assert kit._resolved({"archive": str(full)}, "test")["files_sha256"] != b["files_sha256"]


@pytest.mark.parametrize("reader", [kit._bounds, kit._load])
def test_a_window_has_one_source_for_validation_and_replay(tmp_path, reader):
    archive = _two_interval_archive(tmp_path / "later", on_disk={1})
    for spec in ({"fixture": "SOL", "archive": str(archive)},
                 {"paths": {}, "archive": str(archive)}, {"fixture": "SOL", "paths": {}}):
        with pytest.raises(ValueError, match="exactly one"):
            reader(spec)


@pytest.mark.parametrize("module", ["kit", "backtest"])
def test_serial_cache_is_shared_only_within_one_batch(module, monkeypatch):
    from hyperghost import backtest

    run = kit._run if module == "kit" else backtest._run
    loads = []
    original = kit._load

    def load(spec):
        loads.append(spec)
        return original(spec)

    monkeypatch.setattr(kit, "_load", load)
    window = {"fixture": "SOL", "label": "refresh"}
    job = {"window": window, "strategy": "join_touch", "params": {"size": 0.3},
           "simulate": {}, "horizon_blocks": 1, "funding": {}, "bucket_s": 60}
    kit._map([job, job], 1, run)
    assert loads == [window]
    kit._map([job], None, run)
    assert loads == [window, window]


def test_serial_sweep_reuses_only_its_own_verified_windows(monkeypatch):
    loads, tops = [], []
    load, top = kit._load, hyperghost.NodeReplay.top_of_book

    def counted(spec):
        loads.append(spec["fixture"])
        return load(spec)

    def counted_top(replay):
        tops.append(replay._coin)
        return top(replay)

    monkeypatch.setattr(kit, "_load", counted)
    monkeypatch.setattr(hyperghost.NodeReplay, "top_of_book", counted_top)
    expected = kit.sweep(CONFIG, workers=1)
    assert loads == tops == ["SOL", "xyz:GOLD"]
    loads.clear()
    tops.clear()
    monkeypatch.setattr(kit, "_PREFLIGHT_BYTES", 0)
    assert kit.sweep(CONFIG, workers=1) == expected
    assert loads == ["SOL", "xyz:GOLD"] * 2
    assert tops == ["SOL", "xyz:GOLD"]


def test_window_reloaded_after_preflight_must_keep_its_bounds(monkeypatch, sol):
    job = {"window": {"fixture": "SOL"}, "bounds": ("SOL", 0, 1)}
    monkeypatch.setattr(kit, "_load", lambda spec: sol)
    with pytest.raises(ValueError, match="bounds changed"):
        kit._run(job, cache={})


def test_marks_use_one_pass_with_the_carry_in_mid():
    import polars as pl
    from hyperghost import backtest

    class Replay:
        calls = 0

        def top_of_book(self):
            self.calls += 1
            return pl.DataFrame({"ts_ns": [1, 2, 3], "bid_px_0": [None, 5, 8], "ask_px_0": [7, 7, 7]})

    replay = Replay()
    assert backtest._marks(replay, 4) == ([1, 2, 3], [4, 6, 6])
    assert replay.calls == 1
