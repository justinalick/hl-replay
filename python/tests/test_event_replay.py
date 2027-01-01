import hyperghost as hg
import polars as pl
import pytest
from hyperghost import event_replay
from hyperghost.event_replay import Event, blocks, run, ticks
from hyperghost.outside import Feed


def tape(last):
    return [
        Event("block", "HL", 1),
        Event("tick", "X", 2, 10, 1),
        Event("tick", "X", 4, 11, 2),
        Event("block", "HL", 8, last),
        Event("ack", "X", 9, last, 5),
    ]


class Example:
    def on_tick(self, event):
        if event.data == 10:
            return [Event("timer", "local", 3)]
        return [Event("arrival", "X", 5, "hedge", 5)]


def test_between_blocks_and_no_lookahead():
    def venue(event):
        return [Event("fill", "X", 7, 1, 5)]

    log = run(tape(100), Example(), exchange=venue)
    assert [d.trigger.recv_ns for d in log] == [1, 2, 3, 4, 7, 8, 9]
    assert log[3].requests[0].data == "hedge"
    assert log == run(tape(100), Example(), exchange=venue)
    assert log[:5] == run(tape(999), Example(), exchange=venue)[:5]
    assert log[:5] == run(tape(999), Example(), exchange=venue, until_ns=7)


def test_tie_break_block_mode_and_clock_reversal():
    class Block:
        def on_block(self, event, inbox):
            assert [e.kind for e in inbox] == ["fill", "ack", "tick", "tick"]

    rows = [Event(k, "x", 2) for k in ("block", "tick", "ack", "fill", "tick")]
    assert len(run(rows, Block(), mode="block")) == 1
    with pytest.raises(ValueError):
        run([Event("tick", "X", 9, 11)], Example())
    with pytest.raises(ValueError):
        Event("ack", "X", 5, None, 6)


def test_out_of_window_requests_still_count_toward_the_event_budget():
    class Future:
        def on_tick(self, event):
            yield Event("arrival", "X", 11, "first", 11)
            yield Event("arrival", "X", 12, "second", 12)

    tape = [Event("tick", "X", 9), Event("tick", "X", 99)]
    with pytest.raises(ValueError, match="event budget"):
        run(tape, Future(), until_ns=10, max_events=2)
    log = run(tape, Future(), until_ns=10, max_events=3)
    assert [e.data for e in log[0].requests] == ["first", "second"]


def test_native_clock_and_feed():
    epoch = 10**18
    feed = Feed(
        pl.DataFrame(
            {
                "exch_ns": [epoch + 1, epoch + 2],
                "recv_ns": [epoch + 5, epoch + 4],
                "signal": [1, 2],
            }
        )
    )
    assert [t.data["signal"] for t in ticks("X", feed)] == [2, 1]
    replay = hg.NodeReplay(**hg.node_fixture_paths())
    events = list(blocks(replay, block_seen=1))
    assert len(events) == replay.top_of_book().height
    assert all(x.recv_ns == x.exch_ns + 1000000 for x in events)


def test_a_late_block_holds_back_the_blocks_after_it(monkeypatch):
    replay = hg.NodeReplay(**hg.node_fixture_paths())
    stamps, seen = event_replay._clock(replay, 245)
    seen[10] = seen[13] + 1  # written after the next three blocks
    monkeypatch.setattr(event_replay, "_clock", lambda *_: (stamps, seen))

    class Order:
        stamps = []

        def on_block(self, event):
            self.stamps.append(event.exch_ns)

    events = list(blocks(replay))
    assert [e.recv_ns for e in events[10:14]] == [seen[13] + 1] * 4
    run(events[:50], Order())
    assert Order.stamps == stamps[:50]


def test_exchange_output_past_cutoff_cannot_exhaust_an_unbounded_generator():
    def exchange(event):
        yield Event("ack", "X", 12, exch_ns=10)
        yield Event("fill", "X", 13, exch_ns=10)
        pytest.fail("continued consuming exchange output after the budget")

    with pytest.raises(ValueError, match="event budget"):
        run([Event("arrival", "X", 10, exch_ns=10)], Example(),
            exchange=exchange, until_ns=10, max_events=2)


def test_block_requests_past_cutoff_still_have_a_budget():
    class Block:
        def on_block(self, event, inbox):
            yield Event("timer", "desk", 11)

    with pytest.raises(ValueError, match="event budget"):
        run([Event("block", "HL", 10)], Block(), mode="block", until_ns=10, max_events=1)
