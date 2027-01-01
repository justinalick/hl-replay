"""A paired decision should be reproducible from its settings."""
import pytest
import hyperghost as hg
from hyperghost.policies import compare


@pytest.fixture(scope="module")
def btc():
    return hg.OxfordReplay(*hg.fixture_paths())


@pytest.mark.parametrize("option", ["start", "deadline", "latency", "maker_bps", "taker_bps"])
def test_a_boolean_is_not_a_decision_block_or_a_fee(btc, option):
    options = dict(side="buy", size=0.002, limit=90500, start=30, deadline=60)
    options[option] = True
    with pytest.raises(ValueError, match=option):
        compare(btc, **options)
