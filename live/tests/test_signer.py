from dataclasses import replace

import pytest

from hg_live.gateway import Instrument
from hg_live.journal import Journal
from hg_live.ledger import Ledger
from hg_live.signer import Signer
from hg_live.strategy import Intent


def test_no_signature_or_key_export(tmp_path):
    j = Journal(tmp_path / "j", "0x" + "a" * 40, "SOL")
    b = Ledger(j)
    a = Intent("0x" + "2" * 32, 10, 1000000, 900, "mm")
    s = Signer(j, Instrument("SOL", 2, 2, 1), 10000000)
    try:
        with j.tx() as db:
            db.execute("UPDATE control SET stopped=0")
            b.reserve(db, a)
        receipt = s.rehearse([a], 0, 100, 200, 1)
        assert set(receipt) == {"digest", "nonce", "signer", "expiry"}
        assert s.rehearse([a], 0, 99, 200, 1)["nonce"] == 101
        with pytest.raises(PermissionError):
            s.rehearse([replace(a, lots=11)], 0, 101, 200, 1)
        s.rotate()
        assert s.address != receipt["signer"]
        j.stop("trip")
        with pytest.raises(PermissionError):
            s.rehearse([a], 0, 102, 200, 1)
    finally:
        s.close()
        j.close()
