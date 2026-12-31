import pytest

from hg_live.strategy import Intent, Replay, State, decide, from_poll, units


def test_parity():
    class P:
        def decide(self, f, s):
            return (Intent("0x" + "1" * 32, 100, f.bid, 100, "mm"),)

    class Context:
        best_bid, best_ask, ts_ns = 100, 101, 70

        def submit(self, *args):
            assert args == ("bid", 100, 1, "alo")
            return 0

    poll = dict(
        health=dict(serving=True, verified_at=7),
        reset=False,
        block=8,
        block_time_ns=70,
        markets={"SOL": {"l2": [("bid", 100, 1, 1), ("ask", 101, 1, 1)]}},
    )
    f = from_poll(poll, "SOL", 2, 1, 1, 80, 7)
    s = State(0, (), 1)
    replay = Replay(P(), lambda ctx: (f, s), 2)
    replay.on_block(Context())
    assert replay.trace[0][2] == decide(P(), f, s)
    with pytest.raises(ValueError):
        from_poll(dict(poll, reset=True), "SOL", 2, 1, 1, 80, 7)


@pytest.mark.parametrize("v", ["NaN", 0.123, True, 1e30])
def test_invalid_grid(v):
    with pytest.raises(ValueError):
        units(v, 2)


def test_wire_units_ignore_the_callers_decimal_precision():
    from decimal import localcontext

    with localcontext() as ctx:
        ctx.prec = 6
        assert units("123.456789", 6) == 123456789
        assert units("-12.34567891", 8) == -1234567891


def test_low_precision_cannot_round_a_fill_onto_the_grid():
    from decimal import localcontext

    with localcontext() as ctx:
        ctx.prec = 6
        with pytest.raises(ValueError, match="off grid"):
            units("123.00001", 2)
