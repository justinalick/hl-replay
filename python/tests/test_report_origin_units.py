import pytest

from hyperghost import Delays


@pytest.mark.parametrize("origin", [True, 1.25, float("inf")])
def test_invalid_report_origin_cannot_cancel_itself(origin):
    orders = [dict(sent_ns=origin, action="alo", replay_blocks=2)]
    with pytest.raises(ValueError, match="sent_ns"):
        Delays.from_report({"orders": orders}, cancel=1, taker=1)


def test_normalize_order_clocks_before_subtracting():
    ns = 2**63 + 1
    orders = [dict(sent_ns=t, action="alo", replay_blocks=2) for t in (ns, 2**63 * 1.0)]
    result = Delays.from_report({"orders": orders}, cancel=1, taker=1)
    assert [row[0] for row in result.samples] == [1, 0]
