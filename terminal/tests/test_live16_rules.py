"""Every rules-file entry point must preserve the JSON decimal spelling."""

import json
import sys
from contextlib import closing

import pytest

from hl_market import store, web
from hl_market.__main__ import main


@pytest.mark.parametrize("command", ["scan", "live", "replay"])
def test_decimal_thresholds_and_cooldowns(tmp_path, monkeypatch, capsys, command):
    path, rules = tmp_path / "db", tmp_path / "rules"
    rules.write_text("""[
        {"name":"size","all":[["trade_usd",">=",1.00000000000000001]]},
        {"name":"timer","all":[["trade_usd",">",0]],"cooldown":0.0010000000000000001}
    ]""")
    with closing(store.open_db(path, True)) as db:
        store.append(db, [
            ("SOL", "trade", i, i, dict(tid=i, side="B", px=1, sz=size))
            for i, size in enumerate(["1", "1.00000000000000001", "2"], 1)
        ])

    # Exercise the viewer's data route without opening a listening socket.
    alerts = []

    def serve(tape, port):
        alerts.extend(tape.api("/data", {"coin": ["SOL"]})["alerts"])

    monkeypatch.setattr(web, "serve", serve)
    monkeypatch.setattr(sys, "argv", [
        "hl-market", command, str(path), "--rules", str(rules)
    ])
    main()
    if command == "scan":
        alerts = [json.loads(line) for line in capsys.readouterr().out.splitlines()]
    assert [(a["seq"], a["rule"]) for a in alerts] == [
        (1, "timer"), (2, "size"), (3, "timer")
    ]
    json.dumps(alerts, allow_nan=False)


@pytest.mark.parametrize("value", ["1e301", "1e-10000000", "NaN", "1e99999999999999999999"])
def test_invalid_rule_number_is_a_usage_error(value, tmp_path, monkeypatch):
    rules = tmp_path / "rules"
    rules.write_text('[{"name":"size","all":[["trade_usd",">",' + value + ']]}]')
    path = tmp_path / "db"
    with closing(store.open_db(path, True)):
        pass
    monkeypatch.setattr(sys, "argv", [
        "hl-market", "scan", str(path), "--rules", str(rules)
    ])
    with pytest.raises(SystemExit) as exc:
        main()
    assert exc.value.code == 2
