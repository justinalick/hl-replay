"""Market rules for several coins, HIP-3 included (ROADMAP M30)."""

from pathlib import Path

import pytest

import hyperghost

MARKETS = Path(__file__).resolve().parents[2] / "tests" / "fixtures" / "markets"


@pytest.fixture(scope="module")
def markets():
    return hyperghost.Markets(str(MARKETS))


def test_reads_main_and_hip3_markets(markets):
    assert len(markets) == 6
    assert "xyz:TSLA" in markets and "TSLA" not in markets
    tsla = markets.get("xyz:TSLA")
    assert tsla["asset"] == 110_001
    assert tsla["dex"] == "xyz"
    assert (tsla["sz_decimals"], tsla["px_decimals"]) == (3, 3)
    assert tsla["margin_mode"] == "strictIsolated"
    assert markets.get("SOL")["dex"] is None
    assert markets.get("xyz:XYZ100")["growth_mode"]


def test_unknown_market_is_refused(markets):
    with pytest.raises(KeyError):
        markets.get("abc:FOO")


def test_hip3_fee_split(markets):
    f = markets.fees("xyz:TSLA", 0.00015, 0.00045)  # deployer scale 1.0
    assert f["taker"] == pytest.approx(0.0009)
    assert f["deployer_taker"] == pytest.approx(0.00045)
    g = markets.fees("BTC", 0.00015, 0.00045)
    assert (g["maker"], g["deployer_maker"]) == (pytest.approx(0.00015), 0.0)


def test_only_index_zero_can_be_the_main_dex():
    empty = '{"universe":[]}'
    sol = '{"universe":[{"name":"SOL","szDecimals":2}]}'
    assert hyperghost.Markets.from_json("[null]", [sol]).get("SOL")["asset"] == 0
    with pytest.raises(RuntimeError, match="null after entry 0"):
        hyperghost.Markets.from_json("[null,null]", [empty, sol])
