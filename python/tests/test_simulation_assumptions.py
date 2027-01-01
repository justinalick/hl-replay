"""Simulation results carry their evidence: ``assumptions`` and ``caveats``
on the bundled fixtures (Oxford BTC, Dec 2025; node SOL and xyz:GOLD,
Dec 2026), and the pure caveat rules in ``hyperghost.caveats``."""

from __future__ import annotations

import copy
import gzip
import inspect
import json
import re
import subprocess
import sys
from pathlib import Path

import pytest

import hyperghost
from hyperghost import caveats as cv

ROOT = Path(__file__).resolve().parents[2]
GOLD_ASSET = 110_003


class Bid(hyperghost.Strategy):
    """The README's quick start: rest 10 SOL 1 cent under the best bid."""

    ahead = None

    def on_start(self, ctx):
        ctx.submit("bid", round(ctx.best_bid - 0.01, 3), 10, "alo")

    def on_block(self, ctx):
        if self.ahead is None and 0 in ctx.resting:
            self.ahead = ctx.resting[0][3]


class Touch(hyperghost.Strategy):
    """A small order at the best bid every 200 blocks, any market."""

    def __init__(self, size):
        self.size = size

    def on_block(self, ctx):
        if ctx.block % 200 == 0 and ctx.best_bid is not None:
            ctx.submit("bid", ctx.best_bid, self.size, "alo")


@pytest.fixture(scope="module")
def oxford():
    return hyperghost.OxfordReplay(*hyperghost.fixture_paths(), coin="BTC")


@pytest.fixture(scope="module")
def sol():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths())


@pytest.fixture(scope="module")
def gold():
    return hyperghost.NodeReplay(**hyperghost.node_fixture_paths("xyz:GOLD"))


def _replica() -> Path:
    d = Path(hyperghost.node_fixture_paths("xyz:GOLD")["diffs"])
    return d.with_name(d.name.replace("_node_raw_book_diffs", "_replica_cmds"))


@pytest.fixture(scope="module")
def rates():
    return hyperghost.read_replica(str(_replica()), GOLD_ASSET)


