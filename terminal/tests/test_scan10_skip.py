"""Receipt-clock lookup can reject early events by their stored timestamp."""

from contextlib import closing

import pytest

from hl_market import scanner
from hl_market.store import append, open_db


@pytest.mark.parametrize("gap", [True, False])
def test_skip_early_receipt_payloads(tmp_path, monkeypatch, gap):
    with closing(open_db(tmp_path / "tape", True)) as db:
        append(db, [("X", "trade", i, i, {"tid": i}) for i in range(100)])
        if gap:
            append(db, [("X", "gap", 100, None, {})])
        append(db, [("X", "book", 1000, 1000, {"bids": [[100, 1]], "asks": [[102, 1]]})])
        loads = scanner.json.loads
        calls = []

        def counted(raw):
            calls.append(1)
            return loads(raw)

        monkeypatch.setattr(scanner.json, "loads", counted)
        alert = {"coin": "X", "recv": 0, "seq": 0, "values": {"mid": 100}}
        expected = None if gap else pytest.approx(100)
        assert scanner.markout(db, alert, 1) == expected
        assert len(calls) == (0 if gap else 1)
