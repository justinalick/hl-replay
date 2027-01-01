from dataclasses import replace

import pytest
from hyperghost.account import DropCopy, Fill, Order, Reconciliation, Snapshot

scope = ("desk", "SOL")
cash = (("USDC", 1000),)
bid = Order("c", "v", "mm", 10)
fill = Fill("t", "v", 3)
cut = Snapshot(*scope, 10, 7, cash, (replace(bid, remaining=7),), (fill,))


@pytest.mark.parametrize("side", [1, -1])
@pytest.mark.parametrize("leaves", [0, 1])
def test_early_execution_cannot_exceed_pending_quantity(side, leaves):
    journal = DropCopy(*scope, 4)
    pending = replace(bid, remaining=5 * side, state="pending", oid=None)
    first = replace(fill, lots=3 * side)
    last = Fill("u", "v", 3 * side)
    ack = replace(bid, remaining=leaves * side, state="open" if leaves else "canceled")
    for event in (pending, first, last, ack):
        journal.ingest(*scope, event)
    view = replace(cut, orders=(ack,), fills=(first, last), position=4 + 6 * side)
    assert "early overfill v" in journal.reconcile(10, cash, view, view).issues
    journal.ingest(*scope, ack)
    assert not journal.reconcile(10, cash, view, view).ready


@pytest.mark.parametrize("leaves", [0, 2])
def test_duplicate_early_trade_uses_capacity_once(leaves):
    journal = DropCopy(*scope, 4)
    pending = replace(bid, remaining=5, state="pending", oid=None)
    ack = replace(bid, remaining=leaves, state="open" if leaves else "canceled")
    for event in (pending, fill, fill, ack):
        journal.ingest(*scope, event)
    view = replace(cut, orders=(ack,))
    assert journal.reconcile(10, cash, view, view).ready


def test_cancel_before_venue_id_retains_early_execution_limit():
    journal = DropCopy(*scope, 4)
    pending = replace(bid, remaining=2, state="pending", oid=None)
    done = replace(bid, remaining=0, state="canceled")
    for event in (pending, replace(done, oid=None), fill, done):
        journal.ingest(*scope, event)
    view = replace(cut, orders=(done,))
    assert "early overfill v" in journal.reconcile(10, cash, view, view).issues


def test_fill_before_ack_reconnect_and_orphan():
    journal = DropCopy(*scope, 4)
    journal.ingest(*scope, fill)
    assert not journal.reconcile(10, cash, cut, cut).ready
    journal.ingest(*scope, cut.orders[0])
    assert journal.reconcile(10, cash, cut, cut).ready
    journal.disconnect()
    assert not journal.reconcile(10, cash, cut, cut).ready
    for f in (fill, Fill("u", "v", 2), fill):
        journal.ingest(*scope, f)
    new = replace(
        cut,
        cut=11,
        position=9,
        orders=(replace(bid, remaining=5),),
        fills=(fill, Fill("u", "v", 2)),
    )
    orphan = Order("x", "unknown", "other", -5)
    report = journal.reconcile(
        11, cash, new, replace(new, orders=new.orders + (orphan,))
    )
    assert report.issues == ("venue order x",)
    assert journal.reconcile(11, cash, new, new).ready


def test_overlapping_backfill_cannot_restore_pre_fill_leaves():
    journal = DropCopy(*scope, 4)
    for event in (bid, fill):
        journal.ingest(*scope, event)
    journal.disconnect()
    for event in (bid, fill, cut.orders[0]):
        journal.ingest(*scope, event)
    assert "order conflict c" in journal.reconcile(10, cash, cut, cut).issues


