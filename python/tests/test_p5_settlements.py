"""Settlement reads need only materialize settled definitions."""

from dataclasses import replace

from hyperghost import market_history as mh


def test_settlement_receipts_across_tick_changes(tmp_path, monkeypatch):
    path = tmp_path / "rules"
    h = mh.History(path)
    rule = mh.Definition("dex:ES", "one", 1, 1, 1, 1, 1, "USD", 0, 0, 50, ((0, 10),))
    for height in range(1, 11):
        h.record(replace(rule, height=height, tick=height))
    first = replace(rule, height=11, seen_ns=20, state="settled", settlement=500)
    second = replace(first, lifecycle="two", height=12, seen_ns=15, settlement=505)
    h.record(first)
    h.record(second)
    h.close()
    h = mh.History(path)
    reads = []
    original = mh.Definition

    def materialize(**fields):
        reads.append(fields["height"])
        return original(**fields)

    monkeypatch.setattr(mh, "Definition", materialize)
    try:
        assert h.settlements(rule.market, 10, 20) == {}
        assert h.settlements(rule.market, 12, 15) == {second.key: second}
        assert h.settlements(rule.market, 12, 20) == {first.key: first, second.key: second}
        assert reads == [12, 11, 12]
    finally:
        h.close()
