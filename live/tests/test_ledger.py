import pytest

from hg_live.journal import Journal
from hg_live.ledger import Ledger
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
    )
    assert book.reconcile(1, 50, snap, snap)
    assert not book.reconcile(1, 51, snap, dict(snap, working=[]))
    later = dict(snap, cut=2)
    assert not book.reconcile(2, 52, later, later)


def test_side_reversal_and_rejected_fill(book):
    assert book.ingest(dict(status, leaves=10))
    assert not book.ingest(dict(fill, qty=-3))
    assert book.snapshot(book.j.db)["position"] == 0
