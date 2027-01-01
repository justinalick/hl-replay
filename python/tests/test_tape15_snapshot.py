"""Preserve graph semantics across the source, callback and decision log."""
from hyperghost.event_replay import Event, run


def test_reused_row_and_requests_are_snapshotted_before_resumption():
    row = {"price": 4.5, "size": 10, "missing": None, "source": "X", "ok": True}

    def records():
        yield Event("tick", "X", 1, row)
        row["size"] = 11
        yield Event("tick", "X", 2, row)

    class Strategy:
        def on_tick(self, tick):
            tick.data["size"] += 2
            yield Event("timer", "Y", tick.recv_ns + 2, tick.data)
            tick.data.clear()

        def on_timer(self, timer):
            timer.data.clear()

    log = run(records(), Strategy())
    assert [d.trigger.data["size"] for d in log] == [10, 11, 12, 13]
    assert row["size"] == 11
    log[0].requests[0].data.clear()
    assert log[2].trigger.data["size"] == 12


def test_nested_data_preserves_cycles_and_custom_state():
    class Signal(str):
        pass

    label = Signal("signal")
    label.notes = []
    nested = Event("tick", "X", 1, {"items": []})
    nested.data["self"] = nested
    extended = Event("tick", "X", 2, {"name": label})
    annotated = Event("tick", "X", 3, {"size": 10})
    vars(annotated)["notes"] = []
    log = run([nested, extended, annotated], object())
    copied = log[0].trigger
    assert copied.data["self"] is copied and copied.data["items"] is not nested.data["items"]
    assert log[1].trigger.data["name"].notes is not label.notes
    assert log[2].trigger.notes is not annotated.notes
