# Independent quote veto

    from hyperghost.feed_veto import FeedVeto, Quote
    gate = FeedVeto(ttl_ns=100, max_skew_ns=50, hold_ns=5,
                    tolerance_ticks=1, drift_ticks_per_sec=0)
    a, b = Quote(99, 101, 0), Quote(105, 107, 10)
    assert gate.check(10, a, b, deadline_ns=80).warning_ns == 10
    assert gate.check(15, a, b, deadline_ns=80).reason == "divergent"

Use one gate per pair of independently delivered BBOs. Normalize to the
same integer ticks and monotonic receipt domain, including upstream age
in the error allowance. Positive basis means a richer reference. Compare
executable sides after basis, tolerance and time-skew allowance. Supply
None on disconnect. Call on both feeds and timers, passing the existing
absolute decision deadline. Forward any reason to the supervisor alongside
the normal frame guard. The lead is remaining time at this check. Record
the first divergent verdict per episode. No queue splicing or order actions.
Calibrate tolerance, drift and hold time on held-out paired captures before
enabling any live action. Numbers above are synthetic nanoseconds.