def test_conflicts_and_scope():
    journal = DropCopy(*scope, 4)
    with pytest.raises(ValueError):
        journal.ingest("wrong", "SOL", bid)
    journal.ingest(*scope, bid)
    journal.ingest(*scope, fill)
    assert journal.reconcile(10, cash, cut, cut).ready
    for diff in (
        {"balances": (("USDC", 9),)},
        {"position": 8},
        {"fills": ()},
        {"market": "BTC"},
        {"cut": 9},
        {"orders": ()},
    ):
        assert not journal.reconcile(10, cash, replace(cut, **diff), cut).ready
    journal.ingest(*scope, replace(fill, lots=8))
    assert not journal.reconcile(10, cash, cut, cut).ready
    with pytest.raises(ValueError):
        replace(cut, orders=(bid, bid))


def test_restart_replay_and_terminal_conflict():
    copy = DropCopy(*scope, 4)
    for event in (bid, fill, fill):
        copy.ingest(*scope, event)
    assert copy.reconcile(10, cash, cut, cut).ready
    cancel = replace(bid, remaining=0, state="canceled")
    copy.ingest(*scope, cancel)
    done = replace(cut, orders=(cancel,), cut=11)
    assert copy.reconcile(11, cash, done, done).ready
    copy.ingest(*scope, replace(cancel, state="filled"))
    assert "order conflict c" in copy.reconcile(11, cash, done, done).issues


@pytest.mark.parametrize("early", [True, False])
def test_wrong_side_is_latched_regardless_of_ack_order(early):
    journal = DropCopy(*scope, 4)
    wrong = replace(fill, lots=-3)
    for event in ((wrong, bid) if early else (bid, wrong)):
        journal.ingest(*scope, event)
    snap = replace(cut, position=1, orders=(bid,), fills=(wrong,))
    assert "side conflict v" in journal.reconcile(10, cash, snap, snap).issues


def test_early_fill_checked_against_pending_side_at_terminal_ack():
    journal = DropCopy(*scope, 4)
    done = replace(bid, remaining=0, state="filled")
    wrong = replace(fill, lots=-10)
    for event in (replace(bid, oid=None, state="pending"), wrong, done):
        journal.ingest(*scope, event)
    snap = replace(cut, position=-6, orders=(done,), fills=(wrong,))
    assert not journal.reconcile(10, cash, snap, snap).ready


def test_iterator_evidence_survives_validation_and_reconciliation():
    journal = DropCopy(*scope, 4)
    clean = replace(cut, position=4, orders=(), fills=())
    venue = replace(clean, orders=iter([bid]), fills=iter([fill]))
    result = journal.reconcile(10, cash, clean, venue)
    assert not result.ready
    assert "venue order c" in result.issues
    assert "venue fill ('v', 't')" in result.issues
    with pytest.raises(ValueError, match="duplicate"):
        replace(clean, orders=iter([bid, replace(bid, client="other")]))
    with pytest.raises(ValueError, match="balances"):
        replace(clean, balances=iter(()))


def test_snapshot_keeps_its_own_immutable_copy():
    assets, orders, fills = [["USDC", 1000]], list(cut.orders), [fill]
    snap = replace(cut, balances=assets, orders=orders, fills=fills)
    assets[0][1] = 0
    orders.clear()
    fills.clear()
    assert snap == cut


def test_reconciliation_keeps_its_own_disputed_evidence():
    issues, orders, fills = ["venue order c"], [bid], [fill]
    report = Reconciliation(cut, issues, orders, fills)
    issues.clear()
    orders.clear()
    fills.clear()
    assert not report.ready
    assert report.issues == ("venue order c",)
    assert report.disputed_orders == (bid,)
    assert report.disputed_fills == (fill,)


def test_disputed_pending_includes_shared_fills_and_matching_order_rows():
    journal = DropCopy(*scope, 4)
    pending = replace(bid, state="pending")
    for event in (pending, fill):
        journal.ingest(*scope, event)
    order = replace(pending, remaining=7)
    local = replace(cut, orders=(order,))
    extra = Fill("u", "v", 2)
    oms = replace(local, position=9, fills=(fill, extra))
    venue = replace(local, position=4, fills=())
    report = journal.reconcile(10, cash, oms, venue)
    assert report.disputed_orders == ()
    assert report.disputed_fills == (extra,)
    assert report.disputed_pending == (("oms", order, 5), ("venue", order, 0))

    rows = [list(row) for row in report.disputed_pending]
    copied = replace(report, disputed_pending=iter(rows))
    rows[0][2] = 0
    assert copied == report
    with pytest.raises(ValueError, match="disputed"):
        replace(report, issues=(), disputed_fills=())


