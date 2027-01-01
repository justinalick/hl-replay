from dataclasses import replace

import pytest
from hyperghost.market_history import Definition, History

base = Definition(
    "dex:ES", "a", 1, 10, 100, 1, 1, "USD", -2, 10, 1000, ((0, 10), (500, 5))
)


def test_late_metadata_and_reopen(tmp_path):
    history = History(tmp_path / "rules")
    assert history.record(base)
    change = replace(base, height=11, seen_ns=200, tick=2)
    history.record(change)
    history.close()
    history = History(tmp_path / "rules")
    assert history.at(base.market, 9, 999) is None
    assert history.at(base.market, 11, 199) == base
    assert history.at(base.market, 10, 300).accepts(3, 1)
    assert not history.at(base.market, 11, 200).accepts(3, 1)
    assert history.fence(base, 11, 200) == "definition_changed"
    assert history.fence(change, 11, 200) is None
    history.close()


def test_settle_once_relist_and_rollback():
    h = History(":memory:")
    h.record(base)
    with pytest.raises(ValueError):
        h.record(replace(base, lifecycle="b", height=11))
    end = replace(base, height=11, state="settled", settlement=123)
    assert h.record(end) and not h.record(end)
    assert not end.accepts(123, 1)
    with pytest.raises(ValueError):
        h.record(replace(end, height=12))
    new = replace(base, height=12, lifecycle="b")
    h.record(new)
    assert new.key != base.key and h.at(base.market, 12, 100) == new
    assert h.settlements(base.market, 12, 100) == {base.key: end}
    h.close()


def test_seeing_a_definition_again_keeps_the_first_receipt():
    h = History(":memory:")
    assert h.record(base)
    assert not h.record(replace(base, seen_ns=900))
    assert h.at(base.market, 10, 100) == base
    with pytest.raises(ValueError, match="conflicting"):
        h.record(replace(base, seen_ns=900, tick=2))
    h.close()


def test_a_definition_seen_again_still_passes_the_fence():
    # A recorder that restarts reads the same rule with a later receipt time.
    h = History(":memory:")
    h.record(base)
    again = replace(base, seen_ns=900)
    assert not h.record(again)
    assert h.fence(again, 10, 900) is None
    assert h.fence(replace(again, tick=2), 10, 900) == "definition_changed"
    assert h.fence(replace(again, height=9), 10, 900) == "definition_changed"
    h.close()


def test_append_reads_bounded_history_and_checks_identity(monkeypatch):
    import hyperghost.market_history as history

    h = History(":memory:")
    for height in range(32):
        h.record(replace(base, height=height))
    reads = []
    loads = history.json.loads

    def count(body):
        reads.append(body)
        return loads(body)

    monkeypatch.setattr(history.json, "loads", count)
    assert h.record(replace(base, height=32, tick=2))
    assert len(reads) <= 3
    with pytest.raises(ValueError, match="identity"):
        h.record(replace(base, height=33, asset_id=2))
    assert h.at(base.market, 33, 100).height == 32
    h.close()


def test_backfill_and_relisting_cannot_reuse_a_retired_lifecycle():
    h = History(":memory:")
    h.record(base)
    h.record(replace(base, height=12, state="settled", settlement=100))
    h.record(replace(base, height=14, lifecycle="b", state="settled", settlement=110))
    with pytest.raises(ValueError, match="retired"):
        h.record(replace(base, height=15))
    with pytest.raises(ValueError, match="retired"):
        h.record(replace(base, height=13))
    with pytest.raises(ValueError, match="identity"):
        h.record(replace(base, height=11, collateral="EUR"))
    assert h.record(replace(base, height=11, step=2))
    h.close()
