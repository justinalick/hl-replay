"""Malformed HTTP snapshots are diagnosed without creating partial events."""

import sys
from contextlib import closing

import pytest
from hl_market import feed, store
from hl_market.__main__ import main


@pytest.mark.parametrize("payload", [
    None, [], {}, {"coin": "BTC"}, {"coin": "BTC", "levels": [[], []]},
])
def test_bad_snapshot_reports_usage_error(payload, tmp_path, monkeypatch, capsys):
    path = tmp_path / "db"
    monkeypatch.setattr(feed, "info", lambda query: payload)
    monkeypatch.setattr(sys, "argv", ["hl-market", "snapshot", str(path), "--coins", "BTC"])
    with pytest.raises(SystemExit) as exc:
        main()
    assert exc.value.code == 2
    assert "malformed" in capsys.readouterr().err
    with closing(store.open_db(path)) as db:
        assert not store.read(db)
