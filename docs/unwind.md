# Voluntary unwind stress

Use hyperghost.unwind.stress on signed base units. Each Snapshot pairs
public and desk contracts at the same venue cut. Require a reconciled
ownership map before supplying an empty desk book. Prices are quote atoms
per base unit. Pass survival in millionths calibrated on earlier observations.
Use one independent market episode per day per size and deadline in tails.

    from hyperghost.unwind import Snapshot, stress
    from hyperghost.depth_hedge import Depth, Venue
    s = Snapshot("X", 0, 1, Depth({99: 8}, {}), Depth({99: 2}, {}))
    v = {"X": Venue(1, 0, 2, 5, 100)}
    row, = stress(10, v, [s], start_ns=1, deadlines=[3], benchmark=100, limit=98)
    assert row.residual == 4 and row.cost == 6 and row.flat_ns is None

Deadlines and retries are elapsed nanoseconds. All deadlines observe one path.
The shared delay shock applies to outbound and return legs. Remove venues
with offline. Orders still in flight reserve quantity across retries.
Cost includes fees and slippage only on actual simulated fills. Use unit_ns
for cumulative absolute exposure. Confirmed inventory may lag economic
inventory. Quantiles condition on completed exits, with a minimum sample
floor and a separate unresolved count. A truncated book limits depth.
No liquidation penalties, forced-sale model or invented residual prices.
