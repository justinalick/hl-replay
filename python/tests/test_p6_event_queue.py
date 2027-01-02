"""Stable source order must compete with causally later callback events."""

import heapq

from hyperghost.event_replay import Event, run


def test_source_rows_do_not_enter_callback_heap(monkeypatch):
    pushed = []
    push = heapq.heappush

    def record(heap, item):
        pushed.append(item[-1].data)
        push(heap, item)

    monkeypatch.setattr(heapq, "heappush", record)

    class Send:
        def on_tick(self, event):
            if event.data == "first":
                yield Event("arrival", "X", 2, "request", 2)
                yield Event("timer", "local", 3, "later")

    def exchange(request):
        yield Event("ack", "X", 2, "reply", 2)
        yield Event("fill", "X", 2, "fill", 2)

    rows = [
        Event("timer", "local", 3, "prior"),
        Event("tick", "X", 2, "first"),
        Event("tick", "X", 2, "second"),
        Event("block", "HL", 2, "book"),
    ]
    log = run(rows, Send(), exchange=exchange)
    assert [x.trigger.data for x in log] == [
        "first", "fill", "reply", "second", "book", "prior", "later"
    ]
    assert pushed == ["request", "later", "reply", "fill"]