def test_reconciliation_validates_and_replays_iterator_evidence():
    with pytest.raises(ValueError, match="disputed"):
        Reconciliation(cut, iter(()), disputed_orders=iter((bid,)))
    report = Reconciliation(cut, iter(("gap",)), iter((bid,)), iter((fill,)))
    for _ in range(2):
        assert tuple(report.issues) == ("gap",)
        assert tuple(report.disputed_orders) == (bid,)
        assert tuple(report.disputed_fills) == (fill,)


@pytest.mark.parametrize("partial", [False, True])
@pytest.mark.parametrize("pending", [True, False])
def test_filled_update_cannot_erase_unexecuted_leaves(partial, pending):
    journal = DropCopy(*scope, 4)
    initial = replace(bid, oid=None, state="pending") if pending else bid
    journal.ingest(*scope, initial)
    if partial:
        journal.ingest(*scope, fill)
    done = replace(bid, remaining=0, state="filled")
    snapshot = replace(cut, orders=(done,)) if partial else replace(
        cut, position=4, orders=(done,), fills=()
    )
    for n in (10, 11):
        journal.ingest(*scope, done)
        view = replace(snapshot, cut=n)
        assert "unexecuted leaves v" in journal.reconcile(n, cash, view, view).issues


@pytest.mark.parametrize("early", [True, False])
def test_full_execution_allows_terminal_confirmation(early):
    journal = DropCopy(*scope, 4)
    initial = replace(bid, oid=None, state="pending") if early else bid
    done = replace(bid, remaining=0, state="filled")
    trade = replace(fill, lots=10)
    for event in (initial, trade, done):
        journal.ingest(*scope, event)
    view = replace(cut, orders=(done,), fills=(trade,), position=14)
    assert journal.reconcile(10, cash, view, view).ready


@pytest.mark.parametrize("side", [1, -1])
def test_bound_leaves_cannot_reuse_already_executed_pending_lots(side):
    journal = DropCopy(*scope, 4)
    pending = replace(bid, remaining=5 * side, state="pending", oid=None)
    early = replace(fill, lots=3 * side)
    ack = replace(bid, remaining=4 * side)
    for event in (pending, early, ack):
        journal.ingest(*scope, event)
    view = replace(cut, orders=(ack,), fills=(early,), position=4 + 3 * side)
    assert not journal.reconcile(10, cash, view, view).ready

    # Finishing the acknowledged leaves cannot legitimize seven fills on five lots.
    late = Fill("later", "v", 4 * side)
    journal.ingest(*scope, late)
    done = replace(ack, state="filled", remaining=0)
    view = replace(view, cut=11, orders=(done,), fills=(early, late), position=4 + 7 * side)
    assert not journal.reconcile(11, cash, view, view).ready


@pytest.mark.parametrize("side", [1, -1])
def test_repeated_ack_cannot_restore_executed_lots(side):
    journal = DropCopy(*scope, 4)
    ack = replace(bid, remaining=5 * side)
    pending = replace(ack, oid=None, state="pending")
    first = replace(fill, lots=3 * side)
    current = replace(ack, remaining=2 * side)
    for event in (pending, ack, first, current, current):
        journal.ingest(*scope, event)
    partial = replace(cut, orders=(current,), fills=(first,), position=4 + 3 * side)
    assert journal.reconcile(10, cash, partial, partial).ready

    journal.ingest(*scope, ack)
    last = Fill("later", "v", 5 * side)
    journal.ingest(*scope, last)
    done = replace(ack, remaining=0, state="filled")
    final = replace(cut, cut=11, orders=(done,), fills=(first, last), position=4 + 8 * side)
    assert "order conflict c" in journal.reconcile(11, cash, final, final).issues
