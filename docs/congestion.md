# Joint latency and rejection scenarios

Use hyperghost.congestion with linked private episodes. All timestamps and
durations use integer nanoseconds. Compute Conditions(asof_ns, messages,
volatility_ticks) over a fixed trailing window known before the action.
The caller owns the feature timestamps and must exclude future block data.

    from hyperghost.congestion import Conditions, Episode, Model
    e = Episode("alo", Conditions(1, 80, 4), 2, 100, 5, 6, 9, 3, 11, 4)
    m = Model([e], cutoff_ns=100, load=50, volatility=3, min_samples=1)
    draw = m.draw("alo", Conditions(110, 70, 5), 120, seed=42)
    assert draw.hedge == 11

Use a meaningful sample floor on real logs. Every episode links market
data, submission, cancellation, reply, hedge transit and hedge reply delays.
Reply fields are additional return-leg delays. observed_ns is when outcomes
or censoring were known. Use None for unavailable times. A censored or
missing leg must remain unresolved. Never submit a rejected draw as a fill.
Choose the action family from delays.ACTIONS. Identical cells and run buckets
share a draw across strategies. Separate cells are sampled independently.

Use evaluate on later days. Inspect coverage, attempted counts, lost races,
joint failures and observed-only p99. No imputation of censored tails.
With fewer than 100 observed times, p99_ns is simply the longest one.
None means insufficient observations. Compare these held-out results to
the existing block-based Delays baseline after converting clocks explicitly.
This scenario model does not change native simulator latency defaults.
