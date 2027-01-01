from concurrent.futures import ThreadPoolExecutor
from dataclasses import replace
from types import SimpleNamespace

import pytest
from hyperghost.account import Fill, Order, Reconciliation, Snapshot
from hyperghost.exposure import ShadowLimits


def report(cut, *orders):
    return Reconciliation(
        Snapshot("desk", "SOL", cut, 4, (("USDC", 10),), orders, ()), ()
    )


@pytest.mark.parametrize("current, other", [(1, True), (2**60, float(2**60 - 1))])
def test_reservation_requires_exact_integer_watermark(current, other):
    guard = ShadowLimits("desk", "SOL", 10, 5)
    guard.refresh(report(current))
    with pytest.raises(ValueError, match="integer"):
        guard.reserve("bid", "mm", 5, cut=other)
    assert guard.exposure().gross_working == 0
    assert guard.reserve("bid", "mm", 5, cut=current)


@pytest.mark.parametrize("remote", [True, False])
def test_revised_cut_retains_risk_until_explicit_resolution(remote):
    guard = ShadowLimits("desk", "SOL", 10, 5)
    guard.refresh(report(1))
    bid = Order("b", "v", "mm", 5)
    revised = report(1, bid)
    if remote:
        revised = Reconciliation(report(1).observed, ("venue order",), (bid,))
    with pytest.raises(ValueError, match="stale"):
        guard.refresh(revised)
    with pytest.raises(ValueError, match="disappeared"):
        guard.refresh(report(2))
    with pytest.raises(RuntimeError):
        guard.reserve("next", "mm", 5, cut=2)
    guard.refresh(report(3, replace(bid, remaining=0, state="canceled")))
    assert guard.reserve("next", "mm", 5, cut=3)


def test_same_cut_execution_survives_rejected_refresh():
    guard = ShadowLimits("desk", "SOL", 10, 5)
    guard.refresh(report(1))
    hit = Fill("t", "v", 2)
    with pytest.raises(ValueError, match="stale"):
        guard.refresh(Reconciliation(report(1).observed, ("gap",), (), (hit,)))
    with pytest.raises(ValueError, match="execution"):
        guard.refresh(report(2))


def test_terminal_id_cannot_be_reserved_after_history_is_compacted():
    guard = ShadowLimits("desk", "SOL", 10, 30)
    guard.refresh(report(1))
    assert guard.reserve("id", "s", 1, cut=1)
    guard.refresh(report(2, Order("id", None, "s", 0, "rejected")))
    guard.invalidate()
    guard.refresh(report(3))
    with pytest.raises(ValueError, match="duplicate"):
        guard.reserve("id", "s", 1, cut=3)
    assert guard.reserve("next", "s", 1, cut=3)


def test_cancel_race_and_hedge():
    guard = ShadowLimits("desk", "SOL", 10, 30)
    bid = Order("bid", "v", "mm", 10, "cancel_pending")
    hedge = Order("sell", None, "hedge", -6, "pending")
    guard.refresh(report(1, bid, hedge))
    risk = guard.exposure()
    assert (risk.minimum, risk.maximum, risk.gross_working) == (-2, 14, 16)
    assert risk.by_strategy["hedge"] == (-6, 0, 6)
    assert not guard.reserve("b", "mm", 1, cut=1)
    guard.refresh(report(2, replace(bid, state="canceled", remaining=0), hedge))
    assert guard.exposure().maximum == 4
    assert guard.reserve("b", "mm", 6, cut=2)
    guard.refresh(report(3, hedge))
    assert guard.exposure().maximum == 10
    guard.refresh(report(4, hedge, Order("b", "v2", "mm", 5)))
    assert guard.exposure().maximum == 9


