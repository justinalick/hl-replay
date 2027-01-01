import json

import hyperghost

from hyperghost_mcp.core import Store


def test_unfilled_orders_keep_their_model_inputs():
    store = Store()
    name = store.load("fixture")["window"]
    order = dict(side="bid", size=0.001, price=50000, after_block=100)
    plain = store.simulate_order(name, **order)
    settings = dict(impact=True, maker_fee=-0.001, taker_fee=0.002, cancel_timing="after_takers")
    changed = store.simulate_order(name, **order, **settings)
    assert changed["fills"] == plain["fills"] == []
    assert changed != plain
    inputs = json.loads(json.dumps(changed, allow_nan=False))["inputs"]
    assert inputs.items() >= (order | settings | dict(tif="alo", latency=1, cancel_after_blocks=None)).items()
    assert inputs["coin"] == "BTC"
    assert inputs["hyperghost_version"] == hyperghost.__version__


def test_queue_results_distinguish_decisions_with_the_same_arrival():
    store = Store()
    name = store.load("fixture")["window"]
    order = dict(side="bid", size=0.001, price=50000)
    a = store.queue_position(name, **order, after_block=100)
    b = store.queue_position(name, **order, after_block=99, latency=2)
    assert a["trajectory"] == b["trajectory"]
    assert a != b
    assert b["inputs"]["latency"] == 2
    assert b["inputs"]["after_block"] == 99
    assert b["inputs"]["price"] == 50000
    joined = store.queue_position(name, side="bid", size=0.001, after_block=100)
    assert joined["inputs"]["price"] is None
    assert joined["order"]["price"] is not None
