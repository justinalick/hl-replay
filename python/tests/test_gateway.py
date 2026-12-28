from dataclasses import replace

from hyperghost.gateway import Account, Batch, Budget, simulate

a = {"desk": Account(resting=("old",))}
orders = Batch(0, "maker", "desk", "order", ("a",), 1)
cancel = Batch(2, "risk", "desk", "cancel", ("old",), 2)


def test_cancel_reserve_and_inflight():
    budget = Budget("test", weight=2, window=50)
    actions = [orders, replace(orders, strategy="other", clients=("b",)), cancel]
    base = simulate(budget, a, actions, 20)
    assert base["unresolved_ms"] == {("desk", "old"): 18}
    assert base["results"][2].status == "queued"
    protected = simulate(replace(budget, cancel_reserve=1), a, actions, 20)
    assert protected["withdrawals_ms"] == [(("desk", "old"), 2)]
    assert protected["results"][1].status == "queued"
    delayed = simulate(
        replace(budget, inflight=1), a, [replace(orders, latency=9), cancel], 100
    )
    assert delayed["results"][1].delay == 7


def test_batch_weights_and_outcomes():
    budget = Budget("test")
    many = tuple(map(str, range(40)))
    group = replace(orders, clients=many)
    grouped = simulate(budget, a, [group], 5)
    single = simulate(budget, a, [replace(orders, clients=(key,)) for key in many], 5)
    assert grouped["weight_sent"] == 2 and single["weight_sent"] == 40
    assert grouped["used"] == single["used"] == {"desk": 40}
    result = simulate(
        budget,
        a,
        [replace(group, payload_error=True), replace(group, errors=("0",))],
        5,
    )
    bad, mixed = result["results"]
    assert not bad.outcomes and bad.status == "payload_error"
    assert mixed.outcomes[0] == ("0", "rejected") and len(result["open"]["desk"]) == 40


def test_account_headroom_and_capacity():
    desk = {"desk": Account(limit=2, capacity=1, resting=("old",))}
    result = simulate(Budget("test"), desk, [orders, orders, orders, cancel], 5)
    assert result["results"][0].outcomes[0][1] == "open_limit"
    assert result["results"][2].status == "account_limit"
    assert result["open"]["desk"] == set()
