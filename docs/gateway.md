# Shared request budgets

    from hyperghost.gateway import Account, Batch, Budget, simulate
    desk = {"desk": Account(resting=("old",))}
    stop = Batch(2, "risk", "desk", "cancel", ("old",), 3)
    report = simulate(Budget("capture-1", cancel_reserve=50), desk, [stop], 100)
    assert report["withdrawals_ms"] == [(("desk", "old"), 3)]

Use one simulation per IP with all strategies. Supply the initial address
allowance, used actions and capacity from the pinned venue snapshot. Supply
a version label for reproducibility. Times are integer ms. The rolling
weight window starts empty. Batch weight is 1 plus length divided by 40
rounded down. The separate in-flight ceiling is a configurable desk bound.
See [venue limits](https://hyperliquid.gitbook.io/hyperliquid-docs/for-developers/api/rate-limits-and-user-limits).

The queue favors waiting cancels, then FIFO. At equal times existing
replies precede arrivals. Replies due in the same millisecond take effect
in send order. Results are still returned in input order.
This scenario charges submitted batches at send,
including malformed payloads, without fabricating individual replies.
The account gate refuses over-budget submissions locally and uses the
larger cumulative cancellation ceiling. It does not assume emergency
throttle exceptions or replenish address credits from hypothetical fills.
All orders rest on success. State changes at modeled reply time. Compare
stale lifetimes of confirmed resting orders from first cancel intent through
withdrawal, keeping still-open observations separate at the horizon.
Unknown network outcomes remain in flight. No automatic retries.