@pytest.fixture(scope="module")
def half_rates(tmp_path_factory):
    """Rates read from the first half of the replica_cmds blocks only."""
    lines = gzip.decompress(_replica().read_bytes()).splitlines(keepends=True)
    p = tmp_path_factory.mktemp("replica") / "half_replica_cmds.jsonl.gz"
    p.write_bytes(gzip.compress(b"".join(lines[: len(lines) // 2])))
    return hyperghost.read_replica(str(p), GOLD_ASSET)


@pytest.fixture(scope="module")
def defaults(oxford, sol, gold):
    """Default runs on each fixture: the codes users see most often."""
    return {
        "oxford": oxford.simulate(hyperghost.Strategy()),
        "sol": sol.simulate(hyperghost.Strategy()),
        "gold": gold.simulate(hyperghost.Strategy()),
    }


def codes(sim):
    return [c["code"] for c in sim.caveats]


def _json_only(v, where="assumptions"):
    """Only str, int, float, bool, None, list and dict with str keys."""
    if isinstance(v, dict):
        for k, x in v.items():
            assert isinstance(k, str), f"{where}: key {k!r}"
            _json_only(x, f"{where}.{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v):
            _json_only(x, f"{where}[{i}]")
    else:
        assert v is None or type(v) in (str, int, float, bool), f"{where}: {type(v)}"


# --- assumptions ---------------------------------------------------------


@pytest.mark.parametrize("name", ["oxford", "sol", "gold"])
def test_assumptions_are_strict_json_and_deterministic(name, request):
    replay = request.getfixturevalue(name)
    a = replay.simulate(Touch(0.01 if name == "gold" else 1), latency=2).assumptions
    b = replay.simulate(Touch(0.01 if name == "gold" else 1), latency=2).assumptions
    _json_only(a)
    text = json.dumps(a, allow_nan=False, sort_keys=True)
    assert text == json.dumps(b, allow_nan=False, sort_keys=True)
    assert json.loads(text) == a


def test_assumption_keys_are_stable(defaults):
    a = defaults["sol"].assumptions
    assert set(a) == {"schema", "hyperghost_version", "source", "loader", "market", "strategy",
                      "window", "verification", "options", "priority"}
    assert a["schema"] == 1
    assert a["hyperghost_version"] == hyperghost.__version__
    assert set(a["window"]) == {"blocks", "first_height", "last_height", "first_ts_ns",
                                "last_ts_ns", "first_time_utc", "last_time_utc"}
    assert set(a["verification"]) == {"kind", "checked", "seed_height", "verified_to",
                                      "checkpoints_compared", "full_seed_book", "order_statuses",
                                      "input_counts_scope", "input_counts"}
    assert set(a["options"]) == {"latency", "delays", "latency_unit", "cancel_timing", "flow", "impact",
                                 "risk",
                                 "maker_fee", "taker_fee", "order_rules_checked"}
    assert set(a["priority"]) == {"cutover_ns", "cutover_utc", "window_vs_cutover", "paid_takers",
                                  "alo_rates_supplied", "own_rate_bps", "own_rate_units",
                                  "alo_rates", "own_taker_rate_bps",
                                  "own_taker_rate_units", "hype_px"}
    assert set(defaults["oxford"].assumptions) == set(a)


def test_node_assumptions_describe_the_verified_window(sol, defaults):
    sim = defaults["sol"]
    a = sim.assumptions
    assert (a["source"], a["loader"], a["market"]) == ("node", "NodeReplay", "SOL")
    w, v = a["window"], a["verification"]
    assert w["blocks"] == sim.blocks == 8259
    assert v["kind"] == "node_checkpoints"
    assert (v["seed_height"], v["verified_to"], v["checkpoints_compared"]) == (
        1_260_150_000, 1_260_160_000, 1)
    assert v["seed_height"] < w["first_height"] <= w["last_height"] <= v["verified_to"]
    assert w["first_time_utc"].startswith("2026-12-16T19:1")
    assert v["full_seed_book"] is True and v["order_statuses"] is False
    # The loader's counters are labeled input-level, and kept as given.
    assert v["input_counts_scope"] == "input"
    assert v["input_counts"] == sol.report
    assert a["options"] == {"latency": 1, "delays": None, "latency_unit": "blocks",
                            "cancel_timing": "before_takers", "flow": "shared", "impact": False, "risk": False,
                            "maker_fee": 0.0, "taker_fee": 0.0, "order_rules_checked": True}
    p = a["priority"]
    assert p["window_vs_cutover"] == "after" and p["paid_takers"] == "from_node_fills"
    assert p["alo_rates_supplied"] is False and p["alo_rates"] is None


def test_oxford_assumptions(oxford, defaults):
    a = defaults["oxford"].assumptions
    assert (a["source"], a["loader"], a["market"]) == ("oxford", "OxfordReplay", "BTC")
    assert a["window"]["first_height"] is None and a["window"]["last_height"] is None
    assert a["window"]["last_time_utc"].startswith("2025-12-01T00:0")
    v = a["verification"]
    assert v["kind"] == "oxford_cross_stream" and v["full_seed_book"] is False
    assert v["input_counts"] == oxford.report
    assert a["priority"]["window_vs_cutover"] == "before"
    assert a["priority"]["paid_takers"] == "not_in_data"


def test_options_are_recorded_as_used(gold, rates):
    sim = gold.simulate(Touch(0.01), latency=3, cancel_timing="after_takers", impact=True,
                        maker_fee=0.00015, taker_fee=0.00045, alo_rate_bps=1.0,
                        alo_rates=rates, risk=True)
    o, p = sim.assumptions["options"], sim.assumptions["priority"]
    assert o == {"latency": 3, "delays": None, "latency_unit": "blocks", "cancel_timing": "after_takers",
                 "flow": "shared", "impact": True, "risk": True, "maker_fee": 0.00015, "taker_fee": 0.00045,
                 "order_rules_checked": True}
    assert (p["own_rate_bps"], p["own_rate_units"], p["alo_rates_supplied"]) == (1.0, 10_000, True)
    assert sim.assumptions["strategy"] == "Touch"
    got = codes(sim)
    assert {"latency_in_blocks", "cancel_timing_counterfactual", "priority_rates_supplied"} <= set(got)
    text = " ".join(c["text"] for c in sim.caveats)
    assert "pay 1 bp" in text and "checked against real ones on two hours of one evening only" in text
    assert "Impact mode is first order only" in text


def test_flow_is_recorded_and_checked(sol):
    sim = sol.simulate(hyperghost.Strategy(), flow="per_order")
    assert sim.assumptions["options"]["flow"] == "per_order"
    with pytest.raises(ValueError, match="flow"):
        sol.simulate(hyperghost.Strategy(), flow="alone")
    with pytest.raises(ValueError, match="impact"):
        sol.simulate(hyperghost.Strategy(), flow="per_order", impact=True)


def test_a_result_saved_before_the_flow_option_keeps_its_caveat(defaults):
    old = copy.deepcopy(defaults["sol"].assumptions)
    del old["options"]["flow"]
    [c] = [c for c in cv.caveats(old) if c["code"] == "no_reaction"]
    assert "same traded size" in c["text"]


# --- outputs unchanged -----------------------------------------------------


def _same(new, old):
    assert new.fills.equals(old.fills)
    assert new.orders.equals(old.orders)
    assert new.pnl == old.pnl
    assert (new.blocks, new.anomalies, new.alo_priority_fees) == (
        old.blocks, old.anomalies, old.alo_priority_fees)
    assert getattr(new, "risk", None) == getattr(old, "risk", None)


def test_outputs_match_a_simulation_built_the_old_way(sol, oxford):
    # The old way: the native result straight into Simulation, no assumptions.
    for replay, strat in ((sol, lambda: Touch(1)), (oxford, lambda: Touch(0.001))):
        new = replay.simulate(strat(), latency=2, maker_fee=0.00015, risk=True)
        old = hyperghost.Simulation(replay._session.simulate(
            strat(), 2, "before_takers", 0.00015, 0.0, False, 0, None, True))
        _same(new, old)
        assert old.assumptions == {} and old.caveats == []
        assert len(new.fills) > 0


def test_readme_quick_start_result_is_unchanged(sol):
    b = Bid()
    sim = sol.simulate(b, latency=2)
    assert b.ahead == pytest.approx(548.39)
    assert set(sim.fills["height"]) == {1_260_150_340}
    assert set(sim.fills["px"]) == {53.862}
    assert sim.fills["sz"].sum() == pytest.approx(10.0)


# --- caveats on the fixtures ---------------------------------------------


def test_default_runs_emit_few_codes(defaults, gold, rates):
    assert codes(defaults["oxford"]) == ["fills_err_low", "no_reaction", "queue_ahead_incomplete"]
    assert codes(defaults["sol"]) == ["fills_err_low", "no_reaction", "order_types_guessed",
                                      "priority_fees_unpaid"]
    assert codes(defaults["gold"]) == ["fills_err_low", "no_reaction", "priority_fees_unpaid"]
    with_rates = gold.simulate(hyperghost.Strategy(), alo_rates=rates)
    assert codes(with_rates) == ["fills_err_low", "no_reaction", "priority_rates_supplied"]
    for sim in [*defaults.values(), with_rates]:
        assert len(sim.caveats) <= 4
        assert sim.caveats == cv.caveats(sim.assumptions)
        for c in sim.caveats:
            assert set(c) == {"code", "text", "doc"} and c["code"] in cv.CODES


def test_oxford_never_claims_an_upper_bound(oxford, defaults):
    sims = [defaults["oxford"],
            oxford.simulate(Touch(0.001), latency=3, impact=True, cancel_timing="after_takers")]
    for sim in sims:
        assert "queue_ahead_incomplete" in codes(sim)
        assert not any(c["code"].startswith("priority") for c in sim.caveats)
        for c in sim.caveats:
            assert "upper bound" not in c["text"].lower()
    # Nor do the docs a user reads first.
    for text in (inspect.getdoc(hyperghost.Simulation),
                 (ROOT / "python/README.md").read_text(encoding="utf-8")):
        assert not re.search(r"fill(s| rates?) (are|is) an upper bound", text, re.I)


def test_full_rates_do_not_claim_complete_coverage(gold, rates):
    sim = gold.simulate(hyperghost.Strategy(), alo_rates=rates)
    r = sim.assumptions["priority"]["alo_rates"]
    assert r["covers_window"] is True and r["orders"] == rates.info()["orders"]
    [c] = [c for c in sim.caveats if c["code"] == "priority_rates_supplied"]
    assert "not order by order" in c["text"]
    assert "counts as unpaid" in c["text"]


def test_segment_coverage_includes_the_first_window(gold, tmp_path):
    fx = hyperghost.node_fixture_paths("xyz:GOLD")
    start, end = fx.pop("checkpoints")
    height = 1_260_585_000
    mid = tmp_path / f"gold_{height}_l4_checkpoint.json.gz"
    gold.save_l4(mid, "xyz:GOLD", block=height)
    first = hyperghost.NodeReplay(**{**fx, "statuses": None}, checkpoints=[start, mid], to_block=height)
    second = hyperghost.NodeReplay(**fx, checkpoints=[mid, end])
    lines = gzip.decompress(_replica().read_bytes()).splitlines(keepends=True)
    path = tmp_path / "late_replica_cmds.jsonl.gz"
    path.write_bytes(gzip.compress(b"".join(lines[100:])))
    rates = hyperghost.read_replica(str(path), GOLD_ASSET)
    alone = second.simulate(hyperghost.Strategy(), alo_rates=rates)
    assert alone.assumptions["priority"]["alo_rates"]["covers_window"] is True
    sim = hyperghost.simulate_segments([first, second], hyperghost.Strategy(), alo_rates=rates)
    assert sim.assumptions["priority"]["alo_rates"]["covers_window"] is False
    assert sim.assumptions["verification"]["order_statuses"] is False
    assert "priority_rates_partial" in codes(sim)
    assert "order_types_guessed" in codes(sim)


def test_incomplete_rate_map_reports_supplied_but_partial(gold, half_rates):
    sim = gold.simulate(hyperghost.Strategy(), alo_rates=half_rates)
    p = sim.assumptions["priority"]
    assert p["alo_rates_supplied"] is True
    assert p["alo_rates"]["covers_window"] is False
    assert p["alo_rates"]["last_ts_ns"] < sim.assumptions["window"]["last_ts_ns"]
    got = codes(sim)
    assert "priority_rates_partial" in got
    assert "priority_rates_supplied" not in got and "priority_fees_unpaid" not in got
    [c] = [c for c in sim.caveats if c["code"] == "priority_rates_partial"]
    assert "count as unpaid" in c["text"]
    assert "complete" not in c["text"].lower() and "all " not in c["text"].lower()


# --- the pure rules --------------------------------------------------------


def _with(a, path, value):
    b = copy.deepcopy(a)
    d = b
    for k in path[:-1]:
        d = d[k]
    d[path[-1]] = value
    return b


def test_priority_caveat_follows_block_time_not_source(defaults):
    ox = defaults["oxford"].assumptions
    node = defaults["sol"].assumptions
    cut = cv.PRIORITY_FEES_LIVE_NS
    # Oxford-shaped assumptions after the cutover get the priority caveat,
    # with takers going last in every block (the data does not say who paid).
    after = _with(_with(ox, ["priority", "window_vs_cutover"], "after"),
                  ["window", "first_ts_ns"], cut)
    [c] = [c for c in cv.caveats(after) if c["code"] == "priority_fees_unpaid"]
    assert "every block" in c["text"]
    # Node-shaped assumptions before it get none.
    before = _with(node, ["priority", "window_vs_cutover"], "before")
    assert not any(c["code"].startswith("priority") for c in cv.caveats(before))
    straddles = _with(node, ["priority", "window_vs_cutover"], "straddles")
    [c] = [c for c in cv.caveats(straddles) if c["code"] == "priority_fees_unpaid"]
    assert "before priority fees went live" in c["text"]
    unknown = _with(node, ["priority", "window_vs_cutover"], "unknown")
    assert not any(c["code"].startswith("priority") for c in cv.caveats(unknown))


def test_window_vs_cutover_uses_the_simulated_blocks(defaults):
    for sim in defaults.values():
        w, p = sim.assumptions["window"], sim.assumptions["priority"]
        assert p["cutover_ns"] == cv.PRIORITY_FEES_LIVE_NS
        assert p["cutover_utc"] == "2026-04-13T00:00:00.000000000Z"
        want = "before" if w["last_ts_ns"] < cv.PRIORITY_FEES_LIVE_NS else "after"
        assert p["window_vs_cutover"] == want


def test_caveats_are_pure(defaults):
    a = defaults["sol"].assumptions
    frozen = copy.deepcopy(a)
    assert cv.caveats(a) == cv.caveats(a)
    assert a == frozen
    assert cv.caveats({}) == []


def test_rules_ignore_input_level_counters(defaults):
    a = defaults["sol"].assumptions
    noisy = _with(a, ["verification", "input_counts"],
                  {**a["verification"]["input_counts"], "blocks_unchecked": 10**6,
                   "adds_tif_guessed": 0})
    assert cv.caveats(noisy) == cv.caveats(a)


def _every_code(base):
    """Assumptions variants that together emit every code."""
    variants = [base]
    variants.append(_with(_with(_with(base, ["options", "latency"], 5),
                                ["options", "cancel_timing"], "after_takers"),
                          ["verification", "full_seed_book"], False))
    drawn = hyperghost.Delays([(0, "alo", 2)], cancel=2, taker=5)
    variants.append(_with(_with(base, ["options", "latency"], None), ["options", "delays"],
                          {**drawn.describe(), "seed": 0}))
    rates = {"covers_window": False}
    supplied = _with(base, ["priority", "alo_rates_supplied"], True)
    variants.append(_with(supplied, ["priority", "alo_rates"], rates))
    variants.append(_with(supplied, ["priority", "alo_rates"], {"covers_window": True, "orders": 1}))
    variants.append(_with(supplied, ["priority", "window_vs_cutover"], "before"))
    variants.append({**base, "outside": {"feeds": {"x": {}}, "hedges": {"x": {"sizes_known": False}}}})
    return variants


# --- docs ----------------------------------------------------------------


def _slugs(md: Path) -> set[str]:
    """GitHub-style heading anchors of a markdown file."""
    out, seen = set(), {}
    text = re.sub(r"^```.*?^```", "", md.read_text(encoding="utf-8"), flags=re.M | re.S)
    for m in re.finditer(r"^#{1,6}\s+(.*?)\s*#*\s*$", text, re.M):
        s = re.sub(r"[^\w\- ]", "", m.group(1).strip().lower()).replace(" ", "-")
        n = seen.get(s, 0)
        seen[s] = n + 1
        out.add(s if n == 0 else f"{s}-{n}")
    return out


def _resolves(link: str, base: Path) -> bool:
    path, _, anchor = link.partition("#")
    target = (base / path).resolve() if path else base
    if not target.is_file():
        return False
    return not anchor or anchor in _slugs(target)


def test_every_code_is_emittable_and_its_doc_anchor_resolves(defaults):
    seen = {}
    for a in _every_code(defaults["sol"].assumptions):
        for c in cv.caveats(a):
            seen[c["code"]] = c["doc"]
    assert set(seen) == set(cv.CODES)
    for code, doc in seen.items():
        assert doc == f"docs/limits.md#{code}"
        assert not doc.startswith("/") and "://" not in doc
        assert _resolves(doc, ROOT), doc


def test_limits_page_links_resolve():
    page = ROOT / "docs/limits.md"
    links = re.findall(r"\]\(([^)\s]+)\)", page.read_text(encoding="utf-8"))
    local = [l for l in links if "://" not in l]
    assert local
    for link in local:
        assert _resolves(link, page.parent) if link.split("#")[0] else _resolves(link, page), link


# --- review fixes ----------------------------------------------------------


def test_import_does_not_need_lzma():
    code = (
        "import sys; sys.modules['_lzma'] = None\n"
        "import hyperghost\n"
        "assert 'hyperghost.data' not in sys.modules\n"
        "print('ok')\n"
    )
    p = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    assert p.stdout.strip() == "ok"


def test_data_module_still_loads_on_access():
    code = (
        "import hyperghost, sys\n"
        "m = hyperghost.data\n"
        "assert sys.modules['hyperghost.data'] is m\n"
        "from hyperghost import data\n"
        "import hyperghost.data\n"
        "assert data is m is hyperghost.data\n"
        "assert 'data' not in hyperghost.__all__\n"
        "try:\n"
        "    hyperghost.no_such_name\n"
        "except AttributeError:\n"
        "    print('ok')\n"
    )
    p = subprocess.run([sys.executable, "-c", code], capture_output=True, text=True)
    assert p.returncode == 0, p.stderr
    assert p.stdout.strip() == "ok"


def test_an_empty_statuses_list_counts_as_no_statuses():
    r = hyperghost.NodeReplay(**{**hyperghost.node_fixture_paths(), "statuses": []})
    assert r.report["adds_tif_guessed"] > 0
    sim = r.simulate(hyperghost.Strategy())
    assert sim.assumptions["verification"]["order_statuses"] is False
    assert "order_types_guessed" in codes(sim)


def test_any_input_ignores_empty_lists_and_empty_dirs(tmp_path):
    from hyperghost import _any_input

    assert not _any_input(None) and not _any_input([]) and not _any_input(())
    assert not _any_input(tmp_path) and not _any_input([str(tmp_path)])
    (tmp_path / "f").write_text("x")
    assert _any_input(tmp_path) and _any_input(str(tmp_path / "f"))


def test_gold_has_statuses(defaults):
    assert defaults["gold"].assumptions["verification"]["order_statuses"] is True


def test_empty_rate_map_is_not_taken_as_covering(gold, tmp_path):
    p = tmp_path / "empty_replica_cmds.jsonl.gz"
    p.write_bytes(gzip.compress(b""))
    empty = hyperghost.read_replica(str(p), GOLD_ASSET)
    sim = gold.simulate(hyperghost.Strategy(), alo_rates=empty)
    assert sim.assumptions["priority"]["alo_rates"]["covers_window"] is None
    got = codes(sim)
    assert "priority_rates_partial" in got and "priority_rates_supplied" not in got
    # The pure rule treats a missing rates record the same way.
    a = _with(sim.assumptions, ["priority", "alo_rates"], None)
    assert "priority_rates_partial" in codes_of(a)


def codes_of(a):
    return [c["code"] for c in cv.caveats(a)]


class EveryHundred(hyperghost.Strategy):
    def on_block(self, ctx):
        if ctx.block % 100 == 0 and ctx.best_bid is not None:
            ctx.submit("bid", ctx.best_bid, 0.001, "alo")


def test_a_rate_paid_before_fees_existed_is_flagged(oxford, rates):
    # The Python API accepts rates and an own rate on pre-launch data, and
    # charges the fee; the caveat says so, and fills are as before.
    paid = oxford.simulate(EveryHundred(), alo_rate_bps=1.0, alo_rates=rates)
    assert paid.alo_priority_fees > 0
    assert paid.orders["priority_jumped"].sum() > 0
    assert paid.assumptions["priority"]["window_vs_cutover"] == "before"
    [c] = [c for c in paid.caveats if c["code"] == "priority_outside_fee_era"]
    assert "charged" in c["text"] and "did not do then" in c["text"]
    assert len(paid.caveats) <= 4
    free = oxford.simulate(EveryHundred(), alo_rates=rates)
    assert "priority_outside_fee_era" in codes(free)
    assert free.alo_priority_fees == 0
    # Without rates nothing is charged and no priority caveat is shown.
    plain = oxford.simulate(EveryHundred())
    assert plain.alo_priority_fees == 0
    assert not any(c["code"].startswith("priority") for c in plain.caveats)
    with pytest.raises(ValueError):
        oxford.simulate(EveryHundred(), alo_rate_bps=1.0)


def test_fill_figures_follow_the_market(defaults):
    [sol] = [c for c in defaults["sol"].caveats if c["code"] == "fills_err_low"]
    [btc] = [c for c in defaults["oxford"].caveats if c["code"] == "fills_err_low"]
    [gold] = [c for c in defaults["gold"].caveats if c["code"] == "fills_err_low"]
    assert "61.2%" in sol["text"] and "61.2%" in btc["text"]
    assert "56.8% [53.3, 60.4]" in gold["text"] and "further low" in gold["text"]
    assert "23.9% and 77.0%" in gold["text"]
    assert "61.2%" not in gold["text"]
    # The figures are the ones the evidence docs give.
    assert "56.8% [53.3, 60.4]" in (ROOT / "docs/fidelity-july.md").read_text(encoding="utf-8")
    days = (ROOT / "docs/fidelity-node-days-results.md").read_text(encoding="utf-8")
    assert "| xyz:GOLD | 20261217 | 23.9%" in days and "| xyz:GOLD | 20261224 | 77.0%" in days


def test_default_fixture_runs_stay_within_four_codes(defaults):
    for name in ("oxford", "sol", "gold"):
        assert 1 <= len(defaults[name].caveats) <= 4, name


def test_limits_example_runs_and_prints_what_it_says():
    page = (ROOT / "docs/limits.md").read_text(encoding="utf-8")
    [code] = [m.group(1) for m in re.finditer(r"^```python\n(.*?)^```", page, re.M | re.S)]
    want = re.search(r"^# (\[.*\])$", code, re.M).group(1)
    p = subprocess.run([sys.executable, "-I", "-c", code], capture_output=True, text=True,
                       cwd=str(ROOT.parent))
    assert p.returncode == 0, p.stderr
    assert p.stdout.strip() == want


def test_rates_that_span_the_window_but_hold_no_orders_are_partial(gold):
    # The GOLD replica read for another asset (BTC, 0): its block times span
    # the window, but it lists no post-only order of this market.
    none = hyperghost.read_replica(str(_replica()), 0)
    assert none.info()["orders"] == 0
    sim = gold.simulate(hyperghost.Strategy(), alo_rates=none)
    r = sim.assumptions["priority"]["alo_rates"]
    assert r["orders"] == 0
    got = codes(sim)
    assert "priority_rates_partial" in got and "priority_rates_supplied" not in got
    [c] = [c for c in sim.caveats if c["code"] == "priority_rates_partial"]
    assert "hold no post-only orders" in c["text"]
    # The pure rule: spanning alone is not enough.
    a = _with(sim.assumptions, ["priority", "alo_rates"], {**r, "covers_window": True})
    assert "priority_rates_partial" in codes_of(a)
    a = _with(a, ["priority", "alo_rates", "orders"], 5)
    assert "priority_rates_supplied" in codes_of(a)


def test_outside_fee_era_text_names_the_400_ms_window(defaults):
    a = _with(_with(defaults["oxford"].assumptions, ["priority", "alo_rates_supplied"], True),
              ["priority", "own_rate_bps"], 1.0)
    [c] = [c for c in cv.caveats(a) if c["code"] == "priority_outside_fee_era"]
    assert "less than 400 ms earlier" in c["text"]


def test_an_empty_gzip_statuses_file_counts_as_no_statuses(tmp_path):
    empty = tmp_path / "statuses.jsonl.gz"
    empty.write_bytes(gzip.compress(b""))
    r = hyperghost.NodeReplay(**{**hyperghost.node_fixture_paths(), "statuses": str(empty)})
    assert r.report["adds_tif_guessed"] > 0
    sim = r.simulate(hyperghost.Strategy())
    assert sim.assumptions["verification"]["order_statuses"] is False
    assert "order_types_guessed" in codes(sim)


def test_has_content(tmp_path):
    from hyperghost import _any_input

    (tmp_path / "a.gz").write_bytes(gzip.compress(b""))
    (tmp_path / "b").write_bytes(b"")
    assert not _any_input([tmp_path / "a.gz", tmp_path / "b"])
    assert not _any_input(tmp_path)
    (tmp_path / "c.gz").write_bytes(gzip.compress(b"{}\n"))
    assert _any_input(tmp_path) and _any_input(tmp_path / "c.gz")


def test_limits_page_does_not_say_pre_launch_windows_never_get_a_priority_caveat():
    page = (ROOT / "docs/limits.md").read_text(encoding="utf-8")
    assert "never trigger a priority caveat" not in page
    assert "priority_outside_fee_era" in page
