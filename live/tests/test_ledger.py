import gzip
import json
from collections import defaultdict
from pathlib import Path

import pytest

from hg_live.feed import normalize
from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import DISPOSITIONS, Ledger, execution_summary
from hg_live.strategy import Intent

client = "0x" + "a" * 32
order = Intent(client, 10, 1000000, 900, "maker")
fill = dict(
    kind="fill", oid=1, trade=4, qty=3, price=1000000, token="USDC", pnl=0, fee=5
)
status = dict(kind="status", oid=1, client=client, status="open", leaves=7)


@pytest.fixture
def book(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "b" * 40, "SOL")
    b = Ledger(j, 0, 100)
    with j.tx() as db:
        b.reserve(db, order)
    yield b
    j.close()


def test_pre_ack_fill_idempotent(book):
    for e in (fill, fill, status, fill):
        assert book.ingest(e)
    snap = dict(
        position=3,
        cash=95,
        working=[[client, 1, 7, 1000000]],
        cut=1,
        account=book.j.account,
        market="SOL",
        complete=True,
        executions=execution_summary([fill]),
    )
    assert book.reconcile(1, 50, snap, snap.copy())
    assert not book.reconcile(1, 51, snap, snap)
    assert not book.ingest(dict(fill, qty=2))
    assert book.snapshot(book.j.db)["position"] == 3


@pytest.mark.parametrize(
    "event",
    [
        dict(status, status="filled", leaves=0),
        dict(status, leaves=1),
        dict(status, leaves=-10),
    ],
)
def test_dispute_retains_risk(book, event):
    assert not book.ingest(event)
    assert book.snapshot(book.j.db)["working"][0][2] == 10
    assert book.j.db.execute("SELECT reason FROM control").fetchone()[0] == "dispute"


ENDS = [k for k, v in DISPOSITIONS.items() if v in ("canceled", "rejected")]


@pytest.mark.parametrize("left", [0, 10])
@pytest.mark.parametrize("name", ENDS)
def test_every_documented_end_releases_the_order(book, name, left):
    # The venue keeps the size an order had left in its last update.
    end = dict(status, status=name, leaves=left)
    assert book.ingest(end) and book.ingest(end)
    assert book.snapshot(book.j.db)["working"] == []
    row = book.j.db.execute("SELECT state,filled,leaves FROM orders").fetchone()
    assert tuple(row) == (DISPOSITIONS[name], 0, 0)
    assert book.j.db.execute("SELECT reason FROM control").fetchone()[0] != "dispute"


def test_cancel_after_a_partial_fill_needs_the_size_that_was_left(book):
    assert book.ingest(fill)
    assert book.ingest(dict(status, status="canceled", leaves=7))
    assert book.snapshot(book.j.db)["working"] == []


@pytest.mark.parametrize("left", [10, 6, -7])
def test_cancel_with_unexplained_size_keeps_the_risk(book, left):
    assert book.ingest(status | dict(leaves=10)) and book.ingest(fill)
    assert not book.ingest(dict(status, status="canceled", leaves=left))
    assert book.snapshot(book.j.db)["working"][0][2] == 7


@pytest.mark.parametrize("name", ["triggered", "somethingNew", "Canceled", None])
def test_unknown_disposition_keeps_the_risk(book, name):
    assert not book.ingest(dict(status, status=name, leaves=0))
    assert book.snapshot(book.j.db)["working"][0][2] == 10