def test_competing_strategies_and_unknown():
    guard = ShadowLimits("desk", "SOL", 100, 5)
    guard.refresh(report(1))
    with ThreadPoolExecutor(4) as pool:
        assert (
            sum(pool.map(lambda k: guard.reserve(str(k), str(k), 5, cut=1), range(10)))
            == 1
        )
    guard.invalidate()
    with pytest.raises(RuntimeError):
        guard.reserve("x", "a", 1, cut=1)
    guard.refresh(replace(report(2), issues=("gap",)))
    with pytest.raises(RuntimeError):
        guard.exposure()
    with pytest.raises(ValueError):
        guard.refresh(report(1))


def test_working_order_cannot_vanish_after_a_gap():
    guard = ShadowLimits("desk", "SOL", 10, 30)
    guard.refresh(report(1, Order("b", "v", "mm", 5)))
    guard.invalidate()
    with pytest.raises(ValueError, match="disappeared"):
        guard.refresh(report(2))
    with pytest.raises(RuntimeError):
        guard.exposure()


def test_an_account_past_its_limit_can_still_reduce():
    for side in (1, -1):
        guard = ShadowLimits("desk", "SOL", 10, 30)
        view = report(1)
        guard.refresh(
            replace(view, observed=replace(view.observed, position=12 * side))
        )
        assert not guard.reserve("more", "mm", side, cut=1)
        assert guard.reserve("less", "hedge", -5 * side, cut=1)
        # The first reduction may never fill, so the far side still binds.
        assert not guard.reserve("flip", "hedge", -18 * side, cut=1)


def test_one_aggregate_per_cut_including_acknowledgments(monkeypatch):
    from hyperghost import exposure

    calls = []
    original = exposure.lot_bounds

    def count(position, sizes):
        calls.append(len(sizes))
        return original(position, sizes)

    monkeypatch.setattr(exposure, "lot_bounds", count)
    guard = ShadowLimits("desk", "SOL", 100, 100)
    orders = tuple(Order(str(i), str(i), "s", 1) for i in range(30))
    done = Order("old", "v", "s", 0, "filled")
    guard.refresh(report(1, done, *orders))
    with pytest.raises(ValueError, match="duplicate"):
        guard.reserve("old", "s", 2, cut=1)
    for i in range(20):
        assert guard.reserve(f"ask{i}", "s", -2, cut=1)
    assert calls == [30] + [1] * 20
    assert not guard.reserve("large", "other", 31, cut=1)
    with pytest.raises(OverflowError):
        guard.reserve("large", "other", 2**64, cut=1)
    assert guard.reserve("large", "other", 30, cut=1)
    guard.refresh(report(2, *orders, Order("ask0", "a", "s", -1)))
    assert guard.reserve("last", "s", 1, cut=2)
    assert not guard.reserve("extra", "s", -1, cut=2)
    assert guard.exposure().gross_working == 100


def test_reservations_match_recomputation_across_cuts():
    from random import Random
    from hyperghost.exposure import bounds

    rng = Random(1846)
    pending = {}
    guard = ShadowLimits("desk", "SOL", 100, 145)
    for cut in range(1, 13):
        position = rng.randint(-115, 115)
        settled = tuple(
            replace(pending.pop(client), state="canceled", remaining=0)
            for client in list(pending)[::2]
        )
        view = report(cut, *settled)
        guard.refresh(replace(view, observed=replace(view.observed, position=position)))
        for i in range(40):
            client = f"{cut}-{i}"
            strategy = f"s{i % 4}"
            lots = rng.choice([-17, -5, -2, 1, 6, 15])
            intent = Order(client, None, strategy, lots, "pending")
            risk = bounds(position, [*pending.values(), intent])
            expected = risk.gross_working <= 145 and (
                risk.maximum <= 100 if lots > 0 else risk.minimum >= -100
            )
            assert guard.reserve(client, strategy, lots, cut=cut) == expected
            if expected:
                pending[client] = intent
            assert guard.exposure() == bounds(position, pending.values())
        guard.invalidate()
        with pytest.raises(RuntimeError):
            guard.reserve("stale", "s", 1, cut=cut)


