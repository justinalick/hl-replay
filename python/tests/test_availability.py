from decimal import Decimal

import pytest
from hyperghost import node_fixture_paths
from hyperghost.availability import node_activity, records, score, trace_ages


def test_sol_activity():
    files = node_fixture_paths()
    ages, tape = node_activity(records(files["diffs"]), records(files["fills"]), "SOL")
    for ms, blocks, trades, value in [
        (250, 4691, 571, "523699.53485"),
        (500, 1880, 279, "273711.46413"),
        (1000, 1036, 212, "218713.68169"),
        (2000, 139, 16, "4673.16826"),
    ]:
        r = score(1260150001, 1260160000, ms * 10**6, ages, tape)
        assert r["total"]["trades"] == 931
        assert r["total"]["notional"] == Decimal("969736.67623")
        late = r["unavailable"]
        assert (late["blocks"], late["trades"], late["notional"]) == (
            blocks,
            trades,
            Decimal(value),
        )


def test_missing_decision_and_overlapping_reasons():
    rows = [
        {
            "market": "SOL",
            "generation": 1,
            "reader": "rust",
            "height": h,
            "chain": 10,
            "decision": t,
            "accepted": True,
            "uncrossed": h == 1,
        }
        for h, t in [(1, 12), (3, 15)]
    ]
    ages, rejected = trace_ages(rows, "SOL", "rust")
    tape = {1: [], 2: [("a", 5, 3)] * 2, 3: []}
    desk = {1: [("x", 4, 1)], 2: [], 3: [("y", 4, 2)]}
    result = score(1, 3, 5, ages, tape, rejected=rejected, desk=desk)
    assert result["longest_unavailable"] == (2, 3)
    assert result["missing"]["notional_share"] == 1
    assert result["unavailable"]["blocks"] == 2
    assert result["unavailable"]["desk_notional_share"] == pytest.approx(2 / 3)
    assert result["stale"]["blocks"] == result["ineligible"]["blocks"] == 1
    assert result["total"]["trades"] == 1


def test_unknown_coverage_and_zero():
    for tape in ({1: []}, {1: [], 2: []}, {1: [("a", 1, 1)]}):
        result = score(1, 2, 5, {1: -1}, tape)
        assert result["total"]["notional_share"] is None
        assert result["total"]["unknown_blocks"] == 2 - len(tape)
    with pytest.raises(ValueError):
        score(1, 2, 5, {}, {1: [("a", 1, 1)], 2: [("a", 2, 1)]})
