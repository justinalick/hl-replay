"""Projection replay validates the whole chain but only parses ledger inputs."""

import json

import pytest

from hg_live import recovery
from hg_live.journal import Journal
from hg_live.ledger import Ledger


@pytest.mark.parametrize("saved", [True, False])
def test_verify_non_projection_events_without_decoding(tmp_path, monkeypatch, saved):
    j = Journal(tmp_path / "account", "0x" + "a" * 40, "SOL")
    try:
        book = Ledger(j, cash=5)
        if saved:
            recovery.checkpoint(book)
        seq = j.append("raw", {"wire": "untouched"})
        j.append("decision", {"state": "untouched"})
        assert book.ingest(dict(kind="funding", time=1, amount=3))

        loads = json.loads
        parsed = []

        def observe(body):
            parsed.append(body)
            return loads(body)

        monkeypatch.setattr(recovery.json, "loads", observe)
        recovery.Recovery(book)
        assert not any("untouched" in body for body in parsed)
        assert book.snapshot(j.db)["cash"] == 8
        j.db.execute("UPDATE events SET body='{}' WHERE seq=?", (seq,))
        with pytest.raises(ValueError, match="event chain"):
            recovery.Recovery(book)
    finally:
        j.close()
