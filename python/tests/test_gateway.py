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


def test_simultaneous_replies_follow_send_order_even_for_unsorted_input():
    order = replace(orders, latency=5)
    stop = replace(cancel, clients=order.clients, latency=3)
    for tape in ([order, stop], [stop, order]):
        report = simulate(Budget("test"), a, tape, 5)
        assert report["open"]["desk"] == {"old"}
        assert report["results"][tape.index(stop)].outcomes == (("a", "canceled"),)


def test_simultaneous_replies_respect_cancel_priority_at_send():
    desk = {"desk": Account(capacity=1, resting=("old",))}
    stop = replace(cancel, at=0, latency=orders.latency)
    report = simulate(Budget("test"), desk, [orders, stop], 1)
    assert report["open"]["desk"] == {"a"}
    assert report["results"][0].outcomes == (("a", "open"),)


def test_reused_adapter_buffer_cannot_rewrite_an_earlier_batch():
    clients = ["early"]

    def capture():
        yield replace(orders, clients=clients)
        clients[0] = "late"
        yield replace(orders, clients=clients, at=2)

    report = simulate(Budget("test"), a, capture(), 5)
    clients.clear()
    assert report["open"]["desk"] == {"old", "early", "late"}
    assert [r.batch.clients for r in report["results"]] == [("early",), ("late",)]


def test_captured_resting_orders_and_rejections_survive_buffer_reuse():
    resting, errors = ["old"], ["a"]
    desk = {"desk": Account(resting=resting)}
    batch = replace(orders, errors=errors, restricted=[])
    resting.clear()
    errors.clear()
    report = simulate(Budget("test"), desk, [batch], 5)
    assert report["open"]["desk"] == {"old"}
    assert report["results"][0].outcomes == (("a", "rejected"),)


def test_bare_client_name_cannot_turn_into_a_batch_of_characters():
    import pytest

    with pytest.raises(ValueError, match="collection"):
        Account(resting="old")
    for field in ("clients", "restricted", "errors"):
        with pytest.raises(ValueError, match="collection"):
            replace(orders, **{field: "ab"})
    report = simulate(Budget("test"), a, [replace(orders, clients=["ab"])], 5)
    assert report["used"] == {"desk": 1}
    assert report["open"]["desk"] == {"old", "ab"}
