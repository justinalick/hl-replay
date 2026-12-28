# Point-in-time HIP-3 definitions

Use hyperghost.market_history.History("markets.db") with one SQLite file
per dataset. Call record(Definition(...)) on each effective change with
the height it took effect and the first local UTC observation in nanoseconds.
Pass complete normalized definitions from the desk metadata recorder.
Feed exactly one canonical definition per market per effective block.
Seeing the same definition again, such as after a recorder restart, changes
nothing and keeps the first observation time. An inconsistent revision
requires investigation.

    from hyperghost.market_history import Definition, History
    h = History(":memory:")
    r = Definition("dex:ES", "launch1", 12, 10, 100, 1, 1,
                   "USD", -2, 10, 50000, ((0, 10), (1000, 5)))
    h.record(r)
    assert h.at("dex:ES", 10, 99) is None
    assert h.fence(r, 10, 100) is None
    h.close()

Tick is quote atoms per lot, step is lots, fees are ppm, cap and
tier floors are quote atoms. Use a new lifecycle after settlement.
Namespace orders and funding by definition.key. Upsert settlements by
that key so replay cannot settle twice. Settlement price is required.
See [HIP-3](https://hyperliquid.gitbook.io/hyperliquid-docs/hyperliquid-improvement-proposals-hips/hip-3-builder-deployed-perpetuals).
The history cannot detect changes absent from its source. Fence on
metadata feed loss independently. Grid checks model fixed tick scenarios.
