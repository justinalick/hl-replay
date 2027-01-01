"""Only assemble cross-stream values when a rule needs them."""

from hl_market.scanner import Market, Scanner


def test_single_condition_and_mixed_rules_share_one_snapshot():
    calls = []

    class Latest(dict):
        def values(self):
            calls.append(1)
            return super().values()

    engine = Scanner([
        {"name": "large", "all": [["trade_usd", ">", 50]]},
        {"name": "cross", "all": [["trade_usd", ">", 50], ["funding_bps", ">", 1]]},
        {"name": "print", "all": [["trade_usd", ">", 0]], "cooldown": 0},
    ])
    state = engine.markets["SOL"] = Market()
    state.latest = Latest()

    def event(t, kind, **data):
        return engine.step({"kind": kind, "seq": t, "coin": "SOL", "recv": t, "data": data})

    assert not event(1, "context", funding="0.0002")
    calls.clear()
    assert not event(2, "book", bids=[[99, 1]], asks=[[101, 1]])
    assert calls == []

    alerts = event(3, "trade", side="B", px=100, sz=1)
    assert [a["rule"] for a in alerts] == ["large", "cross", "print"]
    assert len(calls) == 1
    assert all(a["values"]["mid"] == 100 for a in alerts)
    assert all(a["values"]["funding_bps"] == 2 for a in alerts)
    later = event(6000, "trade", side="A", px=100, sz=2)
    assert [a["rule"] for a in later] == ["print"]
    assert "funding_bps" not in later[0]["values"]
    assert "mid" not in later[0]["values"]
    assert alerts[0]["values"]["volume_30s"] == 100
