import pytest

from hg_live.backfill import recover_fills
from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.recovery import Recovery, checkpoint


def test_pagination_and_gap(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    b = Ledger(j)
    m = Instrument("SOL", 2, 2, 1)
    fills = [
        dict(
            side="A",
            coin="SOL",
            sz="1",
            px="100",
            oid=9,
            tid=i,
            fee="0",
            feeToken="USDC",
            crossed=False,
            closedPnl="0",
            time=i,
        )
        for i in range(1, 5)
    ]

    def info(req):
        assert req["type"] == "userFillsByTime"
        return [x for x in fills if x["time"] >= req["startTime"]][:2]

    for _ in range(2):
        assert recover_fills(b, m, info, fills[0], 5, page_size=2) == 4
    assert b.snapshot(j.db)["position"] == -400
    with pytest.raises(ValueError, match="anchor"):
        recover_fills(b, m, lambda q: fills[1:], fills[0], 5)
    with pytest.raises(ValueError, match="ambiguous"):
        recover_fills(b, m, lambda q: [fills[0]] * 2, fills[0], 5, page_size=2)
    assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
    checkpoint(b)
    Recovery(b)
    j.close()


@pytest.mark.parametrize("fault", ["missing", "changed", "empty", "partial"])
def test_refetch_must_preserve_every_boundary_fill(tmp_path, fault):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    b = Ledger(j)
    market = Instrument("SOL", 2, 2, 1)
    anchor = dict(
        side="A",
        coin="SOL",
        sz="1",
        px="100",
        oid=9,
        tid=1,
        time=1,
        fee="0",
        feeToken="USDC",
        crossed=False,
        closedPnl="0",
    )
    first = dict(anchor, time=2, tid=2)
    other = dict(first, tid=3)
    retry = {
        "missing": [dict(first, time=3, tid=4)],
        "changed": [dict(first, sz="2"), other],
        "empty": [],
        "partial": [first],
    }[fault]
    pages = iter([[anchor, first, other], retry])
    try:
        with pytest.raises(ValueError, match="overlap"):
            recover_fills(b, market, lambda _: next(pages), anchor, 3, page_size=3)
        assert b.snapshot(j.db)["position"] == -100
        assert j.db.execute("SELECT stopped FROM control").fetchone()[0]
        assert (
            j.db.execute(
                "SELECT count(*) FROM events WHERE kind='backfill'"
            ).fetchone()[0]
            == 2
        )
    finally:
        j.close()