def test_recorded_post_only_orders_end_with_no_dispute(tmp_path):
    """Real xyz:GOLD orders from the public fixture, each run as our own."""
    folder = Path(__file__).parents[2] / "tests/fixtures/node_hip3"
    name = "xyzGOLD_1260580001_1260590000_node_{}.jsonl.gz"
    account, gold = "0x" + "b" * 40, Instrument("xyz:GOLD", 1, 4, 1)
    seen = defaultdict(list)
    with gzip.open(folder / name.format("fills"), "rt") as f:
        for block in map(json.loads, f):
            for _, row in block["events"]:
                seen[row["oid"]].append((block["block_number"], 0, row))
    traded = set(seen)
    with gzip.open(folder / name.format("order_statuses"), "rt") as f:
        for block in map(json.loads, f):
            for row in block["events"]:
                oid = row["order"]["oid"]
                seen[oid].append((block["block_number"], 1, row))

    def update(row, client):
        order = dict(row["order"], cloid=client)
        data = [dict(order=order, status=row["status"], statusTimestamp=1)]
        return dict(channel="orderUpdates", data=data)

    j = Journal(tmp_path / "gold", account, gold.symbol)
    b = Ledger(j)
    ends = defaultdict(int)
    for oid, rows in seen.items():
        rows.sort(key=lambda x: x[:2])
        updates = [row for _, is_status, row in rows if is_status]
        if not updates or updates[0]["order"]["tif"] != "Alo":
            continue
        start, end = updates[0]["status"], updates[-1]["status"]
        if start not in ("open", "badAloPxRejected") or end == "open":
            continue
        # Every one that traded, and some of each of the others.
        if oid not in traded and ends[end, False] >= 30:
            continue
        ends[end, oid in traded] += 1
        client = f"0x{oid:032x}"
        (first,) = normalize(update(updates[0], client), account, gold)
        with j.tx() as db:
            b.reserve(db, Intent(client, first["original"], first["limit"], 1, "maker"))
        for _, is_status, row in rows:
            message = (
                update(row, client)
                if is_status
                else dict(channel="userFills", data=dict(user=account, fills=[row]))
            )
            for event in normalize(message, account, gold):
                assert b.ingest(event), (end, event)
    assert b.snapshot(j.db)["working"] == []
    assert set(ends) == {
        ("filled", True),
        ("canceled", True),
        ("canceled", False),
        ("badAloPxRejected", False),
    }
    j.close()


def test_contradiction_before_binding(book):
    assert book.ingest(dict(fill, qty=11))
    assert not book.ingest(dict(status, status="canceled", leaves=0))
    assert book.snapshot(book.j.db)["working"][0][2] == 10


def test_transfer_funding_dedup_and_dispute(book):
    move = dict(
        kind="ledger",
        tx="abc",
        delta=dict(
            type="subAccountTransfer",
            user=book.j.account,
            destination="0x" + "2" * 40,
            usdc="0.00000020",
        ),
    )
    funding = dict(kind="funding", time=20, amount=15)
    for event in (move, funding, move, funding):
        assert book.ingest(event)
    assert book.snapshot(book.j.db)["cash"] == 95
    assert not book.ingest(dict(funding, amount=14))
    assert book.snapshot(book.j.db)["cash"] == 95


def test_revised_cut_prevents_false_clearance(book):
    assert book.ingest(dict(status, leaves=10))
    snap = dict(
        position=0,
        cash=100,
        working=[[client, 1, 10, 1000000]],
        cut=1,
        account=book.j.account,
        market="SOL",
        complete=True,
        executions=execution_summary([]),
    )
    assert book.reconcile(1, 50, snap, snap)
    assert not book.reconcile(1, 51, snap, dict(snap, working=[]))
    later = dict(snap, cut=2)
    assert not book.reconcile(2, 52, later, later)


def test_side_reversal_and_rejected_fill(book):
    assert book.ingest(dict(status, leaves=10))
    assert not book.ingest(dict(fill, qty=-3))
    assert book.snapshot(book.j.db)["position"] == 0


@pytest.mark.parametrize("side", [1, -1])
@pytest.mark.parametrize("early", [False, True])
@pytest.mark.parametrize("improved", [False, True])
def test_limit_on_fill_before_and_after_binding(tmp_path, side, early, improved):
    j = Journal(tmp_path / "j", "0x" + "b" * 40, "SOL")
    b = Ledger(j)
    with j.tx() as db:
        b.reserve(db, Intent(client, side * 10, order.price, 900, "maker"))
    execution = dict(
        fill, qty=side * 3, price=order.price + side * (-1 if improved else 1)
    )
    if early:
        assert b.ingest(execution)
        result = b.ingest(dict(status, leaves=side * 7))
    else:
        assert b.ingest(dict(status, leaves=side * 10))
        result = b.ingest(execution)
    assert result is improved
    assert b.snapshot(j.db)["working"][0][2] == side * (7 if improved else 10)
    if not improved:
        assert j.db.execute("SELECT reason FROM control").fetchone()[0] == "dispute"
        assert j.db.execute("SELECT COUNT(*) FROM trades WHERE applied=0").fetchone()[
            0
        ] == int(early)
        assert b.snapshot(j.db)["position"] == (side * 3 if early else 0)
    j.close()


