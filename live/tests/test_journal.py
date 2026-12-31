import pytest

from hg_live.journal import Journal


def test_scope_rollback_and_corruption(tmp_path):
    path = tmp_path / "events.sqlite"
    account = "0x" + "a" * 40
    j = Journal(path, account, "SOL")
    assert j.append("decision", {"v": 1}) == 1
    with pytest.raises(RuntimeError):
        with j.tx() as db:
            j.write(db, "intent", {"v": 2})
            raise RuntimeError("power loss")
    j.close()
    with pytest.raises(ValueError):
        Journal(path, account, "BTC")
    j = Journal(path, account, "SOL")
    assert j.verify(j.db)[0] == 1
    j.db.execute("UPDATE events SET body='{}'")
    with pytest.raises(ValueError):
        j.verify(j.db)
    j.close()


@pytest.mark.parametrize("service", ["ledger", "watchdog", "signer"])
def test_service_setup_cannot_commit_an_unfinished_transaction(
    tmp_path, service, monkeypatch
):
    from hg_live.gateway import Instrument
    from hg_live.ledger import Ledger
    from hg_live.signer import Signer
    from hg_live.watchdog import Watchdog

    monkeypatch.setattr(Signer, "rotate", lambda self: None)
    factories = {
        "ledger": Ledger,
        "watchdog": Watchdog,
        "signer": lambda j: Signer(j, Instrument("SOL", 2, 2, 1), 100),
    }
    j = Journal(tmp_path / "events.sqlite", "0x" + "a" * 40, "SOL")
    try:
        with pytest.raises(RuntimeError):
            with j.tx() as db:
                j.write(db, "intent", {"v": 2})
                factories[service](j)
                raise RuntimeError("power loss")
        assert j.verify(j.db)[0] == 0
    finally:
        j.close()
