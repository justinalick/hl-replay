# Desk research

Nine small Python modules for questions a one-market backtest leaves out: a
second venue, your other orders, getting flat, and size. Everything here is
simulated on data you supply. None of them connects to an exchange, signs
anything, or sends, cancels or changes an order.

The tests use made-up orders, latencies and prices. Records of your own stay
on your machine; keep them outside a checkout of this repository. None of the
results has been compared with a live desk.

| Question | Module |
|---|---|
| What happens between two blocks, when ticks, timers and hedge replies each have their own clock? | [`event_replay`](event_replay.md) |
| What does a hedge get when the book moves before it arrives? | [`depth_hedge`](depth_hedge.md) |
| How long and how much to get flat, with one venue down? | [`unwind`](unwind.md) |
| What if the slow cancel and the slow hedge come together? | [`congestion`](congestion.md) |
| What would my taker order match, and which of my own orders are in its way? | [`own_book`](own_book.md) |
| Is this order's place in the queue worth keeping? | [`queue_decision`](queue_decision.md) |
| Is a HIP-3 perp cheap against its futures basket, after fees and depth? | [`basis`](basis.md) |
| What did all venues make together, in one currency? | [`hedged_ledger`](hedged_ledger.md) |
| How much size before my strategies crowd each other out? | [`capacity`](capacity.md) |

To hedge at the best quote inside an ordinary backtest,
[`hyperghost.outside`](outside-prices.md) is simpler. `hedged_ledger` takes its
result and gives the same net PnL.
