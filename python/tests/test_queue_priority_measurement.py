from dataclasses import replace

import pytest

from hyperghost.queue_decision import Path, compare


orders = [("bid", 100, 1, 1)]
path = Path("a", 0, 0, 2, 100, 1, 101, priority_ahead=0)


@pytest.mark.parametrize("change", [{"cancel_ok": False}, {"repost_ok": False}, {"race_flow": 1}])
@pytest.mark.parametrize("missing", [float("nan"), float("inf"), -1])
def test_priority_requires_valid_measurements_even_without_a_repost(change, missing):
    second = replace(path, episode="b", priority_ahead=missing, **change)
    with pytest.raises(ValueError):
        compare(orders, 1, [path, second], tick=1, priority_ppm=10, minimum=2, draws=100)


def test_failed_cancel_charges_no_priority_fee_and_disabled_priority_ignores_missing_data():
    failed = replace(path, cancel_ok=False)
    report = compare(orders, 1, [failed], tick=1, priority_ppm=10)
    assert report["outcomes"]["priority"] == report["outcomes"]["keep"]
    unused = replace(failed, priority_ahead=float("nan"))
    assert "priority" not in compare(orders, 1, [unused], tick=1)["outcomes"]
