# Monitor a hedgeable constant-maturity basis

Call hyperghost.basis.monitor on each receipt or clock tick with independent
desk-supplied ladders, fresh mark, oracle, FX and trading calendars. Prices
are per unit. Multipliers convert a contract into common units. All ladder
quantities are integer contracts. Convert to a common lot grid first.

    from datetime import datetime, timedelta, timezone
    from hyperghost.basis import Book, Price, monitor
    t = datetime(2026, 3, 2, 15, tzinfo=timezone.utc)
    hours = ((t, t + timedelta(hours=1)),)
    perp = Book(((103, 10),), ((104, 10),), t, 1, "USD", hours)
    leg = Book(((99, 5),), ((101, 5),), t, 2, "USD", hours)
    report = monitor(t, timedelta(seconds=1), perp, Price(102,t), Price(100,t),
                     {"H": 1}, {"H": leg}, {}, [3, 4])
    assert report["rows"][2]["contracts"] == {"H": 1}
    assert report["rows"][2]["residual"] == 1

Use weights(expiry_dates, target_date) for calendar-day interpolation, or
supply the exact effective weights for the market. Use linked_change on
successive reporting-currency leg mids with the previous basket for economic
changes through a rebalance. Never replace executable levels with the
chain-linked series. Missing old marks make that change unknown.

Supply explicit timezone-aware, half-open sessions per dated contract,
including holiday closures, breaks and shortened days. Empty sessions
mean closed. Use timestamps reflecting source age. Never advance stale
observations on polling. FX maps currency to Price in reporting units.
Rate conversion is linear. Supply additional FX spread, expected carry,
funding and other costs via cost_per_lot in reporting units. Per-contract
and ppm fees are charged on each market in its local currency.

Fair value uses independent leg midpoints. A closed market can retain a
theoretical value while executable size falls to zero. Each direction
sweeps actual sides, clips at depth, then rounds down to whole exact
hedge bundles. Edge is signed net entry spread at displayed prices,
not a guarantee of fills, convergence or future P&L. Fraction results
preserve exact ratios. No market data credentials or subscriptions included.
