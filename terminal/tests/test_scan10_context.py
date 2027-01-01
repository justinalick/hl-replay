"""Threshold equality should not depend on binary-float division."""

import pytest

from hl_market.scanner import Scanner


def update(scanner, t, **fields):
    return scanner.step(
        {"kind": "context", "coin": "SOL", "seq": t, "recv": t, "data": fields}
    )


@pytest.mark.parametrize(
    ("mark", "expected"),
    [("100.299", []), ("100.3", ["premium"]), ("99.7", ["discount"])],
)
def test_basis_boundary(mark, expected):
    alerts = update(Scanner(), 1, markPx=mark, oraclePx="100")
    assert [a["rule"] for a in alerts] == expected
    if alerts:
        assert abs(alerts[0]["values"]["basis_bps"]) == 30


def test_funding_and_interest_boundaries():
    scanner = Scanner([
        {"name": "funded", "all": [["funding_bps", ">=", 3]]},
        {"name": "up", "all": [["oi_change_pct", ">", 2]]},
        {"name": "flat", "all": [["oi_change_pct", "<=", 2]]},
    ])
    assert not update(scanner, 1, openInterest="100")
    alerts = update(scanner, 60001, funding="0.0003", openInterest="102")
    assert [a["rule"] for a in alerts] == ["funded", "flat"]
    assert alerts[0]["values"] == {"funding_bps": 3, "oi_change_pct": 2}
    assert not update(scanner, 60002, oraclePx="0", markPx="10")


def test_rounded_funding_cannot_pass_either_rule_path():
    rule = {"name": "both", "all": [["funding_bps", ">=", 2], ["basis_bps", ">", 0]]}
    for rules in ([rule], None):
        s = Scanner(rules) if rules else Scanner()
        def send(n, funding):
            return update(s, n, funding=funding, markPx="100.1", oraclePx="100")
        assert not send(1, "0.000199999999999999999")
        assert send(2, "0.0002")
