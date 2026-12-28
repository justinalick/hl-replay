# Event-driven hedge execution

Use integer base units and a common quote unit per base unit. Each Venue
specifies base units per contract, taker fee ppm, transport delay, reply
delay and maximum quote age in nanoseconds. Depth maps prices to displayed
contract counts. Mark top-only or truncated snapshots complete=False.

    from hyperghost.depth_hedge import Venue, Depth, Exchange, route, exposure
    from hyperghost.event_replay import run
    venues = {"X": Venue(2, 50, 1, 2, 100)}
    tape = Depth({100: 4}, {101: 8}).events("X", 1, 2)
    class Sell:
        def on_tick(self, tick):
            return route("request1", tick.recv_ns, -6, 99, 100, venues, {"X": tick})[0]
    engine = Exchange(venues)
    decisions = run(tape, Sell(), exchange=engine)
    assert exposure([(1, 6)], engine.replies, 5)["confirmed"] == 0

For a sweep pass the latest received ticks by venue. Routing is greedy
by fee-adjusted displayed price subject to raw price limits. It is not a
global integer optimizer. Return values are arrivals and signed unrouted
units. Optionally pass an episode from hyperghost.congestion to override
transit, reply latency and rejection. Abstain before routing on a missing
draw. Unresolved episodes raise instead of inventing a transmission.

Keep the exchange private. Arrival uses venue depth at that instant even
when the tick is still in transit. Consumption persists across requests.
Only increases in shown size replenish, and full removal resets a level.
The strategy sees fills bundled in on_ack. Retry signed remaining size with
a fresh client key after acknowledgment, accounting for outstanding orders.
Use one engine per scenario. Do not feed replies twice to exposure.

The post-run timeline gives time, actual units and confirmed units.
Slippage is signed cost relative to the submitted benchmark, excluding
fees. Both exposure peaks and integrated absolute unit-nanoseconds use the
specified horizon. Primary fills are assumed immediately known. Displayed
levels omit hidden liquidity, queue response and any depth beyond the feed.
