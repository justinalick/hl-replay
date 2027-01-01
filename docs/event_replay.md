# Cross-venue event replay

Use hyperghost.event_replay for bounded research windows. Combine
blocks(replay), ticks(name, outside_feed), private depth changes and
recorded fill or acknowledgment Events. All times are integer ns on a
common calibrated epoch. Preserve exchange timestamps separately.

    from hyperghost.event_replay import Event, run
    class Watch:
        def on_tick(self, event):
            return [Event("timer", "local", event.recv_ns + 5)]
    log = run([Event("tick", "A", 10, 99, 8)], Watch())
    assert log[1].trigger.kind == "timer"

Simultaneous pending events use depth, arrival, fill, ack, tick, block,
timer order, then stable insertion order. Zero-delay replies follow their
cause. The strategy sees only delivered copies via on_tick, on_ack,
on_fill, on_block, on_timer or the on_event fallback. It can submit timers
and simulated arrivals. The exchange callable alone consumes depth and
arrivals. Its responses carry execution and receipt timestamps. Keep venue
state private. An arrival after until_ns stays in the intent log but cannot
fill in that window.

mode="block" buffers delivered public events for on_block(event, inbox).
Events after the final block have no block callback. Existing outside.simulate
and native strategy behavior remain unchanged. The blocks adapter uses the
native coin-touching clock. Supply explicit block events for a full node
schedule. The scheduler is in-memory. The max_events budget counts source
events in the window and every event emitted by a callback, including
requests and exchange replies beyond until_ns.
