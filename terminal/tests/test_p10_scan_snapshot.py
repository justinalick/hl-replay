"""Offline alerts replay the starting tape even when retention runs mid-scan."""

import json
import sys
from contextlib import closing

import pytest

from hl_market import scanner, store
from hl_market.__main__ import main


@pytest.mark.parametrize("forward", [False, True])
def test_offline_retention(tmp_path, monkeypatch, capsys, forward):
    path, rules = tmp_path / "tape", tmp_path / "rules"
    rules.write_text('[{"name":"wide","all":[["spread_bps",">",1]]}]')
    with closing(store.open_db(path, True)) as writer:
        store.append(writer, [("BTC", "gap", 1, None, {})] * 4096 + [
            ("BTC", "book", 2, 2, dict(bids=[[99, 1]], asks=[[101, 1]])),
            ("BTC", "book", 1002, 1002, dict(bids=[[100.999, 1]], asks=[[101.001, 1]])),
        ])
        original = scanner.read

        def read_page(db, after, until):
            page = original(db, after, until)
            if after == 0:
                store.prune(writer, 1003)
            return page

        monkeypatch.setattr(scanner, "read", read_page)
        args = ["hl-market", "scan", str(path), "--rules", str(rules)]
        monkeypatch.setattr(sys, "argv", args + (["--forward", "1"] if forward else []))
        main()
        assert store.read(writer) == []
    rows = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [row["seq"] for row in rows] == [4097]
    if forward:
        assert rows[0]["return_bps"] == pytest.approx(100)
