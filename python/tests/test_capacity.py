from dataclasses import replace

import pytest
from hyperghost.capacity import Day, Intent, Pool, frontier, replay

a = Intent("a", 0, 1, "maker", 1, "h")
b = replace(a, strategy="b")
day = Day(
    "day1",
    {"maker": Pool("maker", "buy", 1, 99), "h": Pool("hedge", "sell", 10, 101)},
    (a, b),
    10,
    10,
    98,
    102,
)


def test_one_fill_not_two_and_registration_order():
    results = frontier([day], [1, 2])
    assert results[0]["standalone"]["mean"] == 4
    assert results[0]["net"] == {"mean": 2, "interval": None}
    assert results[0]["crowding"]["mean"] == 2
    assert results[0]["contribution"]["a"]["mean"] == 0
    assert results[1]["increment"]["mean"] == 0
    assert replay(day, 1) == replay(replace(day, intents=(b, a)), 1)
    assert replay(day, 1)["fills"] == {"a": 1}


def test_hedge_capacity_inventory_actions_and_taker_depletion():
    pools = {"t": Pool("taker", "buy", 4, 100), "h": Pool("hedge", "sell", 3, 102)}
    tape = replace(
        day, pools=pools, intents=tuple(replace(i, pool="t") for i in (a, b))
    )
    assert replay(tape, 2)["limited"] == {"hedge": 1}
    assert replay(replace(tape, actions=2), 2)["limited"] == {"actions": 2}
    assert replay(replace(tape, position_limit=1), 2)["limited"] == {"inventory": 2}
    bare = replace(tape, intents=tuple(replace(i, hedge=None) for i in tape.intents))
    result = replay(bare, 3)
    assert result["position"] == 4 and result["limited"] == {"taker": 2}
    assert result["net"] == -8
    assert replay(bare, 3, retained_ppm=500000)["position"] == 2


def test_paired_days_and_fixed_overhead():
    days = [
        replace(day, session=str(i), intents=(replace(a, action_cost="0.5"),))
        for i in range(20)
    ]
    report = frontier(days, [1, 2], draws=100)
    assert report[0]["increment"]["interval"] == (1.5, 1.5)
    assert report[1]["increment"]["interval"] == (0, 0)
    with pytest.raises(ValueError):
        frontier(days + days, [1])
    with pytest.raises(ValueError):
        frontier(days, [2, 1])


def test_omit_takes_names_not_one_string():
    # `in` on a string matches pieces of it, so omit="ab" also dropped the
    # strategies "a" and "b", with no error.
    with pytest.raises(ValueError):
        replay(day, 1, omit="ab")
    assert replay(day, 1, omit={"ab"}) == replay(day, 1)
    assert replay(day, 1, omit=["a"])["fills"] == {"b": 1}


def test_day_retains_the_validated_opportunities():
    pools = day.pools.copy()
    tape = replace(day, intents=iter(day.intents), pools=pools)
    pools["maker"] = Pool("maker", "buy", 100, 100)
    assert replay(tape, 1) == replay(day, 1)
    assert frontier([tape], [1, 2]) == frontier([day], [1, 2])


def test_omit_applies_to_every_intent_in_the_session():
    tape = replace(day, intents=(b, replace(a, at_ns=1), replace(b, at_ns=2)))
    assert replay(tape, 1, omit=iter(["b", "a"])) == replay(tape, 1, omit={"a", "b"})


@pytest.mark.parametrize("hedged", [True, False])
def test_small_edges_survive_large_offsetting_cash_flows(hedged):
    from decimal import Decimal, localcontext

    tape = replace(
        day,
        pools={
            "maker": Pool("maker", "buy", 1, "101.12"),
            "h": Pool("hedge", "sell", 1, "101.14"),
        },
        intents=(replace(a, hedge="h" if hedged else None,
                         fee_per_lot="0.009", action_cost="0.012"),),
        exit_bid="101.14",
    )
    with localcontext() as ctx:
        ctx.prec = 4
        result = replay(tape, 1)
        report = frontier([tape, replace(tape, session="two")], [1], minimum=2, draws=100)
    loss = Decimal("-0.001")
    assert result["net"] == loss
    assert report[0]["contribution"]["a"] == {"mean": loss, "interval": (loss, loss)}


def test_contributions_are_paired_before_rounding():
    from decimal import Decimal, localcontext

    tape = replace(
        day,
        actions=4,
        intents=(a, replace(b, action_cost="0.0001")),
    )
    with localcontext() as ctx:
        ctx.prec = 4
        summary = frontier([tape], [1])[0]
    assert summary["contribution"]["b"]["mean"] == Decimal("-0.0001")
