from dataclasses import replace

import pytest
from hyperghost.account import DropCopy, Fill, Order, Snapshot

scope = ("desk", "SOL")
cash = (("USDC", 1000),)
bid = Order("c", "v", "mm", 10)
fill = Fill("t", "v", 3)
cut = Snapshot(*scope, 10, 7, cash, (replace(bid, remaining=7),), (fill,))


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