@pytest.mark.parametrize("remote_only", [False, True])
def test_disputed_order_requires_explicit_resolution_before_more_risk(remote_only):
    guard = ShadowLimits("desk", "SOL", 10, 10)
    guard.refresh(report(1))
    bid = Order("b", "v", "mm", 6)
    if remote_only:
        disputed = SimpleNamespace(
            ready=False, observed=report(2).observed, disputed_orders=(bid,)
        )
    else:
        disputed = replace(report(2, bid), issues=("gap",))
    guard.refresh(disputed)
    with pytest.raises(ValueError, match="disappeared"):
        guard.refresh(report(3))
    with pytest.raises(RuntimeError, match="unknown"):
        guard.reserve("more", "mm", 6, cut=3)
    done = replace(bid, remaining=0, state="canceled")
    guard.refresh(report(4, done))
    assert guard.reserve("more", "mm", 6, cut=4)


def test_disputed_identity_cannot_replace_another_working_order():
    guard = ShadowLimits("desk", "SOL", 10, 10)
    bid = Order("b", "v", "mm", 6)
    guard.refresh(report(1, bid))
    guard.refresh(
        SimpleNamespace(
            ready=False,
            observed=report(2, bid).observed,
            disputed_orders=(replace(bid, oid="other"),),
        )
    )
    with pytest.raises(ValueError, match="identity"):
        guard.refresh(report(3, replace(bid, remaining=0, state="canceled")))
    with pytest.raises(RuntimeError, match="unknown"):
        guard.exposure()


@pytest.mark.parametrize("remote_only", [False, True])
def test_disputed_execution_cannot_disappear_from_position(remote_only):
    guard = ShadowLimits("desk", "SOL", 10, 10)
    bid = Order("b", "v", "mm", 6)
    guard.refresh(report(1, bid))
    hit = Fill("trade", "v", 6)
    done = replace(bid, remaining=0, state="filled")
    filled = replace(report(2, done).observed, position=10, fills=(hit,))
    if remote_only:
        disputed = SimpleNamespace(
            ready=False, observed=report(2, bid).observed, disputed_fills=(hit,)
        )
    else:
        disputed = Reconciliation(filled, ("gap",))
    guard.refresh(disputed)
    with pytest.raises(ValueError, match="execution"):
        guard.refresh(report(3, done))
    with pytest.raises(RuntimeError, match="unknown"):
        guard.exposure()
    guard.refresh(Reconciliation(replace(filled, cut=4), ()))
    assert guard.exposure().confirmed == 10
    assert not guard.reserve("more", "mm", 1, cut=4)


def test_failed_refresh_cannot_forget_another_new_working_order():
    guard = ShadowLimits("desk", "SOL", 10, 10)
    first = Order("a", "a1", "mm", 1)
    second = Order("b", "b1", "mm", 6)
    guard.refresh(report(1, first))
    with pytest.raises(ValueError, match="disappeared"):
        guard.refresh(report(2, second))
    closed = replace(first, remaining=0, state="canceled")
    with pytest.raises(ValueError, match="disappeared"):
        guard.refresh(report(3, closed))
    with pytest.raises(RuntimeError, match="unknown"):
        guard.reserve("more", "mm", 6, cut=3)
    guard.refresh(report(4, closed, second))
    assert not guard.reserve("more", "mm", 6, cut=4)


def test_failed_reservation_match_cannot_forget_a_fill():
    guard = ShadowLimits("desk", "SOL", 10, 10)
    guard.refresh(report(1))
    assert guard.reserve("a", "mm", 1, cut=1)
    wrong = Order("a", "a1", "other", 0, "rejected")
    done = Order("b", "b1", "mm", 0, "filled")
    hit = Fill("trade", "b1", 6)
    evidence = replace(report(2, wrong, done).observed, position=10, fills=(hit,))
    with pytest.raises(ValueError, match="reservation"):
        guard.refresh(Reconciliation(evidence, ()))
    fixed = replace(wrong, strategy="mm")
    with pytest.raises(ValueError, match="execution"):
        guard.refresh(report(3, fixed, done))
    guard.refresh(Reconciliation(replace(evidence, cut=4, orders=(fixed, done)), ()))
    assert guard.exposure().confirmed == 10


