"""Use fresh unregistered accounts. Never read any real machine credentials."""

import json
import os

import pytest
from eth_account import Account

from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.providers import Provider
from hg_live.signer import Signer, message
from hg_live.strategy import Intent

NAME = "HG_TEST_GENERATED_KEY"
MARKET = Instrument("SOL", 2, 2, 1)
ORDER = Intent("0x" + "a" * 32, 10, 1000000, 900, "maker")


@pytest.fixture
def desk(tmp_path):
    j = Journal(tmp_path / "orders.sqlite", Account.create().address, "SOL")
    b = Ledger(j)
    with j.tx() as db:
        db.execute("UPDATE control SET stopped=0")
        b.reserve(db, ORDER)
    yield j
    j.close()


def run(j, provider, **kwargs):
    with Signer(j, MARKET, 10000000, provider=provider, **kwargs) as signer:
        return signer.rehearse([ORDER], 0, 100, 300, 1)


def test_env_key_pinned_and_restart(desk, monkeypatch, tmp_path, capfd):
    key = Account.create()
    secret = key.key.hex()
    monkeypatch.setenv(NAME, secret)
    provider = Provider.env(NAME)
    one = run(desk, provider, expected_signer=key.address)
    two = run(desk, provider, expected_signer=key.address)
    assert one["signer"] == key.address.lower() and two["nonce"] == one["nonce"] + 1
    assert one["digest"] == message(MARKET.batch([ORDER]), None, 100, 300)[0]
    assert NAME not in repr(provider)
    assert secret not in repr(capfd.readouterr()) + json.dumps(one)
    assert all(secret.encode() not in path.read_bytes() for path in tmp_path.iterdir())
    with pytest.raises(PermissionError, match="unexpected signer"):
        run(desk, provider, expected_signer=Account.create().address)


def test_protected_file_and_target(desk, tmp_path):
    key = Account.create()
    file = tmp_path / "agent"
    file.write_text("0x" + key.key.hex() + "\n")
    file.chmod(0o644)
    with pytest.raises(PermissionError):
        run(desk, Provider.file(file))
    file.chmod(0o600)
    link = tmp_path / "link"
    link.symlink_to(file)
    with pytest.raises(PermissionError):
        run(desk, Provider.file(link))
    receipt = run(desk, Provider.file(file), subaccount=True)
    assert receipt["signer"] == key.address.lower()
    assert (
        receipt["digest"] == message(MARKET.batch([ORDER]), desk.account, 100, 300)[0]
    )
    with pytest.raises(PermissionError, match="target"):
        run(desk, Provider.file(file))


def test_external_provider_and_revoked_session(desk, tmp_path, monkeypatch):
    (tmp_path / "local_signer.py").write_text(
        "from eth_account import Account\ndef create():\n    return Account.create()\n"
    )
    monkeypatch.syspath_prepend(str(tmp_path))
    provider = Provider.factory("local_signer:create")
    with Signer(desk, MARKET, 10000000, provider=provider) as old:
        new = run(desk, provider)
        assert new["signer"] != old.address
        with pytest.raises(PermissionError, match="inactive"):
            old.rehearse([ORDER], 0, 110, 200, 1)


def test_missing_and_bad_key_fail_closed(desk, monkeypatch, capfd):
    bad = "invalid-" + os.urandom(12).hex()
    provider = Provider.env(NAME)
    for value in [None, bad]:
        if value is None:
            monkeypatch.delenv(NAME, raising=False)
        else:
            monkeypatch.setenv(NAME, value)
        with pytest.raises(PermissionError, match="provider unavailable") as err:
            run(desk, provider)
        assert bad not in repr(err.value) + repr(capfd.readouterr())
    assert desk.db.execute("SELECT count(*) FROM nonces").fetchone()[0] == 0
    with pytest.raises(TypeError):
        run(desk, Account.create().key)


def test_same_key_old_worker_fenced(desk, monkeypatch):
    monkeypatch.setenv(NAME, Account.create().key.hex())
    provider = Provider.env(NAME)
    with Signer(desk, MARKET, 10000000, provider=provider) as old:
        assert run(desk, provider)["signer"] == old.address
        with pytest.raises(PermissionError, match="inactive"):
            old.rehearse([ORDER], 0, 110, 200, 1)
