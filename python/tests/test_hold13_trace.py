"""Raw order IDs require explicit opt-in."""
import json
import subprocess
import sys

import hyperghost as hg
import pytest
from hyperghost.selection import audit


def test_order_ids_are_only_in_an_explicit_trace():
    replay = hg.OxfordReplay(*hg.fixture_paths())
    for flag in (None, 1, "false", "true", {}):
        with pytest.raises(ValueError, match="include_trace"):
            audit(replay, count=3, include_trace=flag)
    assert "trace" not in audit(replay, count=3)
    assert len(audit(replay, count=3, include_trace=True)["trace"]["orders"]) == 3


def test_cli_false_string_does_not_print_private_order_ids():
    run = subprocess.run(
        [sys.executable, "-m", "hyperghost", "audit", "--fixture", "BTC",
         "--options", json.dumps({"count": 3, "include_trace": "false"})],
        capture_output=True, text=True,
    )
    assert run.returncode != 0 and "include_trace" in run.stderr
    assert run.stdout == ""
