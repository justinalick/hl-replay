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
