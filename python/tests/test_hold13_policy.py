"""A paired decision should be reproducible from its settings."""
import json
import pytest
import hyperghost as hg
from hyperghost.policies import compare, paired


@pytest.fixture(scope="module")
def btc():
    return hg.OxfordReplay(*hg.fixture_paths())


def test_fee_and_slice_settings_survive_no_fill_run(btc):
    options = dict(side="buy", size=0.003, limit=80000, slices=3,
                   maker_bps=-0.2, taker_bps=3.5)
    report = paired(btc, [(30, 60), (60, 90)], **options)
    for row in json.loads(json.dumps(report))["runs"]:
        assert all(arm["filled"] == 0 for arm in row["rows"])
        settings = {name: row[name] for name in (*options, "start", "deadline", "latency", "impact")}
        assert compare(btc, **settings) == row


def test_paired_fractional_fee_is_plain_json(btc):
    from fractions import Fraction

    report = paired(btc, [(30, 60)], side="buy", size=0.002, limit=90500,
                    maker_bps=Fraction(-1, 5), taker_bps=Fraction(1, 2))
    row = json.loads(json.dumps(report, allow_nan=False))["runs"][0]
    assert row["maker_bps"] == -0.2 and row["taker_bps"] == 0.5
    assert row["rows"][0]["trading_fees"] > 0