@pytest.mark.parametrize(
    "change", [dict(origSz="0.11"), dict(limitPx="101"), dict(side="A"), {}]
)
def test_status_checks_terms_even_on_zero_leaves(book, change):
    from hg_live.feed import normalize
    from hg_live.gateway import Instrument

    row = dict(
        coin="SOL", cloid=client, oid=1, sz="0", side="B", origSz="0.10", limitPx="100"
    )
    row.update(change)
    msg = dict(
        channel="orderUpdates",
        data=[dict(order=row, status="canceled", statusTimestamp=1)],
    )
    (event,) = normalize(msg, book.j.account, Instrument("SOL", 2, 2, 1))
    assert book.ingest(event) is (not change)
    assert bool(book.snapshot(book.j.db)["working"]) == bool(change)


def test_missing_execution_history_cannot_clear_a_round_trip(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "b" * 40, "SOL")
    b = Ledger(j)
    for oid, side in [(1, 1), (2, -1)]:
        key = "0x" + str(oid) * 32
        with j.tx() as db:
            b.reserve(db, Intent(key, side * 10, order.price, 900, "maker"))
        assert b.ingest(dict(status, oid=oid, client=key, leaves=side * 10))
        assert b.ingest(dict(fill, oid=oid, qty=side * 10, fee=0))
    snap = dict(
        account=j.account,
        market=j.market,
        position=0,
        cash=0,
        working=[],
        complete=True,
        cut=1,
    )
    assert not b.reconcile(1, 50, snap, snap)
    empty = dict(snap, cut=2, executions=execution_summary([]))
    assert not b.reconcile(2, 51, empty, empty)
    buy, sell = dict(fill, qty=10, fee=0), dict(fill, oid=2, qty=-10, fee=0)
    good = dict(snap, cut=3, executions=execution_summary([sell, buy]))
    for cut, change in enumerate(
        [dict(trade=9), dict(price=999999), dict(fee=1, pnl=1)], 3
    ):
        changed = dict(
            good, cut=cut, executions=execution_summary([dict(buy, **change), sell])
        )
        assert not b.reconcile(cut, 52, dict(good, cut=cut), changed)
    with pytest.raises(ValueError, match="duplicate"):
        execution_summary([buy, buy])
    assert b.reconcile(
        6,
        53,
        dict(good, cut=6),
        dict(good, cut=6, executions=execution_summary([buy, sell])),
    )
    j.close()


def test_invalid_comparison_revokes_previous_verification(book):
    j = book.j
    assert book.ingest(dict(status, leaves=10))
    snap = dict(
        book.snapshot(j.db),
        account=j.account,
        market=j.market,
        complete=True,
        executions=execution_summary([]),
        cut=1,
    )
    assert book.reconcile(1, 50, snap, snap)
    j.db.execute("UPDATE control SET stopped=0")
    with pytest.raises(ValueError):
        book.reconcile(2, 51, dict(snap, cut=2), dict(snap, cut=2, cash=float("nan")))
    assert tuple(
        j.db.execute("SELECT stopped,verified_ns FROM control,totals").fetchone()
    ) == (1, 0)


def test_stop_during_execution_scan_invalidates_cut(book, tmp_path, monkeypatch):
    from hg_live import ledger

    j = book.j
    other = Journal(tmp_path / "j", j.account, j.market)
    assert book.ingest(dict(status, leaves=10))
    snap = dict(
        book.snapshot(j.db),
        account=j.account,
        market=j.market,
        complete=True,
        cut=1,
        executions=execution_summary([]),
    )
    original = ledger._manifest

    def interrupted(rows):
        other.stop("independent watchdog")
        return original(rows)

    monkeypatch.setattr(ledger, "_manifest", interrupted)
    assert not book.reconcile(1, 50, snap, snap)
    assert j.db.execute("SELECT verified_ns FROM totals").fetchone()[0] == 0
    other.close()
