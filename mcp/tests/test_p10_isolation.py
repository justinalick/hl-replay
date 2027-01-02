"""Direct callers can annotate a result without modifying subsequent responses."""

import pytest

from hyperghost_mcp.core import Store


def test_reconciliation_not_shared():
    store = Store()
    first = store.load("fixture")
    blocks = first["blocks"]
    first["reconciliation"].pop("blocks")
    next_result = store.load("fixture")
    assert next_result["reconciliation"]["blocks"] == next_result["blocks"] == blocks
    assert next_result["window"] == first["window"]


@pytest.mark.parametrize("tool", ["simulate_order", "queue_position"])
def test_caveats_not_shared(tool):
    store = Store()
    window = store.load("fixture")["window"]
    first = getattr(store, tool)(window, side="bid", size=0.001, after_block=100)
    first["caveats"].append("custom report note")
    try:
        other = store.simulate_order(window, side="bid", size=0.001, after_block=100)
        assert "custom report note" not in other["caveats"]
    finally:
        first["caveats"].pop()
