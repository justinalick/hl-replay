# Marginal desk capacity

    from hyperghost.capacity import Day, Pool, Intent, frontier
    pools = {"p": Pool("maker", "buy", 1, 99), "h": Pool("hedge", "sell", 1, 101)}
    intents = tuple(Intent(name, 0, 1, "p", 1, "h") for name in ("A", "B"))
    tape = Day("session1", pools, intents, 4, 2, 98, 102)
    result = frontier([tape], [1, 2])
    assert result[0]["crowding"]["mean"] == 2
    assert result[1]["increment"]["mean"] == 0

Use independent held-out sessions starting flat. Give every opportunity a
shared pool ID for its remaining external quantity. One maker execution or
taker level must have the same ID across strategies. Issue fresh IDs only
for observed replenishment. Split multi-level fills into separate intents.
Prices and signed fees use one reporting currency per normalized lot.
Supply executable terminal bid and ask sufficient for the residual. No midpoint
fallback. Preprocess hedge quantities and multipliers into the same units.

The model sorts by arrival, priority and stable strategy name. Reserve one
action per intent plus one for any hedge, even on a miss. Each hedged
fill requires simultaneous opposing hedge capacity and sufficient transient
inventory headroom. Limits report refused lots, with overlap on ties.
Unhedged exposure carries forward to the session exit.

Each scale multiplies requested lots. Increment is the change from the
previous scale, initially zero. Crowding is summed standalone profit less
desk profit. Contributions subtract runs omitting one strategy and are not
additive. Percentile intervals resample paired days. No interval is reported
below the minimum. Other participants do not adapt in historical replay.
Repeat with retained_ppm below one million to stress available liquidity.
