# Keep or replace a resting order

Pass a serving Live.l4(coin) snapshot or a replay.book_at frame to
hyperghost.queue_decision.compare with the current venue order ID.
Supply independent matched historical paths sampled using information
available before the live decision. Price, mark and executable hedge VWAP
must share a quote currency and hedge ratio. Use decimal strings for costs.

    from hyperghost.queue_decision import Path, compare
    book = [("bid", 100, 1, 3), ("bid", 100, 2, 3)]
    p = Path("day1", 0, 0, 2, 99, 2, 101)
    report = compare(book, 1, [p], tick=1)
    assert report["outcomes"]["keep"][0].net == 2
    assert report["preferred"] is None

Each path gives aggressive volume reaching this level before cancel
completion, during the repost gap and after replacement. Failed cancellation
keeps the original place. A successful repost joins behind surviving volume
and new_ahead intervening joins. Provide independently measured priority_ahead
in each path to enable paid placement. Existing placement fees are sunk.
Hedge size caps execution at the supplied price. Residual inventory uses
the terminal mark less terminal_per_unit. Negative maker ppm means a rebate.

Delta and paired percentile intervals are quote currency relative to keep.
Ticks normalize delta by original size and tick. A preferred policy requires
the lower bootstrap margin over all alternatives to be positive. This is
descriptive uncertainty conditional on the supplied scenarios. The caller
must validate sampling, independence and calibration. The model assumes
one price level, fixed flow, no other priority jumps or ahead cancellations
and no market response. Never use the realized future as a live input.