@pytest.mark.parametrize("remote_only", [False, True])
def test_a_finished_order_seen_only_on_a_disputed_cut_retires_its_id(remote_only):
    guard = ShadowLimits("desk", "SOL", 10, 30)
    done = Order("id", None, "s", 0, "rejected")
    if remote_only:
        disputed = Reconciliation(report(1).observed, ("oms order id",), (done,))
    else:
        disputed = Reconciliation(report(1, done).observed, ("gap",))
    guard.refresh(disputed)
    guard.refresh(report(2))
    with pytest.raises(ValueError, match="duplicate"):
        guard.reserve("id", "s", 1, cut=2)


@pytest.mark.parametrize("lots", [5, -5])
@pytest.mark.parametrize("source", ["pending", "working", "disputed"])
def test_terminal_fill_must_match_original_side(lots, source):
    guard = ShadowLimits("desk", "SOL", 100, 100)
    guard.refresh(report(1))
    order = Order("c", "v", "mm", lots)
    if source == "pending":
        assert guard.reserve("c", "mm", lots, cut=1)
    elif source == "working":
        guard.refresh(report(2, order))
    else:
        guard.refresh(Reconciliation(report(2).observed, ("gap",), (order,)))
    done = replace(order, remaining=0, state="filled")
    view = replace(report(3, done).observed, position=4 - lots, fills=(Fill("t", "v", -lots),))
    with pytest.raises(ValueError, match="identity"):
        guard.refresh(Reconciliation(view, ()))
    with pytest.raises(RuntimeError, match="unknown exposure"):
        guard.reserve("next", "mm", 1, cut=3)


def test_matching_partial_execution_can_retire_canceled_reservation():
    guard = ShadowLimits("desk", "SOL", 100, 100)
    guard.refresh(report(1))
    assert guard.reserve("c", "mm", -5, cut=1)
    view = report(2, Order("c", "v", "mm", 0, "canceled")).observed
    guard.refresh(Reconciliation(replace(view, position=2, fills=(Fill("t", "v", -2),)), ()))
    assert guard.exposure().gross_working == 0


@pytest.mark.parametrize("side", [1, -1])
@pytest.mark.parametrize("reversed_side", [True, False])
def test_disputed_leaves_keep_their_side_through_an_unbound_cancel(side, reversed_side):
    from hyperghost.account import DropCopy

    scope = ("desk", "SOL")
    guard = ShadowLimits(*scope, 10, 30)
    journal = DropCopy(*scope, 4)
    view = report(1).observed
    pending = Order("id", None, "mm", 5 * side, "pending")
    oms = replace(view, orders=(pending,))
    guard.refresh(journal.reconcile(1, view.balances, oms, view))

    canceled = replace(pending, remaining=0, state="canceled")
    journal.ingest(*scope, canceled)
    view = replace(view, cut=2, orders=(canceled,))
    guard.refresh(journal.reconcile(2, view.balances, view, view))

    hit = Fill("trade", "v", -side if reversed_side else side)
    bound = replace(canceled, oid="v")
    for event in (hit, bound):
        journal.ingest(*scope, event)
    view = replace(view, cut=3, position=4 + hit.lots, orders=(bound,), fills=(hit,))
    result = journal.reconcile(3, view.balances, view, view)
    assert result.ready  # Only the OMS saw the original direction.
    if reversed_side:
        with pytest.raises(ValueError, match="identity"):
            guard.refresh(result)
        with pytest.raises(RuntimeError, match="unknown"):
            guard.reserve("next", "mm", 1, cut=3)
    else:
        guard.refresh(result)
        assert guard.exposure().confirmed == 4 + side
