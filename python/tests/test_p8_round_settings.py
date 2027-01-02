"""Keep Boolean configuration flags out of numeric cursor settings."""

from pathlib import Path

import hyperghost as hg
import pytest

from hyperghost.portfolio import Portfolio

MARKET = "xyz:GOLD"


@pytest.fixture(scope="module")
def gold():
    args = hg.node_fixture_paths(MARKET)
    rates = hg.read_replica(next(Path(args["diffs"]).parent.glob("*replica*")), 110003)
    return hg.NodeReplay(**args), rates


@pytest.mark.parametrize("field", ["latency", "alo_rate", "taker_rate", "hype_px"])
@pytest.mark.parametrize("kind", ["true", "false", "numpy"])
def test_numeric_options_reject_flags(gold, field, kind):
    tape, rates = gold
    flag = pytest.importorskip("numpy").bool_(True) if kind == "numpy" else kind == "true"
    options = {MARKET: {"alo_rates": rates, field: flag}}
    with pytest.raises(TypeError, match=field):
        Portfolio([tape], options=options)


@pytest.mark.parametrize("kind", ["zero", "one", "numpy"])
def test_integer_rates_charge_raw_notional(gold, kind):
    tape, rates = gold
    rate = pytest.importorskip("numpy").int64(1) if kind == "numpy" else int(kind == "one")
    config = dict(alo_rates=rates, alo_rate=rate, taker_rate=rate, hype_px=30.0, impact=True)
    desk = Portfolio([tape], options={MARKET: config})
    assert desk.step()
    desk.submit(MARKET, "bid", 350_000, 100)
    desk.submit(MARKET, "bid", 370_000, 100, "ioc")
    assert desk.step() and desk.positions[MARKET] == 100
    taken = sum(fill.price * fill.lots for fill in desk.fills)
    assert desk.priority(MARKET) == (35_000_000 * int(rate), taken * int(rate))


def test_default_latency_checked_after_market_override(gold):
    tape, _ = gold
    with pytest.raises(TypeError, match="latency"):
        Portfolio([tape], latency=True)
    desk = Portfolio([tape], latency=True, options={MARKET: {"latency": 2}})
    assert desk.step()
    key = desk.submit(MARKET, "bid", 350_000, 100)
    assert desk.step() and desk.states[key].status == "pending"
    assert desk.step() and desk.states[key].status == "resting"
