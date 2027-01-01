"""OFI measures changes in displayed units, including small offsets."""
from decimal import localcontext

from hyperghost.order_flow import Flow


def test_unchanged_large_rank_cannot_erase_a_real_change():
    flow = Flow(2)
    flow.update(1, [(9, 1.), (8, 2.)], [(10, 1e16), (11, 1e16)])
    out = flow.update(2, [(9, 2.), (8, 1.)], [(10, 1e16), (11, 1e16)])
    assert out["ofi"] == (1., -1.)


def test_decimal_offsets_and_real_small_changes():
    flow = Flow(2)
    with localcontext() as ctx:
        ctx.prec = 3
        flow.update(1, [(10, 100.), (9, 0.1)], [(11, 0.1), (12, 0.2)])
        out = flow.update(2, [(10, 101.), (9, 0.2)], [(11, 1.1), (12, 0.3000000000000001)])
        assert out["ofi"] == (0., -1e-16)


def test_integer_and_moving_price_terms():
    flow = Flow(2)
    big = 2**62
    flow.update(1, [(9, big), (7, 11)], [(13, 7), (14, 8)])
    out = flow.update(2, [(9, big + 1), (8, 4)], [(13, 7), (15, 4)])
    assert out["ofi"] == (1, 12)
    assert all(type(x) is int for x in out["ofi"])
