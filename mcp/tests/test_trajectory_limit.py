from hyperghost_mcp.core import Store


def test_short_outputs_bound_retained_queue_rows(monkeypatch):
    store = Store()
    name = store.load("fixture")["window"]
    order = dict(side="bid", size=0.001, price=50000, after_block=100)
    _, full, _ = store.run_order(name, **order)
    assert len(full.trajectory) == 1675
    run = store.run_order
    lengths = []

    def track(*args, **kwargs):
        result = run(*args, **kwargs)
        lengths.append(len(result[1].trajectory))
        return result

    monkeypatch.setattr(store, "run_order", track)
    short = store.queue_position(name, horizon_blocks=2, **order)
    assert short["trajectory"] == full.trajectory[:2]
    assert short["truncated"]
    assert short["order"]["final_status"] == "resting"
    summary = store.simulate_order(name, **order)["queue"]
    assert summary["blocks_resting"] == len(full.trajectory)
    assert summary["ahead_min"] == min(row["ahead"] for row in full.trajectory)
    assert lengths == [2, 1]


def test_minimum_includes_rows_after_the_first_close():
    store = Store()
    name = store.load("fixture")["window"]
    order = dict(side="bid", size=0.001, after_block=100)
    full = store.queue_position(name, **order)
    assert not full["truncated"]
    queue = store.simulate_order(name, **order)["queue"]
    assert queue["ahead_min"] == min(row["ahead"] for row in full["trajectory"])
    assert queue["blocks_resting"] == len(full["trajectory"])
    assert store.queue_position(name, horizon_blocks=len(full["trajectory"]), **order)["truncated"] is False
